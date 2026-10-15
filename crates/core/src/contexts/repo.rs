//! Git repositories, by their remote: the stable id of a project wherever it is checked out
//! (`github.com/acme/widgets`), so a local folder, another clone and the project's web pages
//! all belong to one context. Only `.git/config`'s remote URL is read, never the repository's
//! contents.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A repository a path is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRef {
    /// The checkout's top folder, as the path spells it.
    pub root: String,
    /// The remote, normalised (`github.com/acme/widgets`), or `None` for a repository with no
    /// remote (then its folder is its identity).
    pub id: Option<String>,
}

pub trait RepoResolver {
    /// The repository `path` (a file or a folder) is in, if any.
    fn repo_of(&self, path: &str) -> Option<RepoRef>;
}

/// No repositories (tests, and paths from another machine).
pub struct NoRepos;

impl RepoResolver for NoRepos {
    fn repo_of(&self, _path: &str) -> Option<RepoRef> {
        None
    }
}

/// A fixed list of checkouts: `(root, remote id)`. The persona weeks use it, having no disk.
pub struct StaticRepos(pub Vec<(String, String)>);

impl RepoResolver for StaticRepos {
    fn repo_of(&self, path: &str) -> Option<RepoRef> {
        self.0
            .iter()
            .filter(|(root, _)| under(path, root))
            .max_by_key(|(root, _)| root.len())
            .map(|(root, id)| RepoRef {
                root: root.clone(),
                id: Some(id.clone()),
            })
    }
}

/// Whether `path` is `root` or inside it (on a separator).
pub fn under(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches(['/', '\\']);
    path.len() >= root.len()
        && path.as_bytes()[..root.len()].eq_ignore_ascii_case(root.as_bytes())
        && matches!(path.as_bytes().get(root.len()), None | Some(b'/' | b'\\'))
}

/// The real disk: walks up from the path to the folder holding `.git`, and reads its remote.
/// Answers are kept per folder for the resolver's life (one request, one job).
#[derive(Default)]
pub struct FsRepos {
    seen: RefCell<HashMap<PathBuf, Option<RepoRef>>>,
}

/// How far up a path the walk looks for `.git`.
const MAX_DEPTH: usize = 32;

impl FsRepos {
    pub fn new() -> FsRepos {
        FsRepos::default()
    }

    fn lookup(&self, dir: &Path, depth: usize) -> Option<RepoRef> {
        if let Some(hit) = self.seen.borrow().get(dir) {
            return hit.clone();
        }
        let found = if dir.join(".git").exists() {
            Some(RepoRef {
                root: dir.to_string_lossy().into_owned(),
                id: remote_of(&dir.join(".git")),
            })
        } else if depth < MAX_DEPTH {
            dir.parent().and_then(|p| self.lookup(p, depth + 1))
        } else {
            None
        };
        self.seen
            .borrow_mut()
            .insert(dir.to_path_buf(), found.clone());
        found
    }
}

impl RepoResolver for FsRepos {
    fn repo_of(&self, path: &str) -> Option<RepoRef> {
        let p = Path::new(path);
        if !p.is_absolute() {
            return None;
        }
        // A document's folder; a working folder (a terminal's) is its own.
        let dir = if p.is_dir() { p } else { p.parent()? };
        self.lookup(dir, 0)
    }
}

/// The `origin` remote (else the first one) of a `.git` folder, or of the folder a `.git`
/// file points to (worktrees, submodules).
fn remote_of(git: &Path) -> Option<String> {
    let dir = if git.is_file() {
        let text = std::fs::read_to_string(git).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        let target = git.parent()?.join(target);
        // A worktree's own folder has no config; its common folder does.
        match std::fs::read_to_string(target.join("commondir")) {
            Ok(common) => target.join(common.trim()),
            Err(_) => target,
        }
    } else {
        git.to_path_buf()
    };
    let config = std::fs::read_to_string(dir.join("config")).ok()?;
    let mut section = String::new();
    let mut first = None;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.to_string();
            continue;
        }
        if !section.starts_with("[remote ") {
            continue;
        }
        if let Some(url) = line
            .strip_prefix("url")
            .map(str::trim_start)
            .and_then(|r| r.strip_prefix('='))
        {
            let id = normalize_remote(url.trim());
            if section == "[remote \"origin\"]" {
                return id;
            }
            first = first.or(id);
        }
    }
    first
}

/// A remote URL as a stable id: host and path, lowercase, no scheme, user, port or `.git`.
/// `git@github.com:Acme/Widgets.git` and `https://github.com/acme/widgets` are both
/// `github.com/acme/widgets`.
pub fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = if let Some((_, r)) = url.split_once("://") {
        r.to_string()
    } else if let Some((userhost, path)) = url.split_once(':') {
        // scp-like: `git@host:path`.
        if userhost.contains('/') {
            return None; // a local path
        }
        format!("{userhost}/{path}")
    } else {
        return None;
    };
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(&rest);
    let (host, path) = rest.split_once('/')?;
    let host = host.split(':').next()?.to_ascii_lowercase();
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("{host}/{}", path.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_normalise_to_one_id() {
        for url in [
            "git@github.com:Acme/Widgets.git",
            "https://github.com/acme/widgets",
            "https://user@github.com/acme/widgets.git/",
            "ssh://git@github.com:22/acme/widgets.git",
        ] {
            assert_eq!(
                normalize_remote(url).as_deref(),
                Some("github.com/acme/widgets"),
                "{url}"
            );
        }
        assert_eq!(normalize_remote("/srv/git/widgets"), None);
        assert_eq!(normalize_remote("../widgets"), None);
    }

    #[test]
    fn a_checkout_is_found_from_a_file_or_a_folder_inside_it() {
        let t = tempfile_dir();
        let root = t.join("widgets");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join(".git/config"),
            "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/other/widgets\n[remote \"origin\"]\n\turl = git@github.com:Acme/Widgets.git\n",
        )
        .unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        let r = FsRepos::new();
        let want = Some(RepoRef {
            root: root.to_string_lossy().into_owned(),
            id: Some("github.com/acme/widgets".into()),
        });
        assert_eq!(r.repo_of(root.join("src/main.rs").to_str().unwrap()), want);
        assert_eq!(r.repo_of(root.join("src").to_str().unwrap()), want);
        assert_eq!(r.repo_of(t.join("elsewhere.txt").to_str().unwrap()), None);
        assert_eq!(r.repo_of("relative/path"), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    fn tempfile_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "repo-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn static_repos_take_the_deepest_root() {
        let r = StaticRepos(vec![
            ("/u/code".into(), "example.com/all".into()),
            ("/u/code/widgets".into(), "github.com/acme/widgets".into()),
        ]);
        assert_eq!(
            r.repo_of("/u/code/widgets/src/a.rs").unwrap().id.as_deref(),
            Some("github.com/acme/widgets")
        );
        assert_eq!(r.repo_of("/u/code/widgetsx/a.rs").unwrap().root, "/u/code");
        assert!(under("/U/Code/Widgets/a", "/u/code/widgets/"));
        assert!(!under("/u/code/widgets2", "/u/code/widgets"));
    }
}
