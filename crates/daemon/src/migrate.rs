//! Moves the dev install made under the codename over to this build's names, once. `kudu
//! install` runs it first, when it finds the old login item, the old data folder, the old app
//! or the old Keychain item. In order:
//!
//! 1. stop the old agent and remove its plist;
//! 2. move the old data folder to the new one, if the new one doesn't exist yet, and rename the
//!    database (with its WAL) to the new file name;
//! 3. copy the key from the old Keychain item to the new one, in the foreground, where macOS
//!    can ask to allow it;
//! 4. open the store with the key read back from the new item, check its integrity and that it
//!    holds every event it held before the move; **only then** delete the old item;
//! 5. remove the old app;
//! 6. report what it did.
//!
//! Before step 1 it only reads, and it refuses, touching nothing, when it couldn't finish: both
//! data folders exist, the old store's key is missing, a different new key exists, or the old
//! login item records into a store of its own. A failure in steps 1 to 4 undoes every earlier
//! step, so the old install keeps working. Deleting the old item is the point of no return:
//! after it the old install can't work again (a re-created item would trust the new binary,
//! not the old one), so what follows only tidies up, and a failure there is reported, not
//! undone.

use crate::{lock, paths};
use kudu_brand::{
    Names, DB_FILE, LEGACY_APP_BUNDLE, LEGACY_DB_FILE, LEGACY_DISPLAY_NAME, LEGACY_FOLDER,
    LEGACY_LABEL, LEGACY_SOCKET_FILE, LEGACY_WATCHER_PREFIX, LOCK_FILE,
};
use kudu_core::key::{Key, KeyProvider};
use kudu_core::store::Store;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// SQLite's companions of a database file, moved with it.
const DB_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// How long the old daemon may take to finish its last flush after launchd stops it.
const OLD_DAEMON_EXIT: Duration = Duration::from_secs(10);

/// Where the old and the new install live under one home folder (macOS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `~/Library/LaunchAgents/<old label>.plist`
    pub old_plist: PathBuf,
    /// `~/Library/Application Support/<old folder>`
    pub old_dir: PathBuf,
    /// `~/Applications/<old app>`
    pub old_app: PathBuf,
    /// `~/Library/Application Support/<new folder>`
    pub new_dir: PathBuf,
}

impl Layout {
    pub fn macos(home: &Path, names: &Names) -> Layout {
        Layout {
            old_plist: paths::launch_agent_plist(home, LEGACY_LABEL),
            old_dir: paths::macos_data_dir(home, LEGACY_FOLDER),
            old_app: paths::app_bundle_in(home, LEGACY_APP_BUNDLE),
            new_dir: paths::macos_data_dir(home, names.folder),
        }
    }

    pub fn old_db(&self) -> PathBuf {
        self.old_dir.join(LEGACY_DB_FILE)
    }

    pub fn new_db(&self) -> PathBuf {
        self.new_dir.join(DB_FILE)
    }
}

/// What the migration asks of launchd and the filesystem. [`System`] is the real one; the tests
/// use a fake launchd and make each operation fail in turn.
pub trait Ops {
    fn loaded(&self, label: &str) -> bool;
    fn bootout(&self, label: &str) -> Result<(), String>;
    fn bootstrap(&self, plist: &Path) -> Result<(), String>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn remove_dir_all(&self, path: &Path) -> io::Result<()>;

    /// Opens the store at `db` with `key`, checks every page and SQLite's structure, and
    /// returns how many events it holds.
    fn verify(&self, db: &Path, key: &Key) -> Result<i64, String> {
        verify_store(db, key)
    }
}

/// See [`Ops::verify`]. Refuses a missing or empty file rather than create a store there.
pub fn verify_store(db: &Path, key: &Key) -> Result<i64, String> {
    if !nonempty(db) {
        return Err(format!("{} is missing or empty", db.display()));
    }
    let store = Store::open_with_key(db, key).map_err(|e| e.to_string())?;
    store.integrity_check().map_err(|e| e.to_string())?;
    store.event_count().map_err(|e| e.to_string())
}

/// The real filesystem, and launchd in the user's GUI session.
pub struct System;

impl Ops for System {
    fn loaded(&self, label: &str) -> bool {
        #[cfg(target_os = "macos")]
        return crate::launchd::loaded(label);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = label;
            false
        }
    }
    fn bootout(&self, label: &str) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return crate::launchd::bootout(label);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = label;
            Err("there is no launchd on this OS".into())
        }
    }
    fn bootstrap(&self, plist: &Path) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return crate::launchd::bootstrap(plist);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = plist;
            Err("there is no launchd on this OS".into())
        }
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        std::fs::write(path, bytes)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }
}

fn nonempty(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() > 0)
}

/// What is left of the old install, found without reading the Keychain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The old login item: its plist, or launchd still has its label.
    pub agent: bool,
    /// The old data folder.
    pub data: bool,
    /// A database in it.
    pub store: bool,
    /// The old app.
    pub app: bool,
}

impl Found {
    pub fn any(&self) -> bool {
        self.agent || self.data || self.app
    }

    /// One line for `kudu status`, naming what is still there.
    pub fn describe(&self, l: &Layout) -> String {
        let mut parts = Vec::new();
        if self.agent {
            parts.push(format!(
                "login item {LEGACY_LABEL} ({})",
                l.old_plist.display()
            ));
        }
        if self.data {
            parts.push(format!("data {}", l.old_dir.display()));
        }
        if self.app {
            parts.push(format!("app {}", l.old_app.display()));
        }
        format!(
            "the old {LEGACY_DISPLAY_NAME} install is still here: {}",
            parts.join(", ")
        )
    }
}

/// What is left of the old install (for `kudu status`). Never reads the Keychain.
pub fn detect(l: &Layout, ops: &dyn Ops) -> Found {
    Found {
        agent: l.old_plist.exists() || ops.loaded(LEGACY_LABEL),
        data: l.old_dir.is_dir(),
        store: nonempty(&l.old_db()),
        app: l.old_app.exists(),
    }
}

/// What a finished migration did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// One line per step that did something.
    pub done: Vec<String>,
    /// Tidying after the point of no return that didn't work. The new install works anyway.
    pub warnings: Vec<String>,
    /// How many events the moved store holds, if a store was moved.
    pub events: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The migration can't finish, so it didn't start: nothing was touched.
    Refused(String),
    /// A step failed. Every earlier step was undone, except those in `not_undone` (the first
    /// undo that failed, and everything before it).
    Failed {
        step: String,
        error: String,
        not_undone: Vec<String>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refused(why) => write!(
                f,
                "the old {LEGACY_DISPLAY_NAME} install was not moved, and nothing was changed: {why}"
            ),
            Error::Failed {
                step,
                error,
                not_undone,
            } if not_undone.is_empty() => write!(
                f,
                "moving the old {LEGACY_DISPLAY_NAME} install failed while {step}: {error}. \
                 Everything done before it was undone; the old install works as before"
            ),
            Error::Failed {
                step,
                error,
                not_undone,
            } => write!(
                f,
                "moving the old {LEGACY_DISPLAY_NAME} install failed while {step}: {error}. \
                 These steps could NOT be undone, so check them by hand: {}",
                not_undone.join("; ")
            ),
        }
    }
}

impl std::error::Error for Error {}

/// One step to undo if a later one fails.
enum Undo {
    Rename { from: PathBuf, to: PathBuf },
    Write { path: PathBuf, bytes: Vec<u8> },
    Bootstrap(PathBuf),
    DeleteNewKey,
}

impl fmt::Display for Undo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Undo::Rename { from, to } => {
                write!(f, "move {} back to {}", from.display(), to.display())
            }
            Undo::Write { path, .. } => write!(f, "write {} back", path.display()),
            Undo::Bootstrap(p) => write!(f, "load the old login item {} again", p.display()),
            Undo::DeleteNewKey => write!(f, "delete the new Keychain item"),
        }
    }
}

struct Journal<'a> {
    ops: &'a dyn Ops,
    new_keys: &'a dyn KeyProvider,
    undo: Vec<Undo>,
}

impl Journal<'_> {
    /// Undoes everything so far, newest first, and returns the error. Stops at the first undo
    /// that fails: going on (say, starting the old agent with its data still moved) would leave
    /// a worse state than stopping.
    fn fail(self, step: &str, error: impl fmt::Display) -> Error {
        let mut not_undone = Vec::new();
        let mut undo = self.undo;
        while let Some(u) = undo.pop() {
            let r = match &u {
                Undo::Rename { from, to } => self.ops.rename(from, to).map_err(|e| e.to_string()),
                Undo::Write { path, bytes } => {
                    self.ops.write(path, bytes).map_err(|e| e.to_string())
                }
                Undo::Bootstrap(plist) => self.ops.bootstrap(plist),
                Undo::DeleteNewKey => self.new_keys.delete().map_err(|e| e.to_string()),
            };
            if let Err(e) = r {
                not_undone.push(format!("{u} ({e})"));
                not_undone.extend(undo.iter().rev().map(|u| u.to_string()));
                break;
            }
        }
        Error::Failed {
            step: step.into(),
            error: error.to_string(),
            not_undone,
        }
    }
}

/// The old login item ran `daemon` with options of its own (`--db`, a dev key file, another
/// Keychain account): its store isn't the one this migration moves.
fn custom_store_arg(plist: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(plist);
    ["--db", "--dev-key-file", "--keychain-account"]
        .into_iter()
        .find(|arg| text.contains(&format!("<string>{arg}</string>")))
}

/// Waits until nobody holds the store lock at `path`, and takes it.
fn wait_for_lock(path: &Path) -> Result<lock::StoreLock, String> {
    let deadline = Instant::now() + OLD_DAEMON_EXIT;
    loop {
        match lock::try_lock(path) {
            Ok(Some(l)) => return Ok(l),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                return Err(format!(
                    "the old daemon still holds {} {} s after it was asked to stop; is it \
                     running in a terminal?",
                    path.display(),
                    OLD_DAEMON_EXIT.as_secs()
                ))
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

/// Moves the old install over (see the module's documentation). `Ok(None)`: there is no old
/// install. `old_keys` is the old Keychain item, `new_keys` this build's. `say` prints progress
/// before the steps that may show a Keychain dialog.
pub fn migrate(
    l: &Layout,
    ops: &dyn Ops,
    old_keys: &dyn KeyProvider,
    new_keys: &dyn KeyProvider,
    say: &mut dyn FnMut(&str),
) -> Result<Option<Report>, Error> {
    // Look first, and touch nothing.
    let found = detect(l, ops);
    let plist = match std::fs::read(&l.old_plist) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(Error::Refused(format!(
                "cannot read {}: {e}",
                l.old_plist.display()
            )))
        }
    };
    if found.store {
        say(&format!(
            "reading the key of the old store from {} (macOS may ask you to allow this)",
            old_keys.describe()
        ));
    }
    let old_key = old_keys.load().map_err(|e| {
        Error::Refused(format!(
            "cannot read the old key from {}: {e}",
            old_keys.describe()
        ))
    })?;
    if !found.any() && old_key.is_none() {
        return Ok(None);
    }
    if let Some(arg) = plist.as_deref().and_then(custom_store_arg) {
        return Err(Error::Refused(format!(
            "the old login item {} runs the daemon with {arg}, on a store of its own; move that \
             store by hand",
            l.old_plist.display()
        )));
    }
    if found.data && l.new_dir.exists() {
        return Err(Error::Refused(format!(
            "both {} and {} exist, and neither is overwritten. Keep one: to keep the old data, \
             move {} aside and run install again; to keep the new, delete the old store with the \
             old app's `wipe --yes` and `uninstall`",
            l.old_dir.display(),
            l.new_dir.display(),
            l.new_dir.display()
        )));
    }
    if found.store && old_key.is_none() {
        return Err(Error::Refused(format!(
            "{} has no key in {}, so it can't be opened to check it after the move",
            l.old_db().display(),
            old_keys.describe()
        )));
    }
    let new_key = if found.store {
        new_keys
            .load()
            .map_err(|e| Error::Refused(format!("cannot read {}: {e}", new_keys.describe())))?
    } else {
        None
    };
    if found.store && new_key.is_some() && new_key != old_key {
        return Err(Error::Refused(format!(
            "{} already holds a different key; delete it in Keychain Access if no store uses it, \
             and run install again",
            new_keys.describe()
        )));
    }

    let mut report = Report::default();
    let mut j = Journal {
        ops,
        new_keys,
        undo: Vec::new(),
    };

    // 1. Stop the old agent and remove its plist.
    if found.agent {
        if let Err(e) = ops.bootout(LEGACY_LABEL) {
            return Err(j.fail("stopping the old login item", e));
        }
        if plist.is_some() {
            j.undo.push(Undo::Bootstrap(l.old_plist.clone()));
        }
    }
    // The old daemon finishes its last flush before it exits: wait for its store lock, and
    // hold it until the end, so it can't start again meanwhile.
    let old_lock = l.old_dir.join(LOCK_FILE);
    let _held = if old_lock.exists() {
        match wait_for_lock(&old_lock) {
            Ok(held) => Some(held),
            Err(e) => return Err(j.fail("waiting for the old daemon to stop", e)),
        }
    } else {
        None
    };
    if let Some(bytes) = &plist {
        if let Err(e) = ops.remove_file(&l.old_plist) {
            return Err(j.fail("removing the old login item's plist", e));
        }
        j.undo.push(Undo::Write {
            path: l.old_plist.clone(),
            bytes: bytes.clone(),
        });
    }
    if found.agent {
        report.done.push(format!(
            "stopped the old login item {LEGACY_LABEL} and removed {}",
            l.old_plist.display()
        ));
    }

    // What the old store holds, read with its own key before anything moves.
    let before = match (&old_key, found.store) {
        (Some(key), true) => match ops.verify(&l.old_db(), key) {
            Ok(n) => Some(n),
            Err(e) => return Err(j.fail("opening the old store with its own key", e)),
        },
        _ => None,
    };

    // 2. Move the data folder, then the database and its companions.
    if found.data {
        if let Err(e) = ops.rename(&l.old_dir, &l.new_dir) {
            return Err(j.fail("moving the data folder", e));
        }
        j.undo.push(Undo::Rename {
            from: l.new_dir.clone(),
            to: l.old_dir.clone(),
        });
        for suffix in DB_SUFFIXES {
            let from = l.new_dir.join(format!("{LEGACY_DB_FILE}{suffix}"));
            let to = l.new_dir.join(format!("{DB_FILE}{suffix}"));
            if from.symlink_metadata().is_err() {
                continue;
            }
            if to.symlink_metadata().is_ok() {
                return Err(j.fail(
                    "renaming the database",
                    format!("{} exists already", to.display()),
                ));
            }
            if let Err(e) = ops.rename(&from, &to) {
                return Err(j.fail("renaming the database", e));
            }
            j.undo.push(Undo::Rename { from: to, to: from });
        }
        report.done.push(format!(
            "moved {} to {}{}",
            l.old_dir.display(),
            l.new_dir.display(),
            if found.store {
                format!(", and {LEGACY_DB_FILE} to {DB_FILE}")
            } else {
                String::new()
            }
        ));
    }

    // 3. The key, into the new item, read back.
    let mut moved_key = None;
    if let (Some(old), true) = (&old_key, found.store) {
        if new_key.is_none() {
            say(&format!(
                "copying the key to {} (macOS may ask you to allow this)",
                new_keys.describe()
            ));
            if let Err(e) = new_keys.store(old) {
                return Err(j.fail("copying the key to the new Keychain item", e));
            }
            j.undo.push(Undo::DeleteNewKey);
        }
        let key = match new_keys.load() {
            Ok(Some(k)) if &k == old => k,
            Ok(_) => {
                return Err(j.fail(
                    "copying the key to the new Keychain item",
                    "the new item does not hold the key it was given",
                ))
            }
            Err(e) => return Err(j.fail("reading the new Keychain item back", e)),
        };
        report.done.push(format!(
            "copied the key from {} to {}",
            old_keys.describe(),
            new_keys.describe()
        ));

        // 4. The store, opened with the new item's key. Only then the old item goes.
        match ops.verify(&l.new_db(), &key) {
            Ok(n) if Some(n) == before => {
                report.events = Some(n);
                report.done.push(format!(
                    "opened {} with the new key: it passes its integrity check and holds all \
                     {n} events",
                    l.new_db().display()
                ));
            }
            Ok(n) => {
                return Err(j.fail(
                    "checking the moved store",
                    format!(
                        "it holds {n} events, and held {} before the move",
                        before.unwrap_or(0)
                    ),
                ))
            }
            Err(e) => return Err(j.fail("checking the moved store", e)),
        }
        say(&format!(
            "deleting the old key from {} (macOS may ask you to allow this)",
            old_keys.describe()
        ));
        if let Err(e) = old_keys.delete() {
            return Err(j.fail("deleting the old Keychain item", e));
        }
        match old_keys.load() {
            Ok(None) => {}
            Ok(Some(_)) => {
                return Err(j.fail(
                    "deleting the old Keychain item",
                    "it is still there after deleting it",
                ))
            }
            // Deleted, but it can't be read back to confirm: past the point of no return.
            Err(e) => report.warnings.push(format!(
                "could not confirm the old key is gone from {} ({e}); Keychain Access shows it if \
                 it is",
                old_keys.describe()
            )),
        }
        report
            .done
            .push(format!("deleted the old key from {}", old_keys.describe()));
        moved_key = Some(key);
    } else if old_key.is_some() {
        report.warnings.push(format!(
            "{} still holds a key no old store uses; Keychain Access can delete it",
            old_keys.describe()
        ));
    }

    // The point of no return. What follows only tidies up.
    j.undo.clear();

    if let Some(key) = moved_key {
        let renamed = Store::open_with_key(&l.new_db(), &key)
            .and_then(|mut s| s.strip_watcher_prefix(LEGACY_WATCHER_PREFIX));
        match renamed {
            Ok(0) => {}
            Ok(n) => report.done.push(format!(
                "renamed {n} watcher buckets in the store to the new names"
            )),
            Err(e) => report.warnings.push(format!(
                "could not rename the old watcher buckets in the store ({e}); it works anyway"
            )),
        }
    }
    let stale_socket = l.new_dir.join(LEGACY_SOCKET_FILE);
    if found.data && stale_socket.symlink_metadata().is_ok() {
        if let Err(e) = ops.remove_file(&stale_socket) {
            report.warnings.push(format!(
                "could not remove the old socket {} ({e})",
                stale_socket.display()
            ));
        }
    }

    // 5. The old app.
    if found.app {
        match ops.remove_dir_all(&l.old_app) {
            Ok(()) => report.done.push(format!("removed {}", l.old_app.display())),
            Err(e) => report.warnings.push(format!(
                "could not remove {} ({e}); it does nothing now, delete it by hand",
                l.old_app.display()
            )),
        }
    }
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_brand::ACTIVE;
    use kudu_capture::{
        AppObs, BucketKind, BucketRef, Heartbeat, Ms, Observation, Signal, WindowObs,
    };
    use kudu_core::key::MemoryKeyProvider;
    use kudu_core::recorder::Recorder;
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, BTreeSet};
    use std::rc::Rc;

    const T0: Ms = 1_791_000_000_000;
    const HOST: &str = "test-host";

    /// Every operation, counted and logged; the `fail_at`-th fails once, before it does
    /// anything.
    #[derive(Default)]
    struct Faults {
        n: Cell<usize>,
        fail_at: Cell<Option<usize>>,
        fired: Cell<bool>,
        log: RefCell<Vec<String>>,
    }

    impl Faults {
        fn op(&self, what: String) -> Result<(), String> {
            let n = self.n.get() + 1;
            self.n.set(n);
            self.log.borrow_mut().push(what.clone());
            if self.fail_at.get() == Some(n) {
                self.fired.set(true);
                return Err(format!("injected failure at operation {n} ({what})"));
            }
            Ok(())
        }
        fn logged(&self, prefix: &str) -> Option<usize> {
            self.log.borrow().iter().position(|l| l.starts_with(prefix))
        }
    }

    fn io_err(e: String) -> io::Error {
        io::Error::other(e)
    }

    /// The real filesystem, a fake launchd (the set of loaded labels).
    struct FakeOps {
        f: Rc<Faults>,
        loaded: RefCell<BTreeSet<String>>,
    }

    impl Ops for FakeOps {
        fn loaded(&self, label: &str) -> bool {
            self.loaded.borrow().contains(label)
        }
        fn bootout(&self, label: &str) -> Result<(), String> {
            self.f.op(format!("bootout {label}"))?;
            self.loaded.borrow_mut().remove(label);
            Ok(())
        }
        fn bootstrap(&self, plist: &Path) -> Result<(), String> {
            self.f.op(format!("bootstrap {}", plist.display()))?;
            if !plist.exists() {
                return Err("no such plist".into());
            }
            let label = plist.file_stem().unwrap().to_string_lossy().into_owned();
            self.loaded.borrow_mut().insert(label);
            Ok(())
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.f
                .op(format!("rename {} {}", from.display(), to.display()))
                .map_err(io_err)?;
            std::fs::rename(from, to)
        }
        fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.f
                .op(format!("write {}", path.display()))
                .map_err(io_err)?;
            std::fs::write(path, bytes)
        }
        fn remove_file(&self, path: &Path) -> io::Result<()> {
            self.f
                .op(format!("remove_file {}", path.display()))
                .map_err(io_err)?;
            std::fs::remove_file(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            self.f
                .op(format!("remove_dir_all {}", path.display()))
                .map_err(io_err)?;
            std::fs::remove_dir_all(path)
        }
        fn verify(&self, db: &Path, key: &Key) -> Result<i64, String> {
            self.f.op(format!("verify {}", db.display()))?;
            verify_store(db, key)
        }
    }

    /// The test key provider, with every call counted and able to fail.
    struct FaultyKeys {
        f: Rc<Faults>,
        name: &'static str,
        keys: MemoryKeyProvider,
    }

    impl KeyProvider for FaultyKeys {
        fn load(&self) -> kudu_core::Result<Option<Key>> {
            self.f
                .op(format!("{}.load", self.name))
                .map_err(kudu_core::Error::KeyStore)?;
            self.keys.load()
        }
        fn store(&self, key: &Key) -> kudu_core::Result<()> {
            self.f
                .op(format!("{}.store", self.name))
                .map_err(kudu_core::Error::KeyStore)?;
            self.keys.store(key)
        }
        fn delete(&self) -> kudu_core::Result<()> {
            self.f
                .op(format!("{}.delete", self.name))
                .map_err(kudu_core::Error::KeyStore)?;
            self.keys.delete()
        }
        fn describe(&self) -> String {
            format!("the {} test key store", self.name)
        }
    }

    /// An old install in a temporary home: login item (plist and loaded), data folder with a
    /// store of `EVENTS` events in old-named buckets, its WAL still holding the last batch (as
    /// after `kill -9`), lock, stale socket, the app, and the key in the old item.
    struct World {
        _home: tempfile::TempDir,
        l: Layout,
        f: Rc<Faults>,
        ops: FakeOps,
        old: FaultyKeys,
        new: FaultyKeys,
        key: Key,
        events: i64,
    }

    fn hb(ts: Ms, kind: BucketKind, obs: Observation) -> Signal {
        let watcher = match kind {
            BucketKind::App => "mac-app",
            _ => "mac-window",
        };
        Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(kind, format!("{LEGACY_WATCHER_PREFIX}{watcher}"), HOST),
            ts,
            obs,
        })
    }

    fn write_old_store(db: &Path, key: &Key) -> i64 {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("s.db");
        let mut rec = Recorder::new(Store::open_with_key(&scratch, key).unwrap()).unwrap();
        for i in 0..60 {
            // A new app every 10 s: six app events and six window events.
            let app = format!("com.example.app{}", i / 10);
            let ts = T0 + i * 1000;
            rec.signal(&hb(
                ts,
                BucketKind::App,
                Observation::App(AppObs {
                    app_id: app.clone(),
                    app_name: app.clone(),
                }),
            ))
            .unwrap();
            rec.signal(&hb(
                ts,
                BucketKind::Window,
                Observation::Window(WindowObs {
                    app_id: app,
                    title: format!("doc {}", i / 10),
                    path: None,
                    url: None,
                    edited: false,
                    untitled: false,
                    private: false,
                }),
            ))
            .unwrap();
            if i == 30 {
                // Half of it checkpointed into the file, the rest only in the WAL.
                rec.flush().unwrap();
                rec.store().checkpoint().unwrap();
            }
        }
        rec.flush().unwrap();
        let store = rec.into_store().unwrap();
        let n = store.event_count().unwrap();
        // Copy the file and its WAL while the connection is still open, as a killed daemon
        // leaves them.
        std::fs::copy(&scratch, db).unwrap();
        let wal = PathBuf::from(format!("{}-wal", scratch.display()));
        assert!(nonempty(&wal), "the last batch is still in the WAL");
        std::fs::copy(&wal, format!("{}-wal", db.display())).unwrap();
        drop(store);
        n
    }

    fn plist(args: &[&str]) -> String {
        let args: String = args
            .iter()
            .map(|a| format!("        <string>{a}</string>\n"))
            .collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n    \
             <key>Label</key>\n    <string>{LEGACY_LABEL}</string>\n    \
             <key>ProgramArguments</key>\n    <array>\n{args}    </array>\n</dict>\n</plist>\n"
        )
    }

    fn world() -> World {
        world_with(&["daemon"])
    }

    fn world_with(agent_args: &[&str]) -> World {
        let home = tempfile::tempdir().unwrap();
        let l = Layout::macos(home.path(), &ACTIVE);
        std::fs::create_dir_all(l.old_plist.parent().unwrap()).unwrap();
        std::fs::write(&l.old_plist, plist(agent_args)).unwrap();
        std::fs::create_dir_all(&l.old_dir).unwrap();
        let key = Key::generate().unwrap();
        let events = write_old_store(&l.old_db(), &key);
        std::fs::write(l.old_dir.join(LOCK_FILE), "").unwrap();
        std::fs::write(l.old_dir.join(LEGACY_SOCKET_FILE), "").unwrap();
        let bin = paths::bundle_binary(&l.old_app);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "old binary").unwrap();
        let f = Rc::new(Faults::default());
        let ops = FakeOps {
            f: f.clone(),
            loaded: RefCell::new([LEGACY_LABEL.to_string()].into()),
        };
        let old = FaultyKeys {
            f: f.clone(),
            name: "old",
            keys: MemoryKeyProvider::with_key(key.clone()),
        };
        let new = FaultyKeys {
            f: f.clone(),
            name: "new",
            keys: MemoryKeyProvider::new(),
        };
        World {
            _home: home,
            l,
            f,
            ops,
            old,
            new,
            key,
            events,
        }
    }

    impl World {
        fn run(&self) -> Result<Option<Report>, Error> {
            migrate(&self.l, &self.ops, &self.old, &self.new, &mut |_| {})
        }

        /// Everything of the old install a person or launchd would notice changing, and
        /// whether anything new appeared. Read without counting as operations.
        fn snapshot(&self) -> Snapshot {
            let mut files = BTreeMap::new();
            if self.l.old_dir.is_dir() {
                for e in std::fs::read_dir(&self.l.old_dir).unwrap() {
                    let p = e.unwrap().path();
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    // SQLite's own companions come and go with every open; the store's
                    // contents are compared through `events` below.
                    if name.ends_with("-wal") || name.ends_with("-shm") {
                        continue;
                    }
                    files.insert(name, std::fs::read(&p).unwrap());
                }
            }
            let old_events = if nonempty(&self.l.old_db()) {
                Some(verify_store(&self.l.old_db(), &self.key).unwrap())
            } else {
                None
            };
            Snapshot {
                plist: std::fs::read(&self.l.old_plist).ok(),
                loaded: self.ops.loaded(LEGACY_LABEL),
                file_names: files.keys().cloned().collect(),
                lock_and_socket: files
                    .iter()
                    .filter(|(n, _)| n.as_str() != LEGACY_DB_FILE)
                    .map(|(n, b)| (n.clone(), b.clone()))
                    .collect(),
                old_events,
                app: paths::bundle_binary(&self.l.old_app).exists(),
                old_key: self.old.keys.load().unwrap(),
                new_key: self.new.keys.load().unwrap(),
                new_dir: self.l.new_dir.exists(),
            }
        }
    }

    #[derive(Debug, PartialEq)]
    struct Snapshot {
        plist: Option<Vec<u8>>,
        loaded: bool,
        file_names: BTreeSet<String>,
        lock_and_socket: BTreeMap<String, Vec<u8>>,
        old_events: Option<i64>,
        app: bool,
        old_key: Option<Key>,
        new_key: Option<Key>,
        new_dir: bool,
    }

    #[test]
    fn the_store_and_the_key_move_and_the_store_opens_with_the_new_key() {
        // No snapshot first: opening the old store would fold its WAL into the file, and the
        // WAL's last batch is part of what must survive.
        let w = world();
        let report = w.run().unwrap().expect("an old install was found");

        // The store moved, with its WAL's last batch, and opens with the new item's key.
        assert!(!w.l.old_dir.exists());
        let new_key = w.new.keys.load().unwrap().expect("the key moved");
        assert_eq!(new_key, w.key);
        assert_eq!(verify_store(&w.l.new_db(), &new_key), Ok(w.events));
        assert_eq!(report.events, Some(w.events));
        for suffix in DB_SUFFIXES {
            let old = w.l.new_dir.join(format!("{LEGACY_DB_FILE}{suffix}"));
            assert!(!old.exists(), "{} left behind", old.display());
        }
        assert!(w.l.new_dir.join(LOCK_FILE).exists());
        assert!(
            !w.l.new_dir.join(LEGACY_SOCKET_FILE).exists(),
            "stale socket removed"
        );
        // Watcher buckets lost the old prefix.
        let store = Store::open_with_key(&w.l.new_db(), &new_key).unwrap();
        let watchers: BTreeSet<String> = store
            .buckets(None)
            .unwrap()
            .into_iter()
            .map(|b| b.watcher)
            .collect();
        assert_eq!(
            watchers,
            ["mac-app".to_string(), "mac-window".to_string()].into()
        );
        // The old item, agent, plist and app are gone.
        assert_eq!(w.old.keys.load().unwrap(), None);
        assert!(!w.ops.loaded(LEGACY_LABEL));
        assert!(!w.l.old_plist.exists());
        assert!(!w.l.old_app.exists());
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert!(report.done.len() >= 6, "{:?}", report.done);
    }

    #[test]
    fn the_old_item_is_deleted_only_after_the_moved_store_is_verified() {
        let w = world();
        w.run().unwrap().unwrap();
        let verified_new =
            w.f.logged(&format!("verify {}", w.l.new_db().display()))
                .expect("the moved store was verified");
        let deleted_old = w.f.logged("old.delete").expect("the old item was deleted");
        let copied = w.f.logged("new.store").expect("the key was copied");
        let moved =
            w.f.logged(&format!("rename {}", w.l.old_dir.display()))
                .unwrap();
        let stopped = w.f.logged("bootout").unwrap();
        assert!(stopped < moved, "the agent stops before its data moves");
        assert!(moved < copied && copied < verified_new);
        assert!(
            verified_new < deleted_old,
            "deleted the old item before verifying: {:?}",
            w.f.log.borrow()
        );
    }

    #[test]
    fn a_failure_at_any_step_leaves_the_old_install_untouched() {
        let mut point_of_no_return = None;
        for at in 1.. {
            let w = world();
            let before = w.snapshot();
            w.f.fail_at.set(Some(at));
            let result = w.run();
            if !w.f.fired.get() {
                // Past the last operation: the migration ran to the end.
                assert!(result.unwrap().is_some());
                assert!(at > 10, "only {at} operations?");
                break;
            }
            let failed_op = w.f.log.borrow()[at - 1].clone();
            if point_of_no_return.is_some() {
                // After the old item is gone a failure only leaves tidying undone.
                let report = result.unwrap().unwrap();
                assert!(!report.warnings.is_empty() || failed_op.starts_with("old.load"));
                assert_eq!(
                    verify_store(&w.l.new_db(), &w.new.keys.load().unwrap().unwrap()),
                    Ok(w.events),
                    "after {failed_op}"
                );
                continue;
            }
            match &result {
                Err(Error::Refused(_)) => {}
                Err(Error::Failed { not_undone, .. }) => {
                    assert!(not_undone.is_empty(), "{failed_op}: {not_undone:?}")
                }
                Ok(_) if failed_op == "old.load" && w.f.logged("old.delete").is_some() => {
                    // The read-back after deleting the old item: deleted, but unconfirmed.
                    point_of_no_return = Some(at);
                    continue;
                }
                Ok(r) => panic!("failure at {failed_op} went unnoticed: {r:?}"),
            }
            assert_eq!(
                w.snapshot(),
                before,
                "a failure at operation {at} ({failed_op}) changed the old install: {result:?}"
            );
        }
        assert!(
            point_of_no_return.is_some(),
            "the deletion of the old item was reached"
        );
    }

    #[test]
    fn when_both_stores_exist_nothing_is_overwritten() {
        let w = world();
        std::fs::create_dir_all(&w.l.new_dir).unwrap();
        let new_key = Key::generate().unwrap();
        w.new.keys.store(&new_key).unwrap();
        let mut rec =
            Recorder::new(Store::open_with_key(&w.l.new_db(), &new_key).unwrap()).unwrap();
        rec.signal(&hb(
            T0,
            BucketKind::App,
            Observation::App(AppObs {
                app_id: "com.example.new".into(),
                app_name: "new".into(),
            }),
        ))
        .unwrap();
        rec.flush().unwrap();
        drop(rec);
        let new_files: BTreeSet<_> = std::fs::read_dir(&w.l.new_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let before = w.snapshot();

        let err = w.run().unwrap_err();
        assert!(matches!(err, Error::Refused(_)), "{err}");
        assert!(err.to_string().contains(&w.l.new_dir.display().to_string()));
        assert_eq!(w.snapshot(), before, "the old install is untouched");
        assert!(w.ops.loaded(LEGACY_LABEL), "the old agent still runs");
        assert_eq!(w.f.logged("bootout"), None);
        assert_eq!(w.new.keys.load().unwrap(), Some(new_key.clone()));
        assert_eq!(verify_store(&w.l.new_db(), &new_key), Ok(1));
        let after: BTreeSet<_> = std::fs::read_dir(&w.l.new_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(after, new_files);
    }

    #[test]
    fn running_it_twice_is_harmless() {
        let w = world();
        let first = w.run().unwrap();
        assert!(first.is_some());
        let key = w.new.keys.load().unwrap().unwrap();
        assert_eq!(w.run().unwrap(), None, "nothing left to move");
        assert_eq!(w.new.keys.load().unwrap(), Some(key.clone()));
        assert_eq!(verify_store(&w.l.new_db(), &key), Ok(w.events));
    }

    #[test]
    fn an_interrupted_copy_of_the_same_key_is_reused() {
        // A new item that already holds the same key (say, a run stopped by a crash) is kept.
        let w = world();
        w.new.keys.store(&w.key).unwrap();
        w.run().unwrap().unwrap();
        assert_eq!(w.f.logged("new.store"), None);
        assert_eq!(w.new.keys.load().unwrap(), Some(w.key.clone()));
    }

    #[test]
    fn it_refuses_what_it_cannot_finish_and_touches_nothing() {
        // A different key in the new item.
        let w = world();
        w.new.keys.store(&Key::generate().unwrap()).unwrap();
        let before = w.snapshot();
        assert!(matches!(w.run(), Err(Error::Refused(_))));
        assert_eq!(w.snapshot(), before);

        // The old store without its key.
        let w = world();
        w.old.keys.delete().unwrap();
        let before = w.snapshot();
        assert!(matches!(w.run(), Err(Error::Refused(_))));
        assert_eq!(w.snapshot(), before);

        // A login item recording into a store of its own.
        let w = world_with(&["daemon", "--db", "/elsewhere/x.db"]);
        let before = w.snapshot();
        assert!(matches!(w.run(), Err(Error::Refused(_))));
        assert_eq!(w.snapshot(), before);
        assert_eq!(w.f.logged("bootout"), None);
    }

    #[test]
    fn a_store_the_new_key_cannot_open_is_never_handed_over() {
        // The new item gives back another key than it was given: the store would be unreadable.
        struct Liar(MemoryKeyProvider);
        impl KeyProvider for Liar {
            fn load(&self) -> kudu_core::Result<Option<Key>> {
                Ok(self.0.load()?.map(|_| Key::from_bytes([7; 32])))
            }
            fn store(&self, key: &Key) -> kudu_core::Result<()> {
                self.0.store(key)
            }
            fn delete(&self) -> kudu_core::Result<()> {
                self.0.delete()
            }
            fn describe(&self) -> String {
                "a key store that changes keys".into()
            }
        }
        let w = world();
        let before = w.snapshot();
        let liar = Liar(MemoryKeyProvider::new());
        let err = migrate(&w.l, &w.ops, &w.old, &liar, &mut |_| {}).unwrap_err();
        assert!(matches!(err, Error::Failed { ref not_undone, .. } if not_undone.is_empty()));
        assert_eq!(w.snapshot(), before);
        assert_eq!(
            liar.0.load().unwrap(),
            None,
            "the new item was deleted again"
        );
    }

    #[test]
    fn nothing_to_move() {
        let home = tempfile::tempdir().unwrap();
        let l = Layout::macos(home.path(), &ACTIVE);
        let f = Rc::new(Faults::default());
        let ops = FakeOps {
            f: f.clone(),
            loaded: RefCell::new(BTreeSet::new()),
        };
        let keys = MemoryKeyProvider::new();
        assert!(!detect(&l, &ops).any());
        assert_eq!(migrate(&l, &ops, &keys, &keys, &mut |_| {}), Ok(None));
        assert!(!l.new_dir.exists());
    }

    #[test]
    fn only_the_agent_and_the_app_left() {
        // Data and key were wiped with the old app; the login item and the app remain.
        let w = world();
        std::fs::remove_dir_all(&w.l.old_dir).unwrap();
        w.old.keys.delete().unwrap();
        let found = detect(&w.l, &w.ops);
        assert!(found.agent && found.app && !found.data && !found.store);
        assert!(found.describe(&w.l).contains(LEGACY_LABEL));
        let report = w.run().unwrap().unwrap();
        assert!(!w.ops.loaded(LEGACY_LABEL) && !w.l.old_plist.exists());
        assert!(!w.l.old_app.exists() && !w.l.new_dir.exists());
        assert_eq!(report.events, None);
        assert_eq!(w.run().unwrap(), None);
    }

    #[test]
    fn layout_names() {
        let l = Layout::macos(Path::new("/Users/a"), &ACTIVE);
        assert_eq!(
            l.new_db(),
            Path::new("/Users/a/Library/Application Support")
                .join(ACTIVE.folder)
                .join(DB_FILE)
        );
        assert!(l.old_db().ends_with(LEGACY_DB_FILE));
        assert!(l.old_app.ends_with(LEGACY_APP_BUNDLE));
        assert_ne!(l.old_dir, l.new_dir);
    }
}
