//! Registers the native-messaging host for each installed Chromium browser (Chrome, its
//! Beta/Dev/Canary channels, Chromium, Edge, Brave, Arc). `kudu install` writes them, `kudu
//! uninstall` removes them; see docs/BROWSER_EXTENSION.md.

use std::io;
use std::path::{Path, PathBuf};

/// One Chromium-family browser this build knows how to register with.
pub struct Browser {
    /// "Google Chrome"
    pub name: &'static str,
    /// macOS: the folder under `~/Library/Application Support` whose `NativeMessagingHosts`
    /// holds the manifest.
    pub mac_support: &'static str,
    /// macOS: the app bundle's file name in `/Applications` or `~/Applications`.
    pub mac_app: &'static str,
    /// Windows: the key under `HKCU\Software` holding `NativeMessagingHosts`, or `None` where
    /// unknown.
    pub win_key: Option<&'static str>,
    /// Windows: the browser's user data folder under `%LOCALAPPDATA%` (its presence means
    /// installed), or `None`.
    pub win_data: Option<&'static str>,
}

pub const BROWSERS: &[Browser] = &[
    Browser {
        name: "Google Chrome",
        mac_support: "Google/Chrome",
        mac_app: "Google Chrome.app",
        win_key: Some(r"Google\Chrome"),
        win_data: Some(r"Google\Chrome\User Data"),
    },
    Browser {
        name: "Google Chrome Beta",
        mac_support: "Google/Chrome Beta",
        mac_app: "Google Chrome Beta.app",
        win_key: Some(r"Google\Chrome Beta"),
        win_data: Some(r"Google\Chrome Beta\User Data"),
    },
    Browser {
        name: "Google Chrome Dev",
        mac_support: "Google/Chrome Dev",
        mac_app: "Google Chrome Dev.app",
        win_key: Some(r"Google\Chrome Dev"),
        win_data: Some(r"Google\Chrome Dev\User Data"),
    },
    Browser {
        name: "Google Chrome Canary",
        mac_support: "Google/Chrome Canary",
        mac_app: "Google Chrome Canary.app",
        win_key: Some(r"Google\Chrome SxS"),
        win_data: Some(r"Google\Chrome SxS\User Data"),
    },
    Browser {
        name: "Chromium",
        mac_support: "Chromium",
        mac_app: "Chromium.app",
        win_key: Some(r"Chromium"),
        win_data: Some(r"Chromium\User Data"),
    },
    Browser {
        name: "Microsoft Edge",
        mac_support: "Microsoft Edge",
        mac_app: "Microsoft Edge.app",
        win_key: Some(r"Microsoft\Edge"),
        win_data: Some(r"Microsoft\Edge\User Data"),
    },
    Browser {
        name: "Brave",
        mac_support: "BraveSoftware/Brave-Browser",
        mac_app: "Brave Browser.app",
        win_key: Some(r"BraveSoftware\Brave-Browser"),
        win_data: Some(r"BraveSoftware\Brave-Browser\User Data"),
    },
    Browser {
        name: "Arc",
        mac_support: "Arc/User Data",
        mac_app: "Arc.app",
        win_key: None,
        win_data: None,
    },
];

/// The native-messaging host manifest a browser reads: pretty JSON, ending with a newline.
pub fn host_manifest(host: &str, binary: &Path, origin: &str) -> String {
    let value = serde_json::json!({
        "name": host,
        "description": format!(
            "{}: relays the browser extension's messages to the daemon on this computer",
            kudu_brand::ACTIVE.display_name
        ),
        "path": binary.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [origin],
    });
    let mut s = serde_json::to_string_pretty(&value).expect("manifest is representable as JSON");
    s.push('\n');
    s
}

/// The manifest's file name: `<host>.json`.
pub fn manifest_file_name(host: &str) -> String {
    format!("{host}.json")
}

/// macOS: the folder a browser's native-messaging manifests live in.
pub fn mac_hosts_dir(home: &Path, b: &Browser) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join(b.mac_support)
        .join("NativeMessagingHosts")
}

/// macOS: whether `b` is actually installed — its app bundle is in one of `app_dirs`, or it has
/// run at least once with this support folder (its `Local State` file exists). Not merely
/// because the `NativeMessagingHosts` folder exists: other apps create those for browsers that
/// aren't installed.
pub fn mac_installed(home: &Path, app_dirs: &[PathBuf], b: &Browser) -> bool {
    if app_dirs.iter().any(|dir| dir.join(b.mac_app).exists()) {
        return true;
    }
    home.join("Library")
        .join("Application Support")
        .join(b.mac_support)
        .join("Local State")
        .exists()
}

/// A browser the host manifest was written for (or removed from).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub browser: &'static str,
    /// The manifest path (macOS) or `HKCU\Software\...\NativeMessagingHosts\<host>` (Windows).
    pub location: String,
}

/// Writes `contents` to `path` (in `dir`) by writing a temp file in `dir` and renaming it over
/// `path`, so a browser never reads a half-written manifest.
fn write_atomic(dir: &Path, path: &Path, contents: &str) -> io::Result<()> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// macOS: writes the host manifest into every installed browser's `NativeMessagingHosts`
/// folder (creating it if needed). Returns what it registered, in [`BROWSERS`] order.
pub fn register_mac(
    home: &Path,
    app_dirs: &[PathBuf],
    host: &str,
    binary: &Path,
    origin: &str,
) -> io::Result<Vec<Registered>> {
    let manifest = host_manifest(host, binary, origin);
    let file_name = manifest_file_name(host);
    let mut out = Vec::new();
    for b in BROWSERS {
        if !mac_installed(home, app_dirs, b) {
            continue;
        }
        let dir = mac_hosts_dir(home, b);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(&file_name);
        write_atomic(&dir, &path, &manifest)?;
        out.push(Registered {
            browser: b.name,
            location: path.to_string_lossy().into_owned(),
        });
    }
    Ok(out)
}

/// macOS: removes `<host>.json` from every browser's `NativeMessagingHosts` folder where it
/// exists (installed or not); never removes the directory itself or any other file. Returns the
/// removed paths.
pub fn unregister_mac(home: &Path, host: &str) -> io::Result<Vec<PathBuf>> {
    let file_name = manifest_file_name(host);
    let mut removed = Vec::new();
    for b in BROWSERS {
        let path = mac_hosts_dir(home, b).join(&file_name);
        if path.exists() {
            std::fs::remove_file(&path)?;
            removed.push(path);
        }
    }
    Ok(removed)
}

/// Windows: the registry key under `HKCU` whose default value points at the manifest, or
/// `None` when the browser's key isn't known.
pub fn win_registry_subkey(b: &Browser, host: &str) -> Option<String> {
    b.win_key
        .map(|key| format!(r"Software\{key}\NativeMessagingHosts\{host}"))
}

/// Windows: whether `b` is installed — its user data folder exists under `%LOCALAPPDATA%`.
pub fn win_installed(local_app_data: &Path, b: &Browser) -> bool {
    b.win_data
        .is_some_and(|data| local_app_data.join(data).is_dir())
}

/// Windows: writes one manifest file and points every installed browser's registry key at it.
/// Returns what it registered, in [`BROWSERS`] order.
#[cfg(windows)]
pub fn register_windows(
    local_app_data: &Path,
    manifest_dir: &Path,
    host: &str,
    binary: &Path,
    origin: &str,
) -> io::Result<Vec<Registered>> {
    let manifest = host_manifest(host, binary, origin);
    std::fs::create_dir_all(manifest_dir)?;
    let path = manifest_dir.join(manifest_file_name(host));
    write_atomic(manifest_dir, &path, &manifest)?;
    let path_str = path.to_string_lossy().into_owned();

    let mut out = Vec::new();
    for b in BROWSERS {
        if !win_installed(local_app_data, b) {
            continue;
        }
        if let Some(subkey) = win_registry_subkey(b, host) {
            crate::win::set_key_default(&subkey, &path_str)?;
            out.push(Registered {
                browser: b.name,
                location: format!(r"HKCU\{subkey}"),
            });
        }
    }
    Ok(out)
}

/// Windows: removes every browser's registry key (installed or not) and the manifest file.
/// Returns the keys that existed.
#[cfg(windows)]
pub fn unregister_windows(manifest_dir: &Path, host: &str) -> io::Result<Vec<String>> {
    let mut removed = Vec::new();
    for b in BROWSERS {
        if let Some(subkey) = win_registry_subkey(b, host) {
            if crate::win::delete_key(&subkey)? {
                removed.push(format!(r"HKCU\{subkey}"));
            }
        }
    }
    let path = manifest_dir.join(manifest_file_name(host));
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(name: &str) -> &'static Browser {
        BROWSERS.iter().find(|b| b.name == name).unwrap()
    }

    #[test]
    fn the_manifest_is_what_chrome_reads() {
        let host = "com.example.host";
        let binary = Path::new("/usr/local/bin/host-binary");
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
        let manifest = host_manifest(host, binary, origin);
        assert!(manifest.ends_with('\n'));

        let value: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 5, "{obj:?}");
        assert_eq!(obj["name"], host);
        assert_eq!(obj["path"], binary.to_string_lossy().as_ref());
        assert_eq!(obj["type"], "stdio");
        assert_eq!(obj["allowed_origins"], serde_json::json!([origin]));
        assert!(
            obj["description"]
                .as_str()
                .unwrap()
                .contains(kudu_brand::ACTIVE.display_name),
            "{obj:?}"
        );

        let is_valid_chrome_host_name = |s: &str| {
            !s.is_empty()
                && !s.starts_with('.')
                && !s.ends_with('.')
                && !s.contains("..")
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
        };
        assert!(is_valid_chrome_host_name(
            kudu_brand::ACTIVE.native_messaging_host()
        ));
    }

    #[test]
    fn register_writes_only_installed_browsers() {
        let home = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        // Chrome is installed: its app bundle is in the apps dir.
        std::fs::create_dir_all(apps.path().join("Google Chrome.app")).unwrap();
        // Arc is installed: it has run, leaving a Local State file.
        let arc_data = home
            .path()
            .join("Library/Application Support/Arc/User Data");
        std::fs::create_dir_all(&arc_data).unwrap();
        std::fs::write(arc_data.join("Local State"), "{}").unwrap();
        // Edge is NOT installed, even though its NativeMessagingHosts folder exists (some other
        // app made it).
        let edge_hosts = home
            .path()
            .join("Library/Application Support/Microsoft Edge/NativeMessagingHosts");
        std::fs::create_dir_all(&edge_hosts).unwrap();

        let host = "com.example.host";
        let binary = Path::new("/usr/local/bin/host-binary");
        let origin = "chrome-extension://abc/";
        let app_dirs = vec![apps.path().to_path_buf()];

        let registered = register_mac(home.path(), &app_dirs, host, binary, origin).unwrap();
        let names: Vec<&str> = registered.iter().map(|r| r.browser).collect();
        assert_eq!(names, vec!["Google Chrome", "Arc"], "{names:?}");

        for b in BROWSERS {
            let path = mac_hosts_dir(home.path(), b).join(manifest_file_name(host));
            if b.name == "Google Chrome" || b.name == "Arc" {
                let contents = std::fs::read_to_string(&path).unwrap();
                let value: serde_json::Value = serde_json::from_str(&contents).unwrap();
                assert_eq!(value["path"], binary.to_string_lossy().as_ref());
            } else {
                assert!(!path.exists(), "{} should not be registered", b.name);
            }
        }

        let brave_dir = mac_hosts_dir(home.path(), browser("Brave"));
        assert!(
            !brave_dir.exists(),
            "Brave's hosts folder must not be created"
        );
    }

    #[test]
    fn unregister_removes_every_copy_and_nothing_else() {
        let home = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(apps.path().join("Google Chrome.app")).unwrap();
        let arc_data = home
            .path()
            .join("Library/Application Support/Arc/User Data");
        std::fs::create_dir_all(&arc_data).unwrap();
        std::fs::write(arc_data.join("Local State"), "{}").unwrap();

        let host = "com.example.host";
        let binary = Path::new("/usr/local/bin/host-binary");
        let origin = "chrome-extension://abc/";
        let app_dirs = vec![apps.path().to_path_buf()];
        register_mac(home.path(), &app_dirs, host, binary, origin).unwrap();

        let chrome_dir = mac_hosts_dir(home.path(), browser("Google Chrome"));
        std::fs::write(chrome_dir.join("other.json"), "{}").unwrap();

        let edge_dir = mac_hosts_dir(home.path(), browser("Microsoft Edge"));
        std::fs::create_dir_all(&edge_dir).unwrap();
        std::fs::write(edge_dir.join(manifest_file_name(host)), "stray").unwrap();

        let removed = unregister_mac(home.path(), host).unwrap();
        assert_eq!(removed.len(), 3, "{removed:?}");

        assert!(!chrome_dir.join(manifest_file_name(host)).exists());
        assert!(chrome_dir.join("other.json").exists());
        assert!(chrome_dir.exists());

        let arc_dir = mac_hosts_dir(home.path(), browser("Arc"));
        assert!(!arc_dir.join(manifest_file_name(host)).exists());
        assert!(arc_dir.exists());

        assert!(!edge_dir.join(manifest_file_name(host)).exists());
        assert!(edge_dir.exists());
    }

    #[test]
    fn registering_twice_is_the_same() {
        let home = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(apps.path().join("Google Chrome.app")).unwrap();

        let host = "com.example.host";
        let binary = Path::new("/usr/local/bin/host-binary");
        let origin = "chrome-extension://abc/";
        let app_dirs = vec![apps.path().to_path_buf()];

        register_mac(home.path(), &app_dirs, host, binary, origin).unwrap();
        let dir = mac_hosts_dir(home.path(), browser("Google Chrome"));
        let first = std::fs::read_to_string(dir.join(manifest_file_name(host))).unwrap();

        register_mac(home.path(), &app_dirs, host, binary, origin).unwrap();
        let second = std::fs::read_to_string(dir.join(manifest_file_name(host))).unwrap();
        assert_eq!(first, second);

        let leftover: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| *n != manifest_file_name(host))
            .collect();
        assert!(leftover.is_empty(), "leftover files: {leftover:?}");
    }

    #[test]
    fn windows_keys() {
        let host = "com.example.host";
        assert_eq!(
            win_registry_subkey(browser("Google Chrome"), host).unwrap(),
            format!(r"Software\Google\Chrome\NativeMessagingHosts\{host}")
        );
        assert_eq!(
            win_registry_subkey(browser("Microsoft Edge"), host).unwrap(),
            format!(r"Software\Microsoft\Edge\NativeMessagingHosts\{host}")
        );
        assert_eq!(
            win_registry_subkey(browser("Brave"), host).unwrap(),
            format!(r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{host}")
        );
        assert_eq!(win_registry_subkey(browser("Arc"), host), None);

        let data_dir = tempfile::tempdir().unwrap();
        // `win_data` uses `\` (it's joined verbatim, as it would be on Windows); build the same
        // literal path here so the test holds on every OS this runs on.
        std::fs::create_dir_all(
            data_dir
                .path()
                .join(browser("Google Chrome").win_data.unwrap()),
        )
        .unwrap();
        assert!(win_installed(data_dir.path(), browser("Google Chrome")));
        assert!(!win_installed(data_dir.path(), browser("Microsoft Edge")));
        assert!(!win_installed(data_dir.path(), browser("Arc")));
    }
}
