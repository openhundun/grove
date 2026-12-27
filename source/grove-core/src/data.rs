//! UI-independent read-only workspace data. Paths are identities; display labels are never lookup keys.
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct WorktreeSnapshot {
    pub path: PathBuf,
    /// Whether this is the primary (main) worktree, which `git worktree list` lists first.
    pub primary: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub locked: bool,
    /// Commits ahead of the branch's upstream, when it has one and the count is known.
    pub ahead: Option<usize>,
    /// Commits behind the branch's upstream, when it has one and the count is known.
    pub behind: Option<usize>,
    /// The branch's upstream, when it tracks one.
    pub upstream: Option<String>,
    /// Whether tracked, staged or untracked changes are uncommitted in this checkout.
    pub dirty: bool,
}
impl WorktreeSnapshot {
    pub fn label(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| self.head.as_deref().map(|head| format!("detached {}", &head[..head.len().min(8)])).unwrap_or_else(|| "unborn".into()))
    }
}

#[derive(Clone, Debug)]
pub struct RepositorySnapshot {
    pub common_dir: PathBuf,
    pub path: PathBuf,
    pub name: String,
    pub workspace_root: bool,
    pub worktree_list: Vec<WorktreeSnapshot>,
}

#[derive(Clone, Debug)]
pub struct WorkspaceSnapshot {
    pub root: PathBuf,
    pub repository_list: Vec<RepositorySnapshot>,
    pub warning_list: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub status: char,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct CommitSummary {
    pub oid: String,
    pub parent_list: Vec<String>,
    pub subject: String,
    pub author: String,
    pub date: String,
    /// Added lines reported by `git log --shortstat`; merge commits have none to report.
    pub additions: Option<usize>,
    /// Deleted lines reported by `git log --shortstat`; merge commits have none to report.
    pub deletions: Option<usize>,
}

/// One possible comparison target: a branch in the local repository, or a branch a remote
/// publishes. The remote name is the pull request's repository dimension; `None` is the local
/// repository itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareBase {
    /// The ref name, such as `main` or `origin/main`.
    pub reference: String,
    /// The remote that publishes this ref; `None` for a local branch.
    pub remote: Option<String>,
}

#[derive(Clone, Debug)]
pub struct WorktreeData {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub upstream: Option<String>,
    pub unstaged_list: Vec<FileChange>,
    pub staged_list: Vec<FileChange>,
    pub commit_list: Vec<CommitSummary>,
    /// Comparison targets, the pull request baseline first.
    pub base_ref_list: Vec<CompareBase>,
    pub file_list: Vec<PathBuf>,
    pub warning_list: Vec<String>,
}

impl WorktreeData {
    /// The distinct comparison repository groups in menu order: this checkout, then each remote
    /// that publishes a branch. `remote` is the repository dimension; `None` is this checkout.
    pub fn compare_repository_list(&self) -> Vec<Option<String>> {
        let mut group_list: Vec<Option<String>> = Vec::new();
        for base in &self.base_ref_list {
            if !group_list.contains(&base.remote) {
                group_list.push(base.remote.clone());
            }
        }
        group_list
    }

    /// Whether the group publishes at least one branch to compare against.
    pub fn has_compare_repository(&self, remote: &Option<String>) -> bool {
        self.base_ref_list.iter().any(|base| &base.remote == remote)
    }

    /// The target repository shown before one is chosen: `origin` when this checkout has it,
    /// otherwise this checkout itself, otherwise the first remote that has branches.
    pub fn default_compare_repository(&self) -> Option<String> {
        let group_list = self.compare_repository_list();
        if group_list.iter().any(|group| group.as_deref() == Some("origin")) {
            return Some("origin".into());
        }
        if group_list.contains(&None) {
            return None;
        }
        group_list.into_iter().flatten().next()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Revision {
    Unstaged,
    Staged,
    Commit(String),
    /// A pull request rehearsal: from the merge base with the given base ref to the working
    /// tree, so committed, staged and unstaged changes are inspected together.
    Comparison(String),
}

#[derive(Clone, Debug)]
pub struct HistoryData {
    pub revision: Revision,
    pub message: String,
    pub file_list: Vec<FileChange>,
    /// Present for `Revision::Comparison`: what the branch adds on top of its base.
    pub compare: Option<CompareRange>,
}

/// One branch comparison against a base ref, split the way a pull request is presented:
/// the commits the branch adds on top of the merge base, plus how far apart the tips are.
#[derive(Clone, Debug)]
pub struct CompareRange {
    /// The base ref the comparison was requested against.
    pub base: String,
    /// The commit the comparison diffs away from.
    pub merge_base: String,
    /// Commits HEAD adds on top of the merge base, newest first (at most the loaded limit).
    pub commit_list: Vec<CommitSummary>,
    /// Commits HEAD adds on top of the base tip; can exceed `commit_list.len()`.
    pub ahead: usize,
    /// Commits the base tip has that HEAD does not.
    pub behind: usize,
    /// Changed files in the whole comparison.
    pub file_count: usize,
    /// Added lines across the whole comparison, when every side is countable.
    pub additions: Option<usize>,
    /// Deleted lines across the whole comparison, when every side is countable.
    pub deletions: Option<usize>,
}

#[derive(Clone, Debug)]
pub enum FileContent {
    Text(Arc<str>),
    Binary,
    Unavailable(String),
}

/// Attribution for an actual working-text line; `line` is 1-based.
#[derive(Clone, Debug)]
pub struct BlameLine {
    pub line: usize,
    pub oid: String,
    pub author: String,
    pub summary: String,
    pub time: i64,
    /// The author's offset from UTC in minutes, so the gutter can show their local date.
    pub timezone: i32,
    pub uncommitted: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DiffBlame {
    pub old: Vec<BlameLine>,
    pub new: Vec<BlameLine>,
}

#[derive(Clone, Debug)]
pub struct FileData {
    pub path: PathBuf,
    pub content: FileContent,
    pub patch: Option<Arc<str>>,
    pub notice: Option<String>,
    /// Loaded only for filesystem previews, against the text in `content`.
    pub blame: Vec<BlameLine>,
    pub blame_notice: Option<String>,
    /// Loaded for revision diffs, blaming each displayed side at its own revision.
    pub diff_blame: Option<DiffBlame>,
}

#[derive(Clone, Debug)]
pub enum ReadRequest {
    Discover { root: PathBuf },
    Worktree { root: PathBuf, path: PathBuf },
    History { root: PathBuf, path: PathBuf, revision: Revision },
    File { root: PathBuf, path: PathBuf, revision: Option<Revision>, file: PathBuf },
}

#[derive(Clone, Debug)]
pub enum ReadResult {
    Workspace(WorkspaceSnapshot),
    Worktree(WorktreeData),
    History(HistoryData),
    File(FileData),
}

#[derive(Clone, Debug)]
pub struct ReadEvent {
    pub workspace: usize,
    pub generation: u64,
    pub result: Result<ReadResult, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(base_list: &[(&str, Option<&str>)]) -> WorktreeData {
        WorktreeData {
            path: PathBuf::from("worktree"),
            branch: Some("feature".into()),
            head: None,
            ahead: None,
            behind: None,
            upstream: None,
            unstaged_list: Vec::new(),
            staged_list: Vec::new(),
            commit_list: Vec::new(),
            base_ref_list: base_list
                .iter()
                .map(|(reference, remote)| CompareBase { reference: (*reference).to_owned(), remote: remote.map(str::to_owned) })
                .collect(),
            file_list: Vec::new(),
            warning_list: Vec::new(),
        }
    }

    #[test]
    fn target_repository_defaults_to_origin_then_this_checkout_then_a_remote() {
        let data = worktree(&[("main", None), ("origin/main", Some("origin")), ("origin/develop", Some("origin"))]);
        assert_eq!(data.compare_repository_list(), vec![None, Some("origin".into())]);
        assert_eq!(data.default_compare_repository(), Some("origin".into()));
        assert!(data.has_compare_repository(&Some("origin".into())));
        assert!(!data.has_compare_repository(&Some("upstream".into())));

        let data = worktree(&[("main", None), ("upstream/main", Some("upstream"))]);
        assert_eq!(data.default_compare_repository(), None);

        let data = worktree(&[("upstream/main", Some("upstream")), ("fork/main", Some("fork"))]);
        assert_eq!(data.default_compare_repository(), Some("upstream".into()));
    }
}
