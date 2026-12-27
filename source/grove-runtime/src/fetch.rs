//! Explicit fetch action; the regular read request bus remains read-only.
use grove_platform::canonicalize_path;
use grove_platform::fetch_git_command;
use std::path::Path;

/// Runs `git fetch --all` in the repository containing `path`.
pub fn fetch_all(path: &Path) -> Result<(), String> {
    let path = canonicalize_path(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let output = fetch_git_command(&path).args(["fetch", "--all"]).output().map_err(|error| format!("{}: {error}", path.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    if message.is_empty() {
        Err(format!("{}: git fetch exited with {}", path.display(), output.status))
    } else {
        Err(format!("{}: {message}", path.display()))
    }
}
