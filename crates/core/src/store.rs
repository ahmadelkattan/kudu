//! The encrypted store: SQLite with SQLCipher, WAL, `secure_delete`, numbered migrations.

use crate::heartbeat::{Write, MAX_EVENT_MS};
use crate::key::{load_or_create, Key, KeyProvider};
use crate::model::{
    Bucket, DataKind, Event, EventData, StoredEvent, FLAG_EDITED, FLAG_IDLE, FLAG_UNTITLED,
};
use crate::{Error, Ms, Result};
use kudu_capture::{BucketKind, BucketRef};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

mod contexts;
pub use contexts::{Label, SETTING_ANSWER_SALT};

/// Schema migrations, applied in order. Version `n` is `MIGRATIONS[n - 1]`. Never edit one that
/// has shipped; add a new one.
pub const MIGRATIONS: &[&str] = &[
    // 1: buckets, events, settings, contexts.
    r#"
    CREATE TABLE buckets (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL,
        watcher TEXT NOT NULL,
        host TEXT NOT NULL,
        app TEXT,
        created_ms INTEGER NOT NULL,
        UNIQUE (kind, watcher, host)
    );
    CREATE TABLE events (
        id INTEGER PRIMARY KEY,
        bucket_id INTEGER NOT NULL REFERENCES buckets(id) ON DELETE CASCADE,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        kind INTEGER NOT NULL,
        app_id TEXT,
        app_name TEXT,
        title TEXT,
        doc TEXT,
        url TEXT,
        domain TEXT,
        flags INTEGER NOT NULL DEFAULT 0,
        value INTEGER,
        CHECK (end_ms >= start_ms AND end_ms - start_ms <= 3600000)
    );
    -- Only start_ms is indexed: extending an open event (once a second) then rewrites the row
    -- but no index page. Range queries are bounded because no event lasts over an hour.
    CREATE INDEX events_by_bucket_start ON events (bucket_id, start_ms);
    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE contexts (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE context_rules (
        id INTEGER PRIMARY KEY,
        context_id INTEGER NOT NULL REFERENCES contexts(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('app', 'doc_prefix', 'domain')),
        pattern TEXT NOT NULL,
        UNIQUE (kind, pattern)
    );
    "#,
    // 2 (I5): contexts get a mode and the suggestion they came from; one rules table for
    // contexts and activity types (more kinds); the model's cached answers, by a salted hash
    // of what they are about; labels (the eval's answer key); rejected suggestions.
    r#"
    ALTER TABLE contexts ADD COLUMN mode TEXT
        CHECK (mode IS NULL OR mode IN ('job', 'side_project', 'course', 'client'));
    ALTER TABLE contexts ADD COLUMN anchor TEXT;
    CREATE TABLE rules (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN
            ('app', 'doc_prefix', 'url_prefix', 'repo', 'domain', 'title_keyword', 'title')),
        pattern TEXT NOT NULL,
        context_id INTEGER REFERENCES contexts(id) ON DELETE CASCADE,
        activity TEXT CHECK (activity IS NULL OR activity IN ('coding', 'writing', 'analysis',
            'design', 'communication', 'meetings', 'research', 'planning', 'learning', 'admin',
            'other')),
        source TEXT NOT NULL CHECK (source IN ('suggested', 'user', 'answer')),
        created_ms INTEGER NOT NULL,
        CHECK (context_id IS NOT NULL OR activity IS NOT NULL),
        UNIQUE (kind, pattern)
    );
    INSERT INTO rules (kind, pattern, context_id, activity, source, created_ms)
        SELECT kind, pattern, context_id, NULL, 'user', 0 FROM context_rules ORDER BY id;
    DROP TABLE context_rules;
    CREATE TABLE context_rejections (
        anchor TEXT PRIMARY KEY,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE model_answers (
        key BLOB PRIMARY KEY,
        context_asked INTEGER NOT NULL DEFAULT 0,
        context_id INTEGER REFERENCES contexts(id) ON DELETE SET NULL,
        contexts_version TEXT,
        p_context REAL NOT NULL DEFAULT 0,
        activity TEXT,
        p_activity REAL NOT NULL DEFAULT 0,
        model TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE labels (
        id INTEGER PRIMARY KEY,
        host TEXT NOT NULL,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        context_id INTEGER REFERENCES contexts(id) ON DELETE CASCADE,
        activity TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        CHECK (end_ms > start_ms)
    );
    CREATE INDEX labels_by_host_start ON labels (host, start_ms);
    "#,
];

const _: () = assert!(MAX_EVENT_MS == 3_600_000, "keep the schema CHECK in step");

/// SQLite checkpoints the WAL into the database once it holds this many pages. Its default,
/// 1000 pages, kept a 3.9 MB WAL beside a 92 KB database on the first real day. At that day's
/// 45 pages a minute, 100 pages is a checkpoint every two minutes or so, run inside a flush the
/// daemon makes anyway: no wakeup of its own.
pub const WAL_AUTOCHECKPOINT_PAGES: i64 = 100;

/// After a checkpoint, the write that starts the WAL over truncates it to this size if it grew
/// past it (one large delete, or a checkpoint that couldn't finish). Above the steady state, so
/// the steady state never truncates.
pub const JOURNAL_SIZE_LIMIT_BYTES: i64 = 512 * 1024;

/// A WAL frame is a 4 KiB page and a 24-byte header; a flush adds well under 20 pages.
const _: () = assert!(
    (WAL_AUTOCHECKPOINT_PAGES + 20) * (4096 + 24) + 32 <= JOURNAL_SIZE_LIMIT_BYTES,
    "the steady-state WAL must fit under the limit"
);

const EVENT_COLUMNS: &str =
    "id, bucket_id, start_ms, end_ms, kind, app_id, app_name, title, doc, url, domain, flags, value";

/// The files that make up a database: the file itself and SQLite's companions.
pub fn database_files(path: &Path) -> Vec<PathBuf> {
    ["", "-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| {
            let mut p = path.as_os_str().to_owned();
            p.push(suffix);
            PathBuf::from(p)
        })
        .collect()
}

fn now_ms() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Ms)
        .unwrap_or(0)
}

/// What a range deletion did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeleteReport {
    pub deleted: usize,
    pub trimmed: usize,
    pub split: usize,
}

/// An open, decrypted database.
pub struct Store {
    conn: Connection,
    path: PathBuf,
    buckets: HashMap<BucketRef, i64>,
}

impl Store {
    /// Opens (or creates) the database at `path` with the key from `keys`, creating the key on
    /// first run. If a database exists but its key does not, fails with [`Error::KeyMissing`]
    /// rather than make a new key that can never open it.
    pub fn open(path: &Path, keys: &dyn KeyProvider) -> Result<Store> {
        let exists = std::fs::metadata(path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        let key = match keys.load()? {
            Some(k) => k,
            None if exists => return Err(Error::KeyMissing(path.to_path_buf())),
            None => load_or_create(keys)?.0,
        };
        Store::open_with_key(path, &key)
    }

    /// Opens with an explicit key and applies migrations.
    pub fn open_with_key(path: &Path, key: &Key) -> Result<Store> {
        Self::open_with_migrations(path, key, MIGRATIONS)
    }

    #[doc(hidden)]
    pub fn open_with_migrations(path: &Path, key: &Key, migrations: &[&str]) -> Result<Store> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        // The key must be the first statement. The hex holds only [0-9a-f].
        let hex = key.to_hex();
        conn.execute_batch(&zeroize::Zeroizing::new(format!(
            "PRAGMA key = \"x'{}'\";",
            *hex
        )))?;
        // Plain SQLite ignores `PRAGMA key`; refuse rather than write plaintext.
        let cipher: Option<String> = conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .optional()?;
        if cipher.as_deref().is_none_or(str::is_empty) {
            return Err(Error::NoEncryption);
        }
        // The first read decrypts page 1; a wrong key fails here.
        if let Err(e) = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            return Err(match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::NotADatabase) => Error::WrongKey(path.to_path_buf()),
                _ => e.into(),
            });
        }
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Invalid(format!("could not enable WAL (got {mode})")));
        }
        conn.execute_batch(&format!(
            "PRAGMA synchronous = NORMAL;
             PRAGMA secure_delete = ON;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA wal_autocheckpoint = {WAL_AUTOCHECKPOINT_PAGES};
             PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT_BYTES};"
        ))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut store = Store {
            conn,
            path: path.to_path_buf(),
            buckets: HashMap::new(),
        };
        store.migrate(migrations)?;
        Ok(store)
    }

    fn migrate(&mut self, migrations: &[&str]) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                version INTEGER PRIMARY KEY,
                applied_ms INTEGER NOT NULL
            );",
        )?;
        let current = self.schema_version()?;
        let supported = migrations.len() as i64;
        if current > supported {
            return Err(Error::SchemaTooNew {
                found: current,
                supported,
            });
        }
        for (i, sql) in migrations.iter().enumerate().skip(current as usize) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_version (version, applied_ms) VALUES (?1, ?2)",
                params![i as i64 + 1, now_ms()],
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_version",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn cipher_version(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))?)
    }

    /// A pragma's current value, for diagnostics and tests.
    pub fn pragma(&self, name: &str) -> Result<String> {
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(Error::Invalid(format!("not a pragma name: {name}")));
        }
        Ok(self.conn.query_row(&format!("PRAGMA {name}"), [], |r| {
            r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Text(t) => t,
                other => format!("{other:?}"),
            })
        })?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Pages this connection has written (to the WAL) since it opened: the store's real write
    /// volume, before the OS page cache hides it.
    pub fn pages_written(&self) -> i64 {
        let (mut current, mut highwater) = (0i32, 0i32);
        // SAFETY: the handle is valid for as long as `self.conn` lives, and
        // `sqlite3_db_status` only reads a counter into the two out-parameters.
        let rc = unsafe {
            rusqlite::ffi::sqlite3_db_status(
                self.conn.handle(),
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_WRITE,
                &mut current,
                &mut highwater,
                0,
            )
        };
        if rc == rusqlite::ffi::SQLITE_OK {
            current as i64
        } else {
            0
        }
    }

    /// Checks every page's HMAC and SQLite's own structure.
    pub fn integrity_check(&self) -> Result<()> {
        let ok: String = self
            .conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if ok != "ok" {
            return Err(Error::Invalid(format!("integrity check failed: {ok}")));
        }
        let mut stmt = self.conn.prepare("PRAGMA cipher_integrity_check")?;
        let problems: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if !problems.is_empty() {
            return Err(Error::Invalid(format!(
                "cipher integrity check: {}",
                problems.join("; ")
            )));
        }
        Ok(())
    }

    /// Moves everything from the WAL into the database file and truncates the WAL to zero.
    pub fn checkpoint(&self) -> Result<()> {
        let (busy, _, _): (i64, i64, i64) =
            self.conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        if busy != 0 {
            return Err(Error::Invalid(
                "checkpoint blocked by another connection".into(),
            ));
        }
        Ok(())
    }

    fn bucket_id_in(
        tx: &Transaction<'_>,
        cache: &HashMap<BucketRef, i64>,
        new: &mut Vec<(BucketRef, i64)>,
        b: &BucketRef,
    ) -> Result<i64> {
        if let Some(id) = cache
            .get(b)
            .copied()
            .or_else(|| new.iter().find(|(r, _)| r == b).map(|(_, id)| *id))
        {
            return Ok(id);
        }
        let kind = b.kind.as_str();
        let existing: Option<i64> = tx
            .prepare_cached(
                "SELECT id FROM buckets WHERE kind = ?1 AND watcher = ?2 AND host = ?3",
            )?
            .query_row(params![kind, b.watcher, b.host], |r| r.get(0))
            .optional()?;
        let id = match existing {
            Some(id) => {
                if b.app.is_some() {
                    tx.prepare_cached("UPDATE buckets SET app = ?1 WHERE id = ?2")?
                        .execute(params![b.app, id])?;
                }
                id
            }
            None => {
                tx.prepare_cached(
                    "INSERT INTO buckets (kind, watcher, host, app, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute(params![kind, b.watcher, b.host, b.app, now_ms()])?;
                tx.last_insert_rowid()
            }
        };
        new.push((b.clone(), id));
        Ok(id)
    }

    /// Writes a batch from the heartbeat engine in one transaction. Inserts get their row id.
    pub fn write_batch(&mut self, writes: &mut [Write]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let mut new_buckets = Vec::new();
        for w in writes.iter_mut() {
            match w.row_id {
                Some(id) => {
                    tx.prepare_cached(
                        "UPDATE events SET start_ms = ?1, end_ms = ?2 WHERE id = ?3",
                    )?
                    .execute(params![w.event.start, w.event.end, id])?;
                }
                None => {
                    let bucket_id =
                        Self::bucket_id_in(&tx, &self.buckets, &mut new_buckets, &w.bucket)?;
                    insert_event(&tx, bucket_id, &w.event)?;
                    w.row_id = Some(tx.last_insert_rowid());
                }
            }
        }
        tx.commit()?;
        self.buckets.extend(new_buckets);
        Ok(())
    }

    /// How many events the store holds, every host and bucket.
    pub fn event_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?)
    }

    /// Drops `prefix` from every watcher name that starts with it, in one transaction, and
    /// returns how many buckets were renamed. For a store written under an earlier name.
    pub fn strip_watcher_prefix(&mut self, prefix: &str) -> Result<usize> {
        if prefix.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE buckets SET watcher = substr(watcher, length(?1) + 1)
             WHERE substr(watcher, 1, length(?1)) = ?1 AND length(watcher) > length(?1)",
            params![prefix],
        )?;
        tx.commit()?;
        self.buckets.clear();
        Ok(n)
    }

    /// Every bucket, or those of one host.
    pub fn buckets(&self, host: Option<&str>) -> Result<Vec<Bucket>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, watcher, host, app FROM buckets WHERE ?1 IS NULL OR host = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![host], |r| {
            let kind: String = r.get(1)?;
            Ok(Bucket {
                id: r.get(0)?,
                kind: BucketKind::parse(&kind).unwrap_or(BucketKind::Calendar),
                watcher: r.get(2)?,
                host: r.get(3)?,
                app: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Hosts with data, most recently active first.
    pub fn hosts(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT b.host FROM buckets b LEFT JOIN events e ON e.bucket_id = b.id
             GROUP BY b.host ORDER BY MAX(e.end_ms) DESC, b.host",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Events of one bucket that overlap `[from, to]`, in recording order.
    pub fn bucket_events(&self, bucket_id: i64, from: Ms, to: Ms) -> Result<Vec<StoredEvent>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE bucket_id = ?1 AND start_ms >= ?2 AND start_ms <= ?3 AND end_ms >= ?4
             ORDER BY id"
        ))?;
        let rows = stmt.query_map(
            params![bucket_id, from.saturating_sub(MAX_EVENT_MS), to, from],
            read_event,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every event of a host that overlaps `[from, to]`, in recording order.
    pub fn events(&self, host: &str, from: Ms, to: Ms) -> Result<Vec<StoredEvent>> {
        let mut all = Vec::new();
        for b in self.buckets(Some(host))? {
            all.extend(self.bucket_events(b.id, from, to)?);
        }
        all.sort_by_key(|e| e.id);
        Ok(all)
    }

    /// Deletes everything inside `[from, to]`. Events entirely inside are deleted; events that
    /// straddle an edge are trimmed to the outside part, split in two if they straddle both.
    /// Then the WAL is checkpointed and truncated, so with `secure_delete` nothing of the
    /// deleted rows remains in the file.
    pub fn delete_range(&mut self, from: Ms, to: Ms) -> Result<DeleteReport> {
        if to < from {
            return Err(Error::Invalid("delete range ends before it starts".into()));
        }
        let mut report = DeleteReport::default();
        let bucket_ids: Vec<i64> = self.buckets(None)?.into_iter().map(|b| b.id).collect();
        let tx = self.conn.transaction()?;
        for bucket_id in bucket_ids {
            let hits: Vec<StoredEvent> = {
                let mut stmt = tx.prepare_cached(&format!(
                    "SELECT {EVENT_COLUMNS} FROM events
                     WHERE bucket_id = ?1 AND start_ms >= ?2 AND start_ms <= ?3 AND end_ms >= ?4"
                ))?;
                let rows = stmt.query_map(
                    params![bucket_id, from.saturating_sub(MAX_EVENT_MS), to, from],
                    read_event,
                )?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for ev in hits {
                let (s, e) = (ev.event.start, ev.event.end);
                if s >= from && e <= to {
                    tx.prepare_cached("DELETE FROM events WHERE id = ?1")?
                        .execute(params![ev.id])?;
                    report.deleted += 1;
                } else if s < from && e > to {
                    tx.prepare_cached("UPDATE events SET end_ms = ?1 WHERE id = ?2")?
                        .execute(params![from, ev.id])?;
                    let right = Event {
                        start: to,
                        end: e,
                        data: ev.event.data.clone(),
                    };
                    insert_event(&tx, bucket_id, &right)?;
                    report.split += 1;
                } else if s < from && e > from {
                    tx.prepare_cached("UPDATE events SET end_ms = ?1 WHERE id = ?2")?
                        .execute(params![from, ev.id])?;
                    report.trimmed += 1;
                } else if e > to && s < to {
                    tx.prepare_cached("UPDATE events SET start_ms = ?1 WHERE id = ?2")?
                        .execute(params![to, ev.id])?;
                    report.trimmed += 1;
                }
            }
        }
        // A label says what a span was; with the span's events gone, it goes too.
        tx.execute(
            "DELETE FROM labels WHERE start_ms < ?2 AND end_ms > ?1",
            params![from, to],
        )?;
        tx.commit()?;
        self.checkpoint()?;
        Ok(report)
    }

    /// Retention: deletes everything before `cutoff`.
    pub fn prune_before(&mut self, cutoff: Ms) -> Result<DeleteReport> {
        self.delete_range(Ms::MIN / 2, cutoff)
    }

    pub fn setting<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match raw {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    }

    pub fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn remove_setting(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Writes everything as one JSON document: buckets, settings, contexts, rules, labels, the
    /// model's answers (by their hashed keys) and every event.
    /// Events are streamed, so memory stays flat however large the store is.
    pub fn export_json(&self, out: &mut dyn std::io::Write) -> Result<u64> {
        let mut count = 0u64;
        write!(
            out,
            "{{\"format\":{},\"format_version\":2,\"schema_version\":{},\"exported_at_ms\":{},",
            serde_json::to_string(kudu_brand::EXPORT_FORMAT)?,
            self.schema_version()?,
            now_ms()
        )?;
        write!(out, "\"buckets\":")?;
        serde_json::to_writer(&mut *out, &self.buckets(None)?)?;
        let settings: Vec<(String, serde_json::Value)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT key, value FROM settings ORDER BY key")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut v = Vec::new();
            for row in rows {
                let (k, raw) = row?;
                v.push((k, serde_json::from_str(&raw)?));
            }
            v
        };
        write!(out, ",\"settings\":")?;
        serde_json::to_writer(
            &mut *out,
            &settings.into_iter().collect::<serde_json::Map<_, _>>(),
        )?;
        self.export_contexts(out)?;
        write!(out, ",\"events\":[")?;
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {EVENT_COLUMNS} FROM events ORDER BY id"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if count > 0 {
                out.write_all(b",")?;
            }
            serde_json::to_writer(&mut *out, &read_event(row)?)?;
            count += 1;
        }
        write!(out, "]}}")?;
        out.flush()?;
        Ok(count)
    }

    /// Closes the database, then deletes its key and its files. See [`wipe`].
    pub fn wipe(self, keys: &dyn KeyProvider) -> Result<()> {
        let path = self.path.clone();
        self.conn.close().map_err(|(_, e)| e)?;
        wipe(&path, keys)
    }

    #[doc(hidden)]
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Deletes the key first (from then on the file is unreadable noise, even if deleting the files
/// fails), then the database and its WAL and shared-memory files. Works when the store can't be
/// opened (a missing key). Verifies both are gone.
pub fn wipe(path: &Path, keys: &dyn KeyProvider) -> Result<()> {
    keys.delete()?;
    for f in database_files(path) {
        match std::fs::remove_file(&f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    if keys.load()?.is_some() {
        return Err(Error::KeyStore(format!(
            "{} still holds a key after wipe",
            keys.describe()
        )));
    }
    if let Some(left) = database_files(path).into_iter().find(|f| f.exists()) {
        return Err(Error::Invalid(format!(
            "{} still exists after wipe",
            left.display()
        )));
    }
    Ok(())
}

fn insert_event(tx: &Transaction<'_>, bucket_id: i64, ev: &Event) -> Result<()> {
    let kind = ev.data.data_kind() as i64;
    let none = None::<&str>;
    let (app_id, app_name, title, doc, url, domain, flags, value) = match &ev.data {
        EventData::App { app_id, app_name } => (
            Some(app_id.as_str()),
            Some(app_name.as_str()),
            none,
            none,
            none,
            none,
            0,
            None,
        ),
        EventData::Window {
            app_id,
            title,
            doc,
            url,
            domain,
            edited,
            untitled,
        } => (
            Some(app_id.as_str()),
            none,
            Some(title.as_str()),
            doc.as_deref(),
            url.as_deref(),
            domain.as_deref(),
            if *edited { FLAG_EDITED } else { 0 } | if *untitled { FLAG_UNTITLED } else { 0 },
            None,
        ),
        EventData::Afk { idle } => (
            none,
            none,
            none,
            none,
            none,
            none,
            if *idle { FLAG_IDLE } else { 0 },
            None,
        ),
        EventData::Browser { url, domain, title } => (
            none,
            none,
            Some(title.as_str()),
            none,
            Some(url.as_str()),
            domain.as_deref(),
            0,
            None,
        ),
        EventData::ClockJump { delta_ms } => {
            (none, none, none, none, none, none, 0, Some(*delta_ms))
        }
        EventData::Locked | EventData::Asleep | EventData::Excluded => {
            (none, none, none, none, none, none, 0, None)
        }
    };
    tx.prepare_cached(
        "INSERT INTO events (bucket_id, start_ms, end_ms, kind, app_id, app_name, title, doc, url, domain, flags, value)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![bucket_id, ev.start, ev.end, kind, app_id, app_name, title, doc, url, domain, flags, value])?;
    Ok(())
}

fn read_event(r: &Row<'_>) -> rusqlite::Result<StoredEvent> {
    let kind: i64 = r.get(4)?;
    let s = |i: usize| -> rusqlite::Result<String> {
        Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default())
    };
    let flags: i64 = r.get(11)?;
    let data = match kind {
        k if k == DataKind::App as i64 => EventData::App {
            app_id: s(5)?,
            app_name: s(6)?,
        },
        k if k == DataKind::Window as i64 => EventData::Window {
            app_id: s(5)?,
            title: s(7)?,
            doc: r.get(8)?,
            url: r.get(9)?,
            domain: r.get(10)?,
            edited: flags & FLAG_EDITED != 0,
            untitled: flags & FLAG_UNTITLED != 0,
        },
        k if k == DataKind::Afk as i64 => EventData::Afk {
            idle: flags & FLAG_IDLE != 0,
        },
        k if k == DataKind::Browser as i64 => EventData::Browser {
            url: s(9)?,
            domain: r.get(10)?,
            title: s(7)?,
        },
        k if k == DataKind::Locked as i64 => EventData::Locked,
        k if k == DataKind::Asleep as i64 => EventData::Asleep,
        k if k == DataKind::ClockJump as i64 => EventData::ClockJump {
            delta_ms: r.get::<_, Option<i64>>(12)?.unwrap_or(0),
        },
        _ => EventData::Excluded,
    };
    Ok(StoredEvent {
        id: r.get(0)?,
        bucket_id: r.get(1)?,
        event: Event {
            start: r.get(2)?,
            end: r.get(3)?,
            data,
        },
    })
}
