//! Helpers shared by the integration tests: an independent SQLCipher page decryptor, raw file
//! scans and small signal builders.
#![allow(dead_code)]

use aes::cipher::{BlockCipherDecrypt, KeyInit};
use solo_capture::*;
use solo_core::key::Key;
use solo_core::store::database_files;
use std::path::Path;

pub const PAGE: usize = 4096;
/// SQLCipher 4 reserves 16 bytes of IV and 64 of HMAC-SHA512 at the end of every page.
pub const RESERVE: usize = 80;

/// Decrypts one SQLCipher page (AES-256-CBC, raw key, IV at the start of the reserve).
/// Page 1 starts with the 16-byte salt, which is not encrypted.
pub fn decrypt_page(page: &[u8], pgno: u32, key: &Key) -> Vec<u8> {
    assert_eq!(page.len(), PAGE);
    let offset = if pgno == 1 { 16 } else { 0 };
    let iv = &page[PAGE - RESERVE..PAGE - RESERVE + 16];
    let cipher = aes::Aes256::new_from_slice(key.bytes()).expect("32-byte key");
    let mut out = Vec::with_capacity(PAGE);
    let mut prev: [u8; 16] = iv.try_into().unwrap();
    for chunk in page[offset..PAGE - RESERVE].chunks(16) {
        let mut block = aes::Block::try_from(chunk).unwrap();
        cipher.decrypt_block(&mut block);
        for (b, p) in block.iter_mut().zip(prev.iter()) {
            *b ^= p;
        }
        out.extend_from_slice(&block);
        prev = chunk.try_into().unwrap();
    }
    out
}

/// Every page of the database file, decrypted, including free pages and free space in pages.
pub fn decrypted_db(path: &Path, key: &Key) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(bytes.len() % PAGE, 0, "file is not whole pages");
    let mut out = Vec::new();
    for (i, page) in bytes.chunks(PAGE).enumerate() {
        out.extend(decrypt_page(page, i as u32 + 1, key));
    }
    out
}

/// Every frame of the WAL file, decrypted. Empty if there is no WAL.
pub fn decrypted_wal(path: &Path, key: &Key) -> Vec<u8> {
    let wal = database_files(path)[1].clone();
    let Ok(bytes) = std::fs::read(&wal) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pos = 32;
    while pos + 24 + PAGE <= bytes.len() {
        let pgno = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap());
        out.extend(decrypt_page(&bytes[pos + 24..pos + 24 + PAGE], pgno, key));
        pos += 24 + PAGE;
    }
    out
}

/// The raw bytes of the database and its WAL and shared-memory files.
pub fn raw_bytes(path: &Path) -> Vec<u8> {
    database_files(path)
        .iter()
        .filter_map(|f| std::fs::read(f).ok())
        .flatten()
        .collect()
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    !n.is_empty() && haystack.windows(n.len()).any(|w| w == n)
}

pub const HOST: &str = "test-host";

pub fn app_hb(ts: Ms, app: &str) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::App, "t-app", HOST),
        ts,
        obs: Observation::App(AppObs {
            app_id: app.into(),
            app_name: app.into(),
        }),
    })
}

pub fn window_hb(ts: Ms, app: &str, title: &str, url: Option<&str>, private: bool) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::Window, "t-window", HOST),
        ts,
        obs: Observation::Window(WindowObs {
            app_id: app.into(),
            title: title.into(),
            path: None,
            url: url.map(Into::into),
            edited: false,
            untitled: false,
            private,
        }),
    })
}

pub fn tab_hb(ts: Ms, url: &str, title: &str, private: bool) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::browser("t-ext", HOST, "com.google.chrome"),
        ts,
        obs: Observation::Browser(BrowserObs {
            url: url.into(),
            title: title.into(),
            private,
        }),
    })
}

pub fn system(ts: Ms, t: SystemTransition) -> Signal {
    Signal::System(SystemSignal {
        bucket: BucketRef::new(BucketKind::System, "t-sys", HOST),
        ts,
        transition: t,
    })
}
