//! Workspace filesystem watching: one recursive native watcher per workspace root.
//!
//! Events are classified where they are cheap to classify (in the watcher callback) and then
//! collapsed by the owner into a quiet window, so one editor save or one `git` command produces
//! one refresh. Generated trees are dropped here: their churn never changes what Grove shows,
//! while tracked trees such as `vendor/` stay watched.
use notify::EventKind;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How long after the last event a refresh runs; a burst still becomes one refresh.
pub const QUIET: Duration = Duration::from_millis(220);

/// At most this many changed paths are kept for matching the open preview; beyond it the batch
/// counts as a wholesale change.
const MAX_PATH: usize = 4096;

/// Generated trees whose writes never reach the refresh decision.
const IGNORED_DIRECTORY: [&str; 7] = ["target", "node_modules", ".venv", "venv", ".cache", "__pycache__", ".dart_tool"];

/// What changed, in the terms the UI already knows how to refresh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Working-tree content below this path: file list, status, preview and diff.
    Files(PathBuf),
    /// Git metadata (index, HEAD, refs): branch, status, history and working revisions.
    Git(PathBuf),
    /// A `.git` entry appeared or vanished: repository discovery.
    Repositories,
}

/// One debounced run of changes, merged by kind.
#[derive(Default)]
pub struct Batch {
    pub repositories: bool,
    pub git: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub truncated: bool,
}

impl Batch {
    pub fn push(&mut self, change: Change) {
        match change {
            Change::Repositories => self.repositories = true,
            Change::Git(path) => {
                if self.git.len() < MAX_PATH {
                    self.git.push(path);
                } else {
                    self.repositories = true;
                }
            }
            Change::Files(path) => {
                if self.files.len() < MAX_PATH {
                    self.files.push(path);
                } else {
                    self.truncated = true;
                }
            }
        }
    }

    /// Whether the batch touches working-tree content at all.
    pub fn has_files(&self) -> bool {
        !self.files.is_empty() || self.truncated
    }
}

/// Git-ignored directory roots shared between the watcher callback and workspace snapshots.
#[derive(Clone, Default)]
pub struct IgnoreFilter {
    path_list: Arc<std::sync::RwLock<Vec<PathBuf>>>,
}

impl IgnoreFilter {
    pub fn new(path_list: Vec<PathBuf>) -> Self {
        Self { path_list: Arc::new(std::sync::RwLock::new(path_list)) }
    }

    pub fn set(&self, path_list: Vec<PathBuf>) {
        if let Ok(mut stored) = self.path_list.write() {
            *stored = path_list;
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.path_list.read().is_ok_and(|path_list| path_list.iter().any(|prefix| path.starts_with(prefix)))
    }
}

/// A running watcher and the channel its classifications arrive on.
pub struct Watch {
    /// Dropping it ends OS-level watching; the owning task keeps it alive.
    pub watcher: RecommendedWatcher,
    pub receiver: smol::channel::Receiver<Change>,
    /// Shared with the workspace so every snapshot can update the ignored roots.
    pub ignored: IgnoreFilter,
}

/// Watches `root` recursively, if the platform watcher can be created and started.
pub fn start(root: &Path, ignored_path_list: Vec<PathBuf>) -> Option<Watch> {
    let root = grove_platform::canonicalize_path(root).ok()?;
    let (sender, receiver) = smol::channel::unbounded();
    let ignored = IgnoreFilter::new(ignored_path_list);
    let filter = ignored.clone();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else { return };
        // Reading never changes what the panel shows.
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        // Overflow or a backend gap means "anything may have changed": rediscover the workspace.
        if event.need_rescan() {
            let _ = sender.try_send(Change::Repositories);
        }
        for path in &event.paths {
            if filter.contains(path) {
                continue;
            }
            if let Some(change) = classify(path, event.kind) {
                // Unbounded: the owner collapses a burst into one refresh, so dropping here would
                // lose the only signal for that burst.
                let _ = sender.try_send(change);
            }
        }
    })
    .ok()?;
    watcher.watch(&root, RecursiveMode::Recursive).ok()?;
    Some(Watch { watcher, receiver, ignored })
}

/// Whether `path` is a directory that now holds a `.git` entry, as a worktree just created does.
pub fn holds_repository(path: &Path) -> bool {
    path.is_dir() && path.join(".git").exists()
}

/// Which refresh family a changed path belongs to; `None` means the change cannot affect the UI.
///
/// `kind` matters for the Git directory itself: on imprecise backends (macOS FSEvents without
/// file events) every write inside it is reported as a change *of* the directory, so only an
/// appearing or disappearing `.git` entry can mean repository discovery.
pub fn classify(path: &Path, kind: EventKind) -> Option<Change> {
    let mut component_list = path.components();
    while let Some(component) = component_list.next() {
        let Component::Normal(name) = component else { continue };
        if name == ".git" {
            let rest: Vec<&std::ffi::OsStr> = component_list
                .filter_map(|component| match component {
                    Component::Normal(name) => Some(name),
                    _ => None,
                })
                .collect();
            let Some(first) = rest.first() else {
                return match kind {
                    EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any => Some(Change::Repositories),
                    _ => Some(Change::Git(path.to_owned())),
                };
            };
            if rest.iter().any(|name| name.to_string_lossy().ends_with(".lock")) {
                return None;
            }
            if first == &std::ffi::OsStr::new("worktrees") && (rest.len() == 1 || matches!(kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any)) {
                return Some(Change::Repositories);
            }
            // History object churn and reflogs follow the refs they were caused by.
            return match *first {
                name if name == "objects" || name == "logs" || name == "lfs" => None,
                _ => Some(Change::Git(path.to_owned())),
            };
        }
        if IGNORED_DIRECTORY.iter().any(|ignored| name == *ignored) {
            return None;
        }
    }
    if path.file_name().is_some_and(|name| name == ".gitignore") {
        return Some(Change::Repositories);
    }
    Some(Change::Files(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(path: &str) -> Option<Change> {
        classify(Path::new(path), EventKind::Modify(notify::event::ModifyKind::Any))
    }

    #[test]
    fn working_tree_edits_ask_for_a_worktree_refresh() {
        assert_eq!(kind("/workspace/atlas/src/main.rs"), Some(Change::Files(PathBuf::from("/workspace/atlas/src/main.rs"))));
        // Vendored sources are tracked, so they stay watched.
        assert_eq!(
            kind("/workspace/grove/vendor/ely-git/src/viewer.rs"),
            Some(Change::Files(PathBuf::from("/workspace/grove/vendor/ely-git/src/viewer.rs")))
        );
    }

    #[test]
    fn a_new_worktree_directory_asks_for_repository_discovery() {
        let root = std::env::temp_dir().join(format!("grove-worktree-{}", std::process::id()));
        let worktree = root.join("feature");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: /workspace/main/.git/worktrees/feature").unwrap();
        assert!(holds_repository(&worktree));
        assert!(!holds_repository(&worktree.join(".git")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn git_metadata_asks_for_status_and_history() {
        for path in [
            "/workspace/atlas/.git/index",
            "/workspace/atlas/.git/HEAD",
            "/workspace/atlas/.git/refs/heads/main",
            "/workspace/atlas/.git/worktrees/feature/index",
            "/workspace/atlas/.git/packed-refs",
        ] {
            assert_eq!(kind(path), Some(Change::Git(PathBuf::from(path))), "{path}");
        }
    }

    #[test]
    fn git_directory_lifecycle_changes_repository_discovery() {
        for kind in [EventKind::Create(notify::event::CreateKind::Any), EventKind::Remove(notify::event::RemoveKind::Any), EventKind::Any] {
            assert_eq!(classify(Path::new("/workspace/atlas/.git"), kind), Some(Change::Repositories));
            assert_eq!(classify(Path::new("/workspace/atlas/nested/.git"), kind), Some(Change::Repositories));
        }
        // Imprecise backends report writes below `.git` as a modification of the directory itself.
        assert_eq!(kind("/workspace/atlas/.git"), Some(Change::Git(PathBuf::from("/workspace/atlas/.git"))));
        assert_eq!(
            classify(Path::new("/workspace/atlas/.git/worktrees"), EventKind::Modify(notify::event::ModifyKind::Any)),
            Some(Change::Repositories)
        );
        for kind in [EventKind::Create(notify::event::CreateKind::Any), EventKind::Remove(notify::event::RemoveKind::Any), EventKind::Any] {
            assert_eq!(classify(Path::new("/workspace/atlas/.git/worktrees/feature"), kind), Some(Change::Repositories));
            assert_eq!(classify(Path::new("/workspace/atlas/.git/worktrees/feature/HEAD"), kind), Some(Change::Repositories));
        }
    }

    #[test]
    fn object_store_reflog_and_generated_tree_churn_is_ignored() {
        for path in [
            "/workspace/atlas/.git/objects/ab/cdef",
            "/workspace/atlas/.git/logs/HEAD",
            "/workspace/atlas/.git/lfs/objects/x",
            "/workspace/atlas/.git/index.lock",
            "/workspace/atlas/.git/worktrees/feature/index.lock",
            "/workspace/atlas/target/debug/grove",
            "/workspace/atlas/node_modules/pkg/index.js",
            "/workspace/atlas/.venv/lib/python.py",
            "/workspace/atlas/.cache/x",
            "/workspace/atlas/src/__pycache__/x.pyc",
        ] {
            assert_eq!(kind(path), None, "{path}");
        }
    }

    #[test]
    fn batch_keeps_every_kind_until_the_owner_refreshes_once() {
        let mut batch = Batch::default();
        assert!(!batch.has_files());
        batch.push(Change::Git(PathBuf::from("/workspace/atlas/.git/index")));
        batch.push(Change::Files(PathBuf::from("/workspace/atlas/src/main.rs")));
        batch.push(Change::Repositories);
        assert!(!batch.git.is_empty() && batch.repositories);
        assert!(batch.has_files());
        assert_eq!(batch.files, [PathBuf::from("/workspace/atlas/src/main.rs")]);
        assert_eq!(batch.git, [PathBuf::from("/workspace/atlas/.git/index")]);
    }

    #[test]
    fn gitignore_edits_ask_for_repository_discovery() {
        assert_eq!(kind("/workspace/.gitignore"), Some(Change::Repositories));
        assert_eq!(kind("/workspace/atlas/.gitignore"), Some(Change::Repositories));
        assert_eq!(
            classify(Path::new("/workspace/atlas/.gitignore"), EventKind::Create(notify::event::CreateKind::Any)),
            Some(Change::Repositories)
        );
        assert_eq!(kind("/workspace/atlas/target/.gitignore"), None);
    }

    #[test]
    fn ignore_filter_matches_prefixes_and_shares_updates() {
        let filter = IgnoreFilter::new(vec![PathBuf::from("/workspace/.agents/__data__"), PathBuf::from("/workspace/atlas/target")]);
        let watch_filter = filter.clone();
        assert!(watch_filter.contains(Path::new("/workspace/.agents/__data__")));
        assert!(watch_filter.contains(Path::new("/workspace/.agents/__data__/cache/entry")));
        assert!(watch_filter.contains(Path::new("/workspace/atlas/target/debug/grove")));
        assert!(!watch_filter.contains(Path::new("/workspace/.agents/__worktree__/grove")));
        assert!(!watch_filter.contains(Path::new("/workspace/atlas/targeted/file")));
        filter.set(vec![PathBuf::from("/workspace/generated")]);
        assert!(watch_filter.contains(Path::new("/workspace/generated/out.rs")));
        assert!(!watch_filter.contains(Path::new("/workspace/.agents/__data__/cache/entry")));
    }
}
