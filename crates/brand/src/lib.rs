//! Every name Kudu leaves on a machine or shows a person, in one place.
//!
//! Each name has a dev value and a release value ([`DEV`], [`RELEASE`]). Every crate uses
//! [`ACTIVE`], which is [`DEV`] until the alpha. No other crate spells a name: `tests/names.rs`
//! scans every Rust string literal, script and workflow outside this crate and fails if one
//! does. Scripts can't import Rust, so they read the names from the binary
//! (`eval "$(kudu brand --shell)"`).
//!
//! The codename's names that the migration from the old dev install needs are the `LEGACY_*`
//! constants, and nothing else from the old name is kept.
//!
//! `docs/BRAND.md` lists where each name lands on a machine and why each is costly to change
//! after the alpha.

#![forbid(unsafe_code)]

/// The names that differ between the dev build and the release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names {
    /// What a person reads: Finder, the Accessibility list, the Keychain dialogs.
    pub display_name: &'static str,
    /// The app bundle's file name, in `~/Applications`.
    pub app_bundle: &'static str,
    /// The bundle id. The Keychain service, the LaunchAgent label and the native-messaging
    /// host are the same string, and the Windows names are derived from it.
    pub bundle_id: &'static str,
    /// The data folder's name on macOS (in `~/Library/Application Support`) and Windows (in
    /// `%APPDATA%`), and the log folder's name on macOS (in `~/Library/Logs`).
    pub folder: &'static str,
    /// The data folder's name on Linux (in `$XDG_DATA_HOME`, else `~/.local/share`).
    pub folder_linux: &'static str,
    /// The local MCP server's name (I9).
    pub mcp_server: &'static str,
    /// The code-signing identity `codesign -s` is given (a name it matches in the Keychain).
    pub signing_identity: &'static str,
    /// The browser extension's id (I4): the native-messaging host lets only this extension in
    /// (`allowed_origins`). The dev id is fixed by the public key in `extension/manifest.json`;
    /// the release id comes with the store listing (Phase C), so it is `None` until then.
    pub extension_id: Option<&'static str>,
}

impl Names {
    /// The Keychain service (macOS) that holds the database key.
    pub const fn keychain_service(&self) -> &'static str {
        self.bundle_id
    }

    /// The LaunchAgent's label, and its plist's file name without `.plist`.
    pub const fn launchd_label(&self) -> &'static str {
        self.bundle_id
    }

    /// The browser extension's native-messaging host (I4).
    pub const fn native_messaging_host(&self) -> &'static str {
        self.bundle_id
    }

    /// The origin a browser gives the native-messaging host for this build's extension:
    /// `chrome-extension://<id>/`.
    pub fn extension_origin(&self) -> Option<String> {
        self.extension_id
            .map(|id| format!("chrome-extension://{id}/"))
    }

    /// The Windows named pipe for one user's daemon (I3). Pipe names are machine-wide, so the
    /// user (their SID, say) is part of it.
    pub fn windows_pipe(&self, user: &str) -> String {
        format!(r"\\.\pipe\{}.{user}", self.bundle_id)
    }

    /// The Windows Credential Manager target that holds the key for one key-store account (I3).
    pub fn credential_target(&self, account: &str) -> String {
        format!("{}:{account}", self.bundle_id)
    }

    /// The window class of the Windows watcher's message-only window (I3): tests find a
    /// daemon's window by it and post lock and sleep messages to that window alone.
    pub fn windows_window_class(&self) -> String {
        format!("{}.watcher", self.bundle_id)
    }

    /// The value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` that starts the
    /// daemon at sign-in (I3).
    pub const fn windows_run_value(&self) -> &'static str {
        self.bundle_id
    }
}

/// The dev build: what runs on the developer's Macs until the alpha.
pub const DEV: Names = Names {
    display_name: "Kudu Dev",
    app_bundle: "Kudu Dev.app",
    bundle_id: "com.yourkudu.kudu.dev",
    folder: "Kudu Dev",
    folder_linux: "kudu-dev",
    mcp_server: "kudu-dev",
    // The self-signed certificate made before the rename. It stays: a new one would need a
    // new Accessibility grant and new "Always Allow" approvals.
    signing_identity: LEGACY_SIGNING_IDENTITY,
    extension_id: Some("ipgmkjgdpdebnbibeegemffleikdpmcn"),
};

/// The release, from the alpha on.
pub const RELEASE: Names = Names {
    display_name: "Kudu",
    app_bundle: "Kudu.app",
    bundle_id: "com.yourkudu.kudu",
    folder: "Kudu",
    folder_linux: "kudu",
    mcp_server: "kudu",
    // `codesign` matches the start of the certificate's name; the full name carries the team.
    signing_identity: "Developer ID Application",
    extension_id: None,
};

/// The names this build uses. Switches to [`RELEASE`] for the alpha's packaging.
pub const ACTIVE: Names = DEV;

/// The one binary: `kudu daemon` and every command.
pub const BIN: &str = "kudu";
/// The encrypted database, in the data folder.
pub const DB_FILE: &str = "kudu.db";
/// The daemon's local socket, beside the database.
pub const SOCKET_FILE: &str = "kudu.sock";
/// The one-daemon-per-store lock, beside the database.
pub const LOCK_FILE: &str = "daemon.lock";
/// The daemon's log, in the log folder.
pub const LOG_FILE: &str = "daemon.log";
/// What `export` writes as its `format`.
pub const EXPORT_FORMAT: &str = "kudu-export";

/// `extension/brand.js`: the names the browser extension needs, as a JavaScript module. The
/// extension is loaded as it is in the repository, so the file is committed;
/// `kudu brand --extension-js` prints it and a test checks the two agree.
pub fn extension_brand_js() -> String {
    format!(
        "// Generated from crates/brand by `{BIN} brand --extension-js`. Do not edit: a test\n\
         // checks this file against the brand.\n\
         export const NATIVE_HOST = \"{}\";\n",
        ACTIVE.native_messaging_host()
    )
}

/// The model sidecar (I5): llama.cpp in its own process, beside the binary (in the app bundle,
/// in `Contents/MacOS`).
pub const MODEL_BIN: &str = "kudu-model";

/// Every environment variable the product or its scripts read starts with this.
pub const ENV_PREFIX: &str = "KUDU_";
/// The database path, instead of the default.
pub const ENV_DB: &str = "KUDU_DB";
/// A plain-hex key file instead of the OS key store (development only).
pub const ENV_DEV_KEY_FILE: &str = "KUDU_DEV_KEY_FILE";
/// A model file to use instead of the downloaded one (development and tests, I5).
pub const ENV_MODEL: &str = "KUDU_MODEL";
/// The model sidecar to run instead of the one beside the binary (development and tests, I5).
pub const ENV_MODEL_BIN: &str = "KUDU_MODEL_BIN";

/// An environment variable's full name: `env_var("E2E_BIN")` is the prefix and `E2E_BIN`.
pub fn env_var(name: &str) -> String {
    format!("{ENV_PREFIX}{name}")
}

/// Distributed notifications the tests post instead of the system's own (a lock the system
/// didn't make must never reach other apps).
pub const TEST_NOTIFICATION_PREFIX: &str = "com.yourkudu.test.";
pub const TEST_SCREEN_LOCKED: &str = "com.yourkudu.test.screenIsLocked";
pub const TEST_SCREEN_UNLOCKED: &str = "com.yourkudu.test.screenIsUnlocked";

// The codename's dev install, which `kudu install` moves over (crates/daemon/src/migrate.rs).
// Nothing else from the old name is kept.

/// The old app's name, as the Accessibility list shows it.
pub const LEGACY_DISPLAY_NAME: &str = "Solo Dev";
/// The old app bundle, in `~/Applications`.
pub const LEGACY_APP_BUNDLE: &str = "Solo Dev.app";
/// The old bundle id and LaunchAgent label.
pub const LEGACY_LABEL: &str = "app.solo.dev";
/// The old Keychain service.
pub const LEGACY_KEYCHAIN_SERVICE: &str = "solo";
/// The old data folder (in `~/Library/Application Support`) and log folder (in `~/Library/Logs`).
pub const LEGACY_FOLDER: &str = "solo";
pub const LEGACY_DB_FILE: &str = "solo.db";
pub const LEGACY_SOCKET_FILE: &str = "solo.sock";
/// Watcher names in an old store began with this; the migration drops it.
pub const LEGACY_WATCHER_PREFIX: &str = "solo-";
/// The dev signing identity, kept (see [`DEV`]).
pub const LEGACY_SIGNING_IDENTITY: &str = "solo dev";

/// Every name above, for the test that no other crate spells one, and for `docs/BRAND.md`.
/// `(constant, value)`; the derived Windows names appear with a placeholder user and account.
pub fn all() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for (flavour, n) in [("DEV", DEV), ("RELEASE", RELEASE)] {
        let mut add = |field: &str, value: String| v.push((format!("{flavour}.{field}"), value));
        add("display_name", n.display_name.into());
        add("app_bundle", n.app_bundle.into());
        add("bundle_id", n.bundle_id.into());
        add("folder", n.folder.into());
        add("folder_linux", n.folder_linux.into());
        add("mcp_server", n.mcp_server.into());
        add("signing_identity", n.signing_identity.into());
        add("windows_pipe(user)", n.windows_pipe("user"));
        add("credential_target(default)", n.credential_target("default"));
        add("windows_window_class", n.windows_window_class());
        if let Some(id) = n.extension_id {
            add("extension_id", id.into());
        }
    }
    for (name, value) in [
        ("BIN", BIN),
        ("DB_FILE", DB_FILE),
        ("SOCKET_FILE", SOCKET_FILE),
        ("LOCK_FILE", LOCK_FILE),
        ("LOG_FILE", LOG_FILE),
        ("EXPORT_FORMAT", EXPORT_FORMAT),
        ("ENV_PREFIX", ENV_PREFIX),
        ("ENV_DB", ENV_DB),
        ("ENV_DEV_KEY_FILE", ENV_DEV_KEY_FILE),
        ("MODEL_BIN", MODEL_BIN),
        ("ENV_MODEL", ENV_MODEL),
        ("ENV_MODEL_BIN", ENV_MODEL_BIN),
        ("TEST_NOTIFICATION_PREFIX", TEST_NOTIFICATION_PREFIX),
        ("TEST_SCREEN_LOCKED", TEST_SCREEN_LOCKED),
        ("TEST_SCREEN_UNLOCKED", TEST_SCREEN_UNLOCKED),
        ("LEGACY_DISPLAY_NAME", LEGACY_DISPLAY_NAME),
        ("LEGACY_APP_BUNDLE", LEGACY_APP_BUNDLE),
        ("LEGACY_LABEL", LEGACY_LABEL),
        ("LEGACY_KEYCHAIN_SERVICE", LEGACY_KEYCHAIN_SERVICE),
        ("LEGACY_FOLDER", LEGACY_FOLDER),
        ("LEGACY_DB_FILE", LEGACY_DB_FILE),
        ("LEGACY_SOCKET_FILE", LEGACY_SOCKET_FILE),
        ("LEGACY_WATCHER_PREFIX", LEGACY_WATCHER_PREFIX),
        ("LEGACY_SIGNING_IDENTITY", LEGACY_SIGNING_IDENTITY),
    ] {
        v.push((name.into(), value.into()));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_is_active_until_the_alpha() {
        assert_eq!(ACTIVE, DEV);
    }

    #[test]
    fn the_machine_names_are_the_bundle_id() {
        for n in [DEV, RELEASE] {
            assert_eq!(n.keychain_service(), n.bundle_id);
            assert_eq!(n.launchd_label(), n.bundle_id);
            assert_eq!(n.native_messaging_host(), n.bundle_id);
            assert_eq!(n.app_bundle, format!("{}.app", n.display_name));
            assert_eq!(n.folder, n.display_name);
            assert!(n.windows_pipe("S-1-5-21").starts_with(r"\\.\pipe\"));
            assert!(n.windows_pipe("S-1-5-21").contains(n.bundle_id));
            assert!(n.credential_target("default").starts_with(n.bundle_id));
        }
        assert!(DEV.bundle_id.starts_with(RELEASE.bundle_id) && DEV.bundle_id != RELEASE.bundle_id);
    }

    #[test]
    fn dev_and_release_never_share_a_machine_name() {
        // A dev build and the release can live on the same Mac without sharing a key, a store,
        // a login item or an Accessibility grant.
        assert_ne!(DEV.bundle_id, RELEASE.bundle_id);
        assert_ne!(DEV.folder, RELEASE.folder);
        assert_ne!(DEV.folder_linux, RELEASE.folder_linux);
        assert_ne!(DEV.app_bundle, RELEASE.app_bundle);
        assert_ne!(DEV.mcp_server, RELEASE.mcp_server);
        assert_ne!(DEV.extension_id, RELEASE.extension_id);
    }

    #[test]
    fn the_extension_id_is_a_chrome_id() {
        let id = DEV.extension_id.unwrap();
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        assert_eq!(
            DEV.extension_origin().unwrap(),
            format!("chrome-extension://{id}/")
        );
        assert!(extension_brand_js().contains(DEV.native_messaging_host()));
    }

    #[test]
    fn env_vars_share_the_prefix() {
        assert!(ENV_DB.starts_with(ENV_PREFIX));
        assert!(ENV_DEV_KEY_FILE.starts_with(ENV_PREFIX));
        assert!(ENV_MODEL.starts_with(ENV_PREFIX));
        assert!(ENV_MODEL_BIN.starts_with(ENV_PREFIX));
        assert!(MODEL_BIN.starts_with(BIN));
        assert_eq!(env_var("DB"), ENV_DB);
        assert!(TEST_SCREEN_LOCKED.starts_with(TEST_NOTIFICATION_PREFIX));
        assert!(TEST_SCREEN_UNLOCKED.starts_with(TEST_NOTIFICATION_PREFIX));
    }

    #[test]
    fn nothing_new_reuses_an_old_name() {
        let old = [
            LEGACY_LABEL,
            LEGACY_KEYCHAIN_SERVICE,
            LEGACY_FOLDER,
            LEGACY_DB_FILE,
            LEGACY_SOCKET_FILE,
            LEGACY_DISPLAY_NAME,
        ];
        for (name, value) in all() {
            if name.starts_with("LEGACY_") || name.ends_with("signing_identity") {
                continue;
            }
            assert!(
                !old.contains(&value.as_str()),
                "{name} = {value} is an old name"
            );
        }
    }
}
