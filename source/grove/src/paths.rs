//! The three path forms a row can copy: repository-relative, workspace-relative and absolute.
//!
//! A repository-relative path is what Git records and what file rows already show. A
//! workspace-relative path exists only for paths below the opened workspace root, and is the
//! same text as the repository-relative one when the repository *is* the workspace root. A root
//! itself has the relative form `.`, matching what a shell needs to name that directory.
use std::path::Path;

/// `path` below `root` as copyable text; paths outside `root` have no form.
pub fn relative_to(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty() {
        return Some(".".into());
    }
    Some(relative.to_string_lossy().into_owned())
}

/// `path` below the repository/worktree root `repository_root` as copyable text.
pub fn repository_relative(repository_root: &Path, path: &Path) -> Option<String> {
    relative_to(repository_root, path)
}

/// `path` below the opened workspace root as copyable text.
pub fn workspace_relative(root: &Path, path: &Path) -> Option<String> {
    relative_to(root, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_below_the_root_keep_their_relative_spelling() {
        let root = Path::new("/workspace");
        assert_eq!(workspace_relative(root, Path::new("/workspace/atlas/src/main.rs")).as_deref(), Some("atlas/src/main.rs"));
        assert_eq!(workspace_relative(root, Path::new("/workspace/atlas")).as_deref(), Some("atlas"));
        assert_eq!(
            repository_relative(Path::new("/workspace/atlas"), Path::new("/workspace/atlas/src/main.rs")).as_deref(),
            Some("src/main.rs")
        );
    }

    #[test]
    fn a_root_copies_as_the_relative_dot() {
        assert_eq!(relative_to(Path::new("/workspace"), Path::new("/workspace")).as_deref(), Some("."));
        assert_eq!(relative_to(Path::new("/workspace/atlas"), Path::new("/workspace/atlas")).as_deref(), Some("."));
    }

    #[test]
    fn paths_outside_the_root_have_no_relative_form() {
        assert_eq!(workspace_relative(Path::new("/workspace"), Path::new("/elsewhere/atlas")), None);
        assert_eq!(workspace_relative(Path::new("/workspace"), Path::new("/workspace-extra/src")), None);
        assert_eq!(repository_relative(Path::new("/workspace/atlas"), Path::new("/workspace/other/src/main.rs")), None);
    }
}
