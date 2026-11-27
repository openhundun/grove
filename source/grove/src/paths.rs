//! The three path forms a row can copy: repository-relative, workspace-relative and absolute.
//!
//! A repository-relative path is what Git records and what file rows already show. A
//! workspace-relative path exists only for paths below the opened workspace root, and is the
//! same text as the repository-relative one when the repository *is* the workspace root.
use std::path::Path;

/// `path` below `root` as copyable text; the root itself and paths outside it have no form.
pub fn workspace_relative(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    (!relative.as_os_str().is_empty()).then(|| relative.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_below_the_root_keep_their_relative_spelling() {
        let root = Path::new("/workspace");
        assert_eq!(workspace_relative(root, Path::new("/workspace/atlas/src/main.rs")).as_deref(), Some("atlas/src/main.rs"));
        assert_eq!(workspace_relative(root, Path::new("/workspace/atlas")).as_deref(), Some("atlas"));
    }

    #[test]
    fn the_root_itself_and_outside_paths_have_no_workspace_form() {
        assert_eq!(workspace_relative(Path::new("/workspace"), Path::new("/workspace")), None);
        assert_eq!(workspace_relative(Path::new("/workspace"), Path::new("/elsewhere/atlas")), None);
        assert_eq!(workspace_relative(Path::new("/workspace"), Path::new("/workspace-extra/src")), None);
    }
}
