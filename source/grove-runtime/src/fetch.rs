//! Explicit fetch action; the regular read request bus remains read-only.
use crate::git::discover;
use grove_platform::fetch_git_command;
use std::path::Path;

/// Runs `git fetch --all` once for every repository discovered under `root`.
pub fn fetch_all(root: &Path) -> Result<(), String> {
    let workspace = discover(root)?;
    let mut error_list = Vec::new();
    for repository in &workspace.repository_list {
        let result = match fetch_git_command(&repository.path).args(["fetch", "--all"]).output() {
            Ok(output) if output.status.success() => continue,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let message = stderr.trim();
                if message.is_empty() {
                    format!("{}: git fetch exited with {}", repository.name, output.status)
                } else {
                    format!("{}: {message}", repository.name)
                }
            }
            Err(error) => format!("{}: {error}", repository.name),
        };
        error_list.push(result);
    }
    if error_list.is_empty() { Ok(()) } else { Err(error_list.join("; ")) }
}
