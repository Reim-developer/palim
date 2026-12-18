use std::path::{Path, PathBuf};

use super::kind::ServerKind;

/// Nearest ancestor that looks like a project root, else the
/// file's directory. The server is rooted once, at first spawn.
pub(super) fn project_root(path: &Path) -> PathBuf {
    let directory = path.parent().unwrap_or(path);
    let mut current = Some(directory);
    while let Some(candidate) = current {
        for marker in [
            "pyproject.toml",
            "setup.py",
            "package.json",
            "tsconfig.json",
            ".git",
        ] {
            if candidate.join(marker).exists() {
                return candidate.to_path_buf();
            }
        }
        current = candidate.parent();
    }
    directory.to_path_buf()
}

/// Finds the server binary: environment override, then the
/// project's `node_modules/.bin` walking up from the root, then
/// `PATH`. No download: a missing server is reported, not fetched
/// behind the user's back.
pub(super) fn find_binary(kind: ServerKind, root: &Path) -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os(kind.env_override()) {
        let candidate = PathBuf::from(override_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{}.cmd", kind.binary()),
            format!("{}.exe", kind.binary()),
            kind.binary().to_owned(),
        ]
    } else {
        vec![kind.binary().to_owned()]
    };
    let mut current = Some(root);
    while let Some(candidate) = current {
        for name in &names {
            let local = candidate.join("node_modules").join(".bin").join(name);
            if local.is_file() {
                return Some(local);
            }
        }
        current = candidate.parent();
    }
    let path_var = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_var) {
        for name in &names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
