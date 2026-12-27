//! 只读 Git CLI 适配器；参数结构化，不暴露 shell 或修改命令。
//!
//! 文本侧预览上限为 2 MiB。完整上下文 diff 的显示上限为 12 MiB，覆盖两侧文本、逐行前缀及元数据。
//! Git 输出不截断；超限、二进制和不支持的冲突比较通过可见提示说明。
//! Files 预览的 blame 只查询一次，以已读取文本通过 stdin 对照 HEAD；无法逐行对应时显示提示，不借用历史行归属。
use crate::fs;
use grove_core::data::*;
use grove_platform::canonicalize_path;
use grove_platform::git_path_bytes;
use grove_platform::path_from_git_bytes;
use grove_platform::read_only_git_command;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::Output;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

const MAX_DIFF_BYTES: u64 = 6 * fs::MAX_TEXT_BYTES;
const WORKTREE_COMMIT_CACHE_LIMIT: usize = 64;

fn output(path: &Path, argument_list: &[&OsStr]) -> Result<Output, String> {
    read_only_git_command(path).args(argument_list).output().map_err(|error| format!("git: {error}"))
}
fn run(path: &Path, argument_list: &[&str]) -> Result<Vec<u8>, String> {
    let argument_list: Vec<&OsStr> = argument_list.iter().map(OsStr::new).collect();
    checked(output(path, &argument_list)?)
}
fn checked(output: Output) -> Result<Vec<u8>, String> {
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}
fn text(byte_list: Vec<u8>) -> Result<String, String> {
    String::from_utf8(byte_list).map_err(|_| "Git metadata is not UTF-8".into())
}
fn line(path: &Path, argument_list: &[&str]) -> Result<String, String> {
    Ok(text(run(path, argument_list)?)?.trim_end_matches(['\r', '\n']).to_owned())
}

fn parallel_map<T, R>(item_list: &[T], task: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    if item_list.len() <= 1 {
        return item_list.iter().map(task).collect();
    }
    let worker_count = std::thread::available_parallelism().map(|count| count.get()).unwrap_or(4).clamp(2, 8).min(item_list.len());
    let next_index = AtomicUsize::new(0);
    let result_mutex = Mutex::new((0..item_list.len()).map(|_| None).collect::<Vec<Option<R>>>());
    let task_ref = &task;
    let mut panic_payload = None;
    std::thread::scope(|scope| {
        let mut handle_list = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next_index = &next_index;
            let result_mutex = &result_mutex;
            handle_list.push(scope.spawn(move || {
                loop {
                    let index = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = item_list.get(index) else {
                        break;
                    };
                    let result = task_ref(item);
                    result_mutex.lock().unwrap()[index] = Some(result);
                }
            }));
        }
        for handle in handle_list {
            if let Err(payload) = handle.join()
                && panic_payload.is_none()
            {
                panic_payload = Some(payload);
            }
        }
    });
    if let Some(payload) = panic_payload {
        std::panic::resume_unwind(payload);
    }
    result_mutex.into_inner().unwrap().into_iter().map(|result| result.expect("parallel work result missing")).collect()
}

pub fn ignored_directories(root: &Path) -> Vec<PathBuf> {
    let Ok(root) = canonicalize_path(root) else {
        return Vec::new();
    };
    let Ok(byte_list) = run(&root, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"]) else {
        return Vec::new();
    };
    let mut ignored_path_list = Vec::new();
    for field in byte_list.split(|byte| *byte == 0).filter(|field| !field.is_empty()) {
        let path = path_from_git_bytes(field);
        if !path.components().all(|component| matches!(component, Component::Normal(_))) {
            continue;
        }
        let path = path.components().collect::<PathBuf>();
        ignored_path_list.push(root.join(path));
    }
    ignored_path_list.sort();
    ignored_path_list.dedup();
    ignored_path_list
}

enum CandidateOutcome {
    Duplicate,
    Repository,
    Warning(String),
}

pub fn discover(root: &Path) -> Result<WorkspaceSnapshot, String> {
    let root = canonicalize_path(root).map_err(|error| error.to_string())?;
    let mut ignored_path_list = ignored_directories(&root);
    let (candidate_list, mut warning_list) = fs::repository_candidates(&root, &ignored_path_list)?;
    let common_result_list = parallel_map(&candidate_list, |candidate| {
        line(candidate, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).and_then(|common| fs::within(&root, &PathBuf::from(common)))
    });
    let mut seen_common_set = HashSet::new();
    let mut candidate_outcome_list = Vec::with_capacity(candidate_list.len());
    let mut repository_query_list = Vec::new();
    for (candidate, result) in candidate_list.iter().zip(common_result_list) {
        match result {
            Ok(common) => {
                if seen_common_set.insert(common.clone()) {
                    candidate_outcome_list.push(CandidateOutcome::Repository);
                    repository_query_list.push((candidate.clone(), common));
                } else {
                    candidate_outcome_list.push(CandidateOutcome::Duplicate);
                }
            }
            Err(error) => candidate_outcome_list.push(CandidateOutcome::Warning(format!("{}: {error}", candidate.display()))),
        }
    }
    let listing_result_list = parallel_map(&repository_query_list, |(candidate, _)| run(candidate, &["worktree", "list", "--porcelain", "-z"]));
    let mut prepared_list: Vec<Result<Option<RepositorySnapshot>, String>> = Vec::with_capacity(repository_query_list.len());
    for ((_candidate, common), listing_result) in repository_query_list.into_iter().zip(listing_result_list) {
        let listing = match listing_result {
            Ok(listing) => listing,
            Err(error) => {
                prepared_list.push(Err(error));
                continue;
            }
        };
        let mut worktree_list = parse_worktrees(&listing);
        worktree_list.retain(|worktree| canonicalize_path(&worktree.path).is_ok_and(|path| path.starts_with(&root)));
        for worktree in &mut worktree_list {
            worktree.path = canonicalize_path(&worktree.path).map_err(|error| error.to_string())?;
        }
        if worktree_list.is_empty() {
            prepared_list.push(Ok(None));
            continue;
        }
        let path = worktree_list[0].path.clone();
        let workspace_root = worktree_list.iter().any(|worktree| worktree.path == root);
        let name = if workspace_root {
            root.file_name().unwrap_or_default().to_string_lossy().into_owned()
        } else {
            let directory = common.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
            directory.strip_suffix("--main").unwrap_or(&directory).to_owned()
        };
        prepared_list.push(Ok(Some(RepositorySnapshot { common_dir: common, path, name, workspace_root, worktree_list })));
    }
    let mut worktree_path_list = Vec::new();
    for result in &prepared_list {
        if let Ok(Some(repository)) = result {
            worktree_path_list.extend(repository.worktree_list.iter().map(|worktree| worktree.path.clone()));
        }
    }
    let state_result_list = parallel_map(&worktree_path_list, |path| read_worktree_state(path));
    let mut state_result_iter = state_result_list.into_iter();
    let mut prepared_iter = prepared_list.into_iter();
    let mut repository_map = BTreeMap::<PathBuf, RepositorySnapshot>::new();
    for outcome in candidate_outcome_list {
        match outcome {
            CandidateOutcome::Duplicate => {}
            CandidateOutcome::Warning(warning) => warning_list.push(warning),
            CandidateOutcome::Repository => match prepared_iter.next().expect("repository result missing") {
                Err(error) => warning_list.push(error),
                Ok(None) => {}
                Ok(Some(mut repository)) => {
                    for worktree in &mut repository.worktree_list {
                        match state_result_iter.next().expect("worktree state result missing") {
                            Ok(state) => {
                                worktree.dirty = state.dirty;
                                worktree.upstream = state.upstream;
                                worktree.ahead = state.ahead;
                                worktree.behind = state.behind;
                                ignored_path_list.extend(state.ignored_path_list);
                            }
                            Err(error) => warning_list.push(format!("{}: {error}", worktree.path.display())),
                        }
                    }
                    repository_map.insert(repository.common_dir.clone(), repository);
                }
            },
        }
    }
    let mut repository_list: Vec<_> = repository_map.into_values().collect();
    repository_list.sort_by(|left, right| right.workspace_root.cmp(&left.workspace_root).then(left.name.cmp(&right.name)));
    ignored_path_list.sort();
    ignored_path_list.dedup();
    Ok(WorkspaceSnapshot { root, ignored_path_list, repository_list, warning_list })
}

fn parse_worktrees(byte_list: &[u8]) -> Vec<WorktreeSnapshot> {
    let mut worktree_list = Vec::new();
    let mut current: Option<WorktreeSnapshot> = None;
    for field in byte_list.split(|byte| *byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            if let Some(worktree) = current.take() {
                worktree_list.push(worktree);
            }
            current = Some(WorktreeSnapshot {
                path: path_from_git_bytes(path),
                primary: worktree_list.is_empty(),
                branch: None,
                head: None,
                locked: false,
                ahead: None,
                behind: None,
                upstream: None,
                dirty: false,
            });
        } else if let Some(worktree) = &mut current {
            if let Some(head) = field.strip_prefix(b"HEAD ")
                && !head.iter().all(|byte| *byte == b'0')
            {
                worktree.head = Some(String::from_utf8_lossy(head).into_owned());
            }
            if let Some(branch) = field.strip_prefix(b"branch refs/heads/") {
                worktree.branch = Some(String::from_utf8_lossy(branch).into_owned());
            }
            if field.starts_with(b"locked") {
                worktree.locked = true;
            }
        }
    }
    if let Some(worktree) = current {
        worktree_list.push(worktree);
    }
    worktree_list
}

/// One checkout's cleanliness and distance to its upstream, from Git's own branch header.
struct WorktreeState {
    branch: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    ahead: Option<usize>,
    behind: Option<usize>,
    dirty: bool,
    ignored_path_list: Vec<PathBuf>,
}

/// Reads a checkout's porcelain branch header: branch, head, upstream, ahead/behind and cleanliness.
fn read_worktree_state(path: &Path) -> Result<WorktreeState, String> {
    let raw = run(path, &["status", "--porcelain=v2", "--branch", "--untracked-files=normal", "--ignored=matching", "-z"])?;
    parse_worktree_state(path, &raw)
}

/// Reads only the branch and cleanliness state used by targeted badge refreshes.
fn read_worktree_status(path: &Path) -> Result<WorktreeState, String> {
    let raw = run(path, &["status", "--porcelain=v2", "--branch", "--untracked-files=normal", "-z"])?;
    parse_worktree_state(path, &raw)
}

fn parse_worktree_state(path: &Path, raw: &[u8]) -> Result<WorktreeState, String> {
    let mut state = WorktreeState {
        branch: None,
        head: None,
        upstream: None,
        ahead: None,
        behind: None,
        dirty: false,
        ignored_path_list: Vec::new(),
    };
    for field in raw.split(|byte| *byte == 0).filter(|field| !field.is_empty()) {
        if let Some(value) = field.strip_prefix(b"# branch.oid ") {
            if value != b"(initial)" {
                state.head = Some(String::from_utf8_lossy(value).into_owned());
            }
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.head ") {
            if value != b"(detached)" {
                state.branch = Some(String::from_utf8_lossy(value).into_owned());
            }
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.upstream ") {
            state.upstream = Some(String::from_utf8_lossy(value).into_owned());
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.ab ") {
            let value = String::from_utf8_lossy(value);
            let mut part_iter = value.split_whitespace();
            state.ahead = part_iter.next().and_then(|value| value.trim_start_matches('+').parse().ok());
            state.behind = part_iter.next().and_then(|value| value.trim_start_matches('-').parse().ok());
            continue;
        }
        if let Some(value) = field.strip_prefix(b"! ") {
            let value = value.strip_suffix(b"/").unwrap_or(value);
            let entry = path_from_git_bytes(value);
            if fs::relative(&entry).is_ok() {
                state.ignored_path_list.push(path.join(entry.components().collect::<PathBuf>()));
            }
            continue;
        }
        if !field.starts_with(b"# ") {
            state.dirty = true;
        }
    }
    Ok(state)
}

/// Re-reads branch and cleanliness for the named checkouts only, for targeted Git-refresh updates.
pub fn worktree_states(root: &Path, path_list: &[PathBuf]) -> Result<Vec<WorktreeSnapshot>, String> {
    let root = canonicalize_path(root).map_err(|error| error.to_string())?;
    let state_list: Vec<Result<(PathBuf, WorktreeState), String>> = parallel_map(path_list, |path| {
        let path = fs::within(&root, path)?;
        let state = read_worktree_status(&path)?;
        Ok((path, state))
    });
    let mut snapshot_list = Vec::with_capacity(state_list.len());
    for result in state_list {
        let (path, state) = result?;
        snapshot_list.push(WorktreeSnapshot {
            path,
            primary: false,
            branch: state.branch,
            head: state.head,
            locked: false,
            ahead: state.ahead,
            behind: state.behind,
            upstream: state.upstream,
            dirty: state.dirty,
        });
    }
    Ok(snapshot_list)
}

fn nested_repository_paths(worktree: &Path, change_list: &[FileChange]) -> Vec<PathBuf> {
    let mut repository_path_list = Vec::new();
    for change in change_list.iter().filter(|change| change.status == '?') {
        if fs::relative(&change.path).is_err() {
            continue;
        }
        let relative_path: PathBuf = change.path.components().collect();
        if worktree.join(&relative_path).join(".git").exists() {
            repository_path_list.push(relative_path);
        }
    }
    repository_path_list.sort();
    repository_path_list.dedup();
    repository_path_list
}

pub fn worktree(root: &Path, path: &Path) -> Result<WorktreeData, String> {
    let path = fs::within(root, path)?;
    let raw = run(&path, &["status", "--porcelain=v2", "--branch", "--untracked-files=all", "-z"])?;
    let mut data = parse_status(&raw, path.clone())?;
    let nested_repository_list = nested_repository_paths(&path, &data.unstaged_list);
    data.unstaged_list.retain(|change| !nested_repository_list.contains(&change.path));
    if let Some(head) = data.head.clone() {
        data.commit_list = cached_worktree_commits(&path, &head)?;
        data.base_ref_list = comparison_base_list(&path, data.branch.as_deref())?;
    }
    let files = run(&path, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"])?;
    // The index still names tracked files removed from the working tree; the filesystem tree
    // must not, or a CLI `rm` would leave stale rows behind every refresh.
    let deleted_set: HashSet<&Path> = data.unstaged_list.iter().filter(|change| change.status == 'D').map(|change| change.path.as_path()).collect();
    let mut path_set = HashSet::new();
    data.file_list = files
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(path_from_git_bytes)
        .filter(|file| {
            fs::relative(file).is_ok() && !nested_repository_list.iter().any(|repository| file.starts_with(repository)) && !deleted_set.contains(file.as_path()) && path_set.insert(file.clone())
        })
        .collect();
    data.file_list.sort();
    apply_numstat(&mut data.unstaged_list, &run(&path, &["diff", "--no-ext-diff", "--no-textconv", "--find-renames", "--numstat", "-z"])?);
    // Untracked files have no numstat record; their line counts keep the row's totals honest.
    for change in data.unstaged_list.iter_mut().filter(|change| change.status == '?') {
        (change.additions, change.deletions) = untracked_numstat(root, &path, &change.path);
    }
    apply_numstat(
        &mut data.staged_list,
        &run(&path, &["diff", "--cached", "--no-ext-diff", "--no-textconv", "--find-renames", "--numstat", "-z"])?,
    );
    Ok(data)
}

/// The comparison targets this checkout offers, grouped the way a pull request names repositories.
///
/// The first entry is the pull-request baseline. Local branches precede remote ones so the menu
/// can group by repository: `remote: None` is this repository, `Some(remote)` a remote's copy.
fn comparison_base_list(path: &Path, branch: Option<&str>) -> Result<Vec<CompareBase>, String> {
    let remote_list: Vec<String> = line(path, &["remote"])?.lines().map(str::to_owned).collect();
    let reference_list: Vec<String> = line(path, &["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"])?
        .lines()
        .filter(|reference| !reference.is_empty() && !reference.ends_with("/HEAD"))
        .map(str::to_owned)
        .collect();
    let mut base_list: Vec<CompareBase> = reference_list
        .iter()
        .filter(|reference| Some(reference.as_str()) != branch)
        .map(|reference| CompareBase { reference: reference.clone(), remote: remote_of(reference, &remote_list) })
        .collect();
    // A stable sort keeps refname order inside each repository group.
    base_list.sort_by(|left, right| left.remote.is_some().cmp(&right.remote.is_some()).then_with(|| left.remote.cmp(&right.remote)));
    if let Some(baseline) = baseline_ref(path, branch, &reference_list, &remote_list)?
        && let Some(index) = base_list.iter().position(|base| base.reference == baseline)
    {
        let baseline = base_list.remove(index);
        base_list.insert(0, baseline);
    }
    Ok(base_list)
}

/// The remote that publishes a ref, when any; local branches carry none.
fn remote_of(reference: &str, remote_list: &[String]) -> Option<String> {
    remote_list.iter().find(|remote| reference.starts_with(&format!("{remote}/"))).cloned()
}

/// The branch a pull request from this checkout targets: the remote's default branch when the
/// local copy is stale, else the local default branch, else the branch this one was cut from.
fn baseline_ref(path: &Path, branch: Option<&str>, reference_list: &[String], remote_list: &[String]) -> Result<Option<String>, String> {
    let mut candidate_list = Vec::new();
    if let Some((_, name)) = remote_default_branch(path)? {
        candidate_list.push(name);
    }
    if let Some(branch) = branch
        && let Ok(merge) = line(path, &["config", "--get", &format!("branch.{branch}.merge")])
        && let Some(name) = merge.strip_prefix("refs/heads/")
    {
        candidate_list.push(name.to_owned());
    }
    candidate_list.extend(["main".to_owned(), "master".to_owned()]);
    for name in candidate_list {
        if let Some(baseline) = baseline_candidate(path, reference_list, remote_list, &name, branch)? {
            return Ok(Some(baseline));
        }
    }
    Ok(None)
}

/// One candidate baseline name resolved to an existing ref. A local branch with no commits of
/// its own that the remote copy lacks is stale, so the request's remote tip is used instead.
fn baseline_candidate(path: &Path, reference_list: &[String], remote_list: &[String], name: &str, branch: Option<&str>) -> Result<Option<String>, String> {
    let is_remote = |reference: &String| remote_list.iter().any(|remote| reference.starts_with(&format!("{remote}/")));
    let local = reference_list.iter().any(|reference| reference == name && !is_remote(reference)).then(|| name.to_owned());
    let remote = remote_list
        .iter()
        .find(|remote| *remote == "origin")
        .into_iter()
        .chain(remote_list.iter().filter(|remote| *remote != "origin"))
        .map(|remote| format!("{remote}/{name}"))
        .find(|reference| reference_list.iter().any(|candidate| candidate == reference));
    if local.as_deref() == branch {
        return Ok(remote);
    }
    match (local, remote) {
        (Some(local), Some(remote)) => {
            // An unreadable distance keeps the local baseline rather than failing the read.
            let counts = line(path, &["rev-list", "--count", "--left-right", &format!("{local}...{remote}")]).unwrap_or_default();
            let mut count_iter = counts.split_whitespace();
            let local_only: usize = count_iter.next().and_then(|value| value.parse().ok()).unwrap_or(1);
            let remote_only: usize = count_iter.next().and_then(|value| value.parse().ok()).unwrap_or(0);
            Ok(Some(if local_only == 0 && remote_only > 0 { remote } else { local }))
        }
        (local, remote) => Ok(local.or(remote)),
    }
}

/// The default branch a remote advertises through its symbolic `HEAD`, preferring `origin`.
fn remote_default_branch(path: &Path) -> Result<Option<(String, String)>, String> {
    let raw = line(path, &["for-each-ref", "--format=%(refname:short)%09%(symref)", "refs/remotes"])?;
    let mut default_list = Vec::new();
    for record in raw.lines() {
        let Some((reference, symbol)) = record.split_once('\t') else { continue };
        let Some((remote, _)) = reference.split_once('/') else { continue };
        let Some(name) = symbol.strip_prefix(&format!("refs/remotes/{remote}/")) else { continue };
        default_list.push((remote.to_owned(), name.to_owned()));
    }
    let index = default_list.iter().position(|(remote, _)| remote == "origin").unwrap_or(0);
    Ok(default_list.into_iter().nth(index))
}

fn parse_status(byte_list: &[u8], path: PathBuf) -> Result<WorktreeData, String> {
    let mut data = WorktreeData {
        path,
        branch: None,
        head: None,
        ahead: None,
        behind: None,
        upstream: None,
        unstaged_list: Vec::new(),
        staged_list: Vec::new(),
        commit_list: Vec::new(),
        base_ref_list: Vec::new(),
        file_list: Vec::new(),
        warning_list: Vec::new(),
    };
    let mut field_iter = byte_list.split(|byte| *byte == 0);
    while let Some(field) = field_iter.next() {
        if let Some(value) = field.strip_prefix(b"# branch.oid ") {
            if value != b"(initial)" {
                data.head = Some(String::from_utf8_lossy(value).into_owned());
            }
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.head ") {
            if value != b"(detached)" {
                data.branch = Some(String::from_utf8_lossy(value).into_owned());
            }
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.upstream ") {
            data.upstream = Some(String::from_utf8_lossy(value).into_owned());
            continue;
        }
        if let Some(value) = field.strip_prefix(b"# branch.ab ") {
            let value = String::from_utf8_lossy(value);
            let mut part_iter = value.split_whitespace();
            data.ahead = part_iter.next().and_then(|value| value.trim_start_matches('+').parse().ok());
            data.behind = part_iter.next().and_then(|value| value.trim_start_matches('-').parse().ok());
            continue;
        }
        if let Some(value) = field.strip_prefix(b"? ") {
            data.unstaged_list
                .push(FileChange { path: path_from_git_bytes(value), old_path: None, status: '?', additions: None, deletions: None });
            continue;
        }
        let field_count = match field.first() {
            Some(b'1') => 9,
            Some(b'2') => 10,
            Some(b'u') => 11,
            _ => continue,
        };
        let part_list: Vec<_> = field.splitn(field_count, |byte| *byte == b' ').collect();
        if part_list.len() != field_count || part_list[1].len() != 2 {
            return Err("Invalid Git porcelain v2 record".into());
        }
        let path = path_from_git_bytes(part_list[field_count - 1]);
        let old_path = if field[0] == b'2' {
            Some(path_from_git_bytes(field_iter.next().ok_or("Missing rename source")?))
        } else {
            None
        };
        for (column, list) in [(0, &mut data.staged_list), (1, &mut data.unstaged_list)] {
            let status = part_list[1][column] as char;
            if status != '.' {
                list.push(FileChange {
                    path: path.clone(),
                    old_path: old_path.clone(),
                    status: if field[0] == b'u' { 'U' } else { status },
                    additions: None,
                    deletions: None,
                });
            }
        }
    }
    Ok(data)
}

/// The newest commits of one revision range, with their line counts, from Git's own walk.
///
/// Each record starts with a unit separator so a `--shortstat` line can be attached to the
/// commit above it without confusing it with the metadata itself.
fn commits(path: &Path, range: &str) -> Result<Vec<CommitSummary>, String> {
    let raw = run(
        path,
        &[
            "log",
            "-150",
            "--topo-order",
            "--no-show-signature",
            "--format=%x1f%H%x1f%P%x1f%an%x1f%ad%x1f%s%x1f",
            "--date=format-local:%Y-%m-%d %H:%M:%S",
            "--shortstat",
            range,
            "--",
        ],
    )?;
    let mut commit_list: Vec<CommitSummary> = Vec::new();
    for line in String::from_utf8_lossy(&raw).split('\n') {
        let Some(fields) = line.strip_prefix('\x1f') else {
            if line.contains(" changed")
                && let Some(commit) = commit_list.last_mut()
            {
                let (additions, deletions) = parse_shortstat(line);
                commit.additions = Some(additions);
                commit.deletions = Some(deletions);
            }
            continue;
        };
        let mut field_iter = fields.split('\x1f');
        let oid = field_iter.next().unwrap_or_default().trim().to_owned();
        if oid.is_empty() {
            continue;
        }
        commit_list.push(CommitSummary {
            oid,
            parent_list: field_iter.next().unwrap_or_default().split_whitespace().map(str::to_owned).collect(),
            author: field_iter.next().unwrap_or_default().to_owned(),
            date: field_iter.next().unwrap_or_default().to_owned(),
            subject: field_iter.next().unwrap_or_default().to_owned(),
            additions: None,
            deletions: None,
        });
    }
    Ok(commit_list)
}

type WorktreeCommitCache = BTreeMap<(PathBuf, String), Vec<CommitSummary>>;

/// Cached HEAD commit summaries for the Worktree view, keyed by canonical worktree path and full head oid.
fn worktree_commit_cache() -> &'static Mutex<WorktreeCommitCache> {
    static CACHE: OnceLock<Mutex<WorktreeCommitCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn cached_worktree_commits(path: &Path, head: &str) -> Result<Vec<CommitSummary>, String> {
    let key = (path.to_path_buf(), head.to_owned());
    if let Ok(cache) = worktree_commit_cache().lock()
        && let Some(commit_list) = cache.get(&key)
    {
        return Ok(commit_list.clone());
    }
    let commit_list = commits(path, head)?;
    if let Ok(mut cache) = worktree_commit_cache().lock() {
        if cache.len() >= WORKTREE_COMMIT_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, commit_list.clone());
    }
    Ok(commit_list)
}

/// The line counts of a `--shortstat` record such as " 2 files changed, 11 insertions(+), 1 deletion(-)".
fn parse_shortstat(line: &str) -> (usize, usize) {
    let mut additions = 0;
    let mut deletions = 0;
    for field in line.split(',') {
        let mut part_iter = field.split_whitespace();
        let Some(count) = part_iter.next().and_then(|value| value.parse::<usize>().ok()) else {
            continue;
        };
        match part_iter.next() {
            Some(noun) if noun.starts_with("insertion") => additions = count,
            Some(noun) if noun.starts_with("deletion") => deletions = count,
            _ => {}
        }
    }
    (additions, deletions)
}

fn diff_arguments(path: &Path, revision: &Revision) -> Result<Vec<String>, String> {
    let mut argument_list = vec![
        "diff".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
        "--no-color".into(),
        "--src-prefix=a/".into(),
        "--dst-prefix=b/".into(),
    ];
    match revision {
        Revision::Unstaged => {}
        Revision::Staged => argument_list.push("--cached".into()),
        Revision::Comparison(base) => {
            // From the merge base to the working tree, so a pull request rehearsal includes
            // staged and unstaged edits as well as commits. Untracked files are added by the
            // history read, because `git diff` never shows them.
            argument_list.push(comparison_merge(path, base)?);
        }
        Revision::Commit(oid) => {
            let oid = resolve(path, oid)?;
            let parent = line(path, &["rev-list", "--parents", "-1", &oid])?;
            let mut part_iter = parent.split_whitespace();
            part_iter.next();
            if let Some(parent) = part_iter.next() {
                argument_list.extend([parent.to_owned(), oid]);
            } else {
                argument_list = vec![
                    "diff-tree".into(),
                    "--root".into(),
                    "--no-commit-id".into(),
                    "-r".into(),
                    "--no-ext-diff".into(),
                    "--no-textconv".into(),
                    "--find-renames".into(),
                    "--src-prefix=a/".into(),
                    "--dst-prefix=b/".into(),
                    oid,
                ];
            }
        }
    }
    Ok(argument_list)
}
fn resolve(path: &Path, reference: &str) -> Result<String, String> {
    line(path, &["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")])
}

/// The branch point a comparison diffs away from, matching a pull request's merge base.
fn comparison_merge(path: &Path, base: &str) -> Result<String, String> {
    let base = resolve(path, base)?;
    line(path, &["merge-base", &base, "HEAD"])
}

/// What a pull request against `base` adds: its commits, its distance from both tips, and its
/// changed file count, all read from local objects only.
fn comparison_range(path: &Path, base: &str) -> Result<CompareRange, String> {
    let base_oid = resolve(path, base)?;
    let merge_base = line(path, &["merge-base", &base_oid, "HEAD"])?;
    let counts = line(path, &["rev-list", "--count", "--left-right", &format!("HEAD...{base_oid}")])?;
    let mut count_iter = counts.split_whitespace();
    let ahead = count_iter.next().and_then(|value| value.parse().ok()).unwrap_or_default();
    let behind = count_iter.next().and_then(|value| value.parse().ok()).unwrap_or_default();
    let commit_list = commits(path, &format!("{merge_base}..HEAD"))?;
    Ok(CompareRange {
        base: base.to_owned(),
        merge_base,
        commit_list,
        ahead,
        behind,
        file_count: 0,
        additions: None,
        deletions: None,
    })
}

/// Line counts for an untracked file, which `git diff --numstat` omits.
fn untracked_numstat(root: &Path, worktree: &Path, file: &Path) -> (Option<usize>, Option<usize>) {
    match fs::read_file(root, worktree, file) {
        FileContent::Text(source) => (Some(source.lines().count()), Some(0)),
        _ => (None, None),
    }
}

/// Adds up the changed-file statistics of one comparison, or `None` when a side is uncountable.
fn total_numstat(file_list: &[FileChange]) -> (Option<usize>, Option<usize>) {
    let mut additions = Some(0usize);
    let mut deletions = Some(0usize);
    for change in file_list {
        additions = additions.zip(change.additions).map(|(sum, count)| sum + count);
        deletions = deletions.zip(change.deletions).map(|(sum, count)| sum + count);
    }
    (additions, deletions)
}
fn dynamic(path: &Path, argument_list: &[String], tail_list: &[&OsStr]) -> Result<Vec<u8>, String> {
    let mut list: Vec<&OsStr> = argument_list.iter().map(OsStr::new).collect();
    list.extend_from_slice(tail_list);
    checked(output(path, &list)?)
}

pub fn history(root: &Path, path: &Path, revision: Revision) -> Result<HistoryData, String> {
    let path = fs::within(root, path)?;
    match &revision {
        Revision::Unstaged | Revision::Staged => {
            let raw = run(&path, &["status", "--porcelain=v2", "--branch", "--untracked-files=all", "-z"])?;
            let data = parse_status(&raw, path.clone())?;
            let nested_repository_list = nested_repository_paths(&path, &data.unstaged_list);
            let mut file_list = if revision == Revision::Staged { data.staged_list } else { data.unstaged_list };
            file_list.retain(|change| !nested_repository_list.contains(&change.path));
            let mut argument_list = diff_arguments(&path, &revision)?;
            argument_list.extend(["--numstat".into(), "-z".into(), "--".into()]);
            apply_numstat(&mut file_list, &dynamic(&path, &argument_list, &[])?);
            Ok(HistoryData { revision, message: String::new(), file_list, compare: None })
        }
        _ => {
            let base_arguments = diff_arguments(&path, &revision)?;
            let mut list_arguments = base_arguments.clone();
            list_arguments.extend(["--name-status".into(), "-z".into(), "--".into()]);
            let raw = dynamic(&path, &list_arguments, &[])?;
            let mut file_list = Vec::new();
            let mut field_iter = raw.split(|byte| *byte == 0).filter(|field| !field.is_empty());
            while let Some(status) = field_iter.next() {
                let file = field_iter.next().ok_or("Missing changed file path")?;
                let old_path = if matches!(status[0], b'R' | b'C') { Some(path_from_git_bytes(file)) } else { None };
                let file = if old_path.is_some() { field_iter.next().ok_or("Missing rename destination")? } else { file };
                file_list.push(FileChange {
                    path: path_from_git_bytes(file),
                    old_path,
                    status: status[0] as char,
                    additions: None,
                    deletions: None,
                });
            }
            let mut stat_arguments = base_arguments;
            stat_arguments.extend(["--numstat".into(), "-z".into(), "--".into()]);
            apply_numstat(&mut file_list, &dynamic(&path, &stat_arguments, &[])?);
            if matches!(revision, Revision::Comparison(_)) {
                // A rehearsal shows what the working tree would contribute; Git's diff omits
                // untracked files, so they are added as created files here.
                let raw = run(&path, &["status", "--porcelain=v2", "--untracked-files=all", "-z"])?;
                let status = parse_status(&raw, path.clone())?;
                for change in status.unstaged_list.iter().filter(|change| change.status == '?') {
                    if file_list.iter().any(|existing| existing.path == change.path) {
                        continue;
                    }
                    let (additions, deletions) = untracked_numstat(root, &path, &change.path);
                    file_list.push(FileChange { path: change.path.clone(), old_path: None, status: 'A', additions, deletions });
                }
                file_list.sort_by(|left, right| left.path.cmp(&right.path));
            }
            let message = match &revision {
                Revision::Commit(oid) => {
                    let oid = resolve(&path, oid)?;
                    line(&path, &["show", "-s", "--no-show-signature", "--format=%B", &oid, "--"])?
                }
                Revision::Comparison(base) => {
                    format!("Comparing HEAD and the working tree against {base} from their merge base. Only local objects are read; nothing is fetched, pushed, or requested from a remote.")
                }
                _ => String::new(),
            };
            let compare = match &revision {
                Revision::Comparison(base) => {
                    let (additions, deletions) = total_numstat(&file_list);
                    let mut range = comparison_range(&path, base)?;
                    range.file_count = file_list.len();
                    range.additions = additions;
                    range.deletions = deletions;
                    Some(range)
                }
                _ => None,
            };
            Ok(HistoryData { revision, message, file_list, compare })
        }
    }
}

/// The recent rename-following commits that touched one worktree-relative file, newest first.
pub fn file_history(root: &Path, path: &Path, file: &Path) -> Result<FileHistoryData, String> {
    let path = fs::within(root, path)?;
    fs::relative(file)?;
    let argument_list = vec![
        "log".into(),
        "-150".into(),
        "--follow".into(),
        "--no-merges".into(),
        "--topo-order".into(),
        "--no-show-signature".into(),
        "--no-color".into(),
        "--date=format-local:%Y-%m-%d %H:%M:%S".into(),
        "--format=%x1f%H%x1f%an%x1f%ad%x1f%s%x1f".into(),
        "--name-status".into(),
        "-z".into(),
        "--".into(),
    ];
    let raw = match dynamic(&path, &argument_list, &[file.as_os_str()]) {
        Ok(raw) => raw,
        Err(error) if error.contains("does not have any commits yet") || error.contains("bad default revision 'HEAD'") => Vec::new(),
        Err(error) => return Err(error),
    };
    let chunk_list: Vec<&[u8]> = raw.split(|byte| *byte == 0).collect();
    let mut entry_list = Vec::new();
    let mut current_path = file.to_path_buf();
    let mut chunk_index = 0;
    while chunk_index < chunk_list.len() {
        let header = chunk_list[chunk_index];
        chunk_index += 1;
        if header.is_empty() {
            continue;
        }
        let field_list: Vec<&[u8]> = header.strip_prefix(b"\x1f").ok_or("Unexpected Git file history record")?.split(|byte| *byte == b'\x1f').collect();
        if field_list.len() < 4 {
            return Err("Incomplete Git file history header".into());
        }
        let oid = String::from_utf8_lossy(field_list[0]).into_owned();
        let author = String::from_utf8_lossy(field_list[1]).into_owned();
        let date = String::from_utf8_lossy(field_list[2]).into_owned();
        let subject = String::from_utf8_lossy(field_list[3]).into_owned();
        let mut selected = None;
        let mut fallback = None;
        while chunk_index < chunk_list.len() && !chunk_list[chunk_index].starts_with(b"\x1f") {
            let mut status_field = chunk_list[chunk_index];
            chunk_index += 1;
            while let Some(stripped) = status_field.strip_prefix(b"\n") {
                status_field = stripped;
            }
            if status_field.is_empty() {
                continue;
            }
            let status = status_field[0] as char;
            let raw_old_path = if matches!(status, 'R' | 'C') {
                let source = chunk_list.get(chunk_index).ok_or("Missing rename source")?;
                chunk_index += 1;
                Some(path_from_git_bytes(source))
            } else {
                None
            };
            let target = chunk_list.get(chunk_index).ok_or("Missing changed file path")?;
            chunk_index += 1;
            let changed_path = path_from_git_bytes(target);
            let old_path = if status == 'R' { raw_old_path } else { None };
            let record = (status, changed_path, old_path);
            if record.1 == current_path || record.2.as_deref() == Some(current_path.as_path()) {
                selected = Some(record);
            } else if fallback.is_none() {
                fallback = Some(record);
            }
        }
        let Some((status, changed_path, old_path)) = selected.or(fallback) else {
            continue;
        };
        if status == 'R' {
            let old_path = old_path.ok_or("Missing rename source")?;
            current_path = old_path.clone();
            entry_list.push(FileHistoryEntry { oid, author, date, subject, path: changed_path, old_path: Some(old_path), status });
        } else {
            entry_list.push(FileHistoryEntry { oid, author, date, subject, path: current_path.clone(), old_path: None, status });
        }
    }
    Ok(FileHistoryData { path: file.to_path_buf(), entry_list })
}
fn apply_numstat(file_list: &mut [FileChange], raw: &[u8]) {
    let mut field_iter = raw.split(|byte| *byte == 0);
    while let Some(field) = field_iter.next() {
        let part_list: Vec<_> = field.splitn(3, |byte| *byte == b'\t').collect();
        if part_list.len() != 3 {
            continue;
        }
        let file = if part_list[2].is_empty() {
            field_iter.next();
            field_iter.next().unwrap_or_default()
        } else {
            part_list[2]
        };
        let path = path_from_git_bytes(file);
        if let Some(file) = file_list.iter_mut().find(|file| file.path == path) {
            file.additions = std::str::from_utf8(part_list[0]).ok().and_then(|value| value.parse().ok());
            file.deletions = std::str::from_utf8(part_list[1]).ok().and_then(|value| value.parse().ok());
        }
    }
}

pub fn file(root: &Path, path: &Path, revision: Option<Revision>, file: &Path) -> Result<FileData, String> {
    let path = fs::within(root, path)?;
    fs::relative(file)?;
    let mut content = match &revision {
        Some(Revision::Commit(oid)) => {
            let oid = resolve(&path, oid)?;
            blob(&path, OsString::from(format!("{oid}:")), file)
        }
        Some(Revision::Staged) => blob(&path, OsString::from(":"), file),
        // The rehearsal's readable side is the working tree it would commit.
        Some(Revision::Comparison(_)) => fs::read_file(root, &path, file),
        _ => fs::read_file(root, &path, file),
    };
    let mut patch = None;
    let mut notice = None;
    let mut old_path = None;
    if let Some(revision) = &revision {
        if matches!(content, FileContent::Binary | FileContent::Image(_)) {
            notice = Some("Binary or non-UTF-8 content cannot be displayed as a text diff.".into());
        } else if matches!(&content, FileContent::Unavailable(message) if message.contains("text preview limit")) {
            notice = Some("Full diff is not loaded for a file above the 2 MiB text preview limit.".into());
        } else {
            let history = history(root, &path, revision.clone())?;
            let change = history.file_list.iter().find(|change| change.path == file);
            old_path = change.and_then(|change| change.old_path.clone());
            let unmerged = change.is_some_and(|change| change.status == 'U');
            if unmerged && *revision == Revision::Staged {
                notice = Some("The index is unmerged and has no staged text side. View Unstaged to compare our branch with the working file, or resolve and stage the conflict.".into());
            } else {
                let mut argument_list = diff_arguments(&path, revision)?;
                argument_list.extend(["--patch".into(), "--unified=2147483647".into(), "--diff-merges=off".into()]);
                if unmerged && *revision == Revision::Unstaged {
                    argument_list.push("--ours".into());
                }
                argument_list.push("--".into());
                let mut tail_list = vec![file.as_os_str()];
                if let Some(old_path) = change.and_then(|change| change.old_path.as_ref()) {
                    tail_list.push(old_path.as_os_str());
                }
                let raw = dynamic(&path, &argument_list, &tail_list)?;
                if raw.len() as u64 > MAX_DIFF_BYTES {
                    notice = Some("Full diff exceeds the 12 MiB display limit. Inspect this revision with a local Git diff tool.".into());
                } else if raw.contains(&0)
                    || raw
                        .split(|byte| *byte == b'\n')
                        .any(|line| (line.starts_with(b"Binary files ") && line.ends_with(b" differ")) || line == b"GIT binary patch")
                {
                    notice = Some("Binary content cannot be displayed as a text diff.".into());
                } else if raw.split(|byte| *byte == b'\n').any(|line| line.starts_with(b"@@@")) {
                    notice = Some("Combined conflict diffs are unsupported. Inspect the merge stages with a local Git tool, or resolve and stage the conflict.".into());
                } else if unmerged && !raw.split(|byte| *byte == b'\n').any(|line| line.starts_with(b"@@ ")) {
                    notice = Some("No text diff is available against our branch (index stage 2). Inspect the merge stages with a local Git tool, or resolve and stage the conflict.".into());
                } else if !raw.is_empty() {
                    match String::from_utf8(raw) {
                        Ok(text) => {
                            patch = Some(Arc::from(text));
                            if unmerged {
                                notice = Some("Conflict diff compares our branch (index stage 2) with the working file. Resolve and stage the conflict when ready.".into());
                            }
                        }
                        Err(_) => notice = Some("Patch contains non-UTF-8 text and cannot be displayed".into()),
                    }
                } else if matches!(revision, Revision::Unstaged | Revision::Comparison(_)) {
                    // Git's diff never shows an untracked file, so it becomes an added patch.
                    let tracked = output(&path, &[OsStr::new("ls-files"), OsStr::new("--error-unmatch"), OsStr::new("--"), file.as_os_str()])?
                        .status
                        .success();
                    if !tracked && let FileContent::Text(source) = &content {
                        patch = Some(Arc::from(added_patch(file, source)));
                    }
                }
            }
        }
        if patch.is_some() && matches!(content, FileContent::Unavailable(_)) {
            content = FileContent::Unavailable("This revision has no readable text on the selected side; inspect the diff.".into());
        }
    }
    let (blame, blame_notice) = if revision.is_none() { working_blame(&path, file, &content) } else { (Vec::new(), None) };
    let diff_blame = revision.as_ref().map(|revision| diff_blame(&path, file, revision, old_path.as_deref().unwrap_or(file), &content));
    Ok(FileData { path: file.to_path_buf(), content, patch, notice, blame, blame_notice, diff_blame })
}

fn side_text(content: &FileContent) -> Option<&str> {
    match content {
        FileContent::Text(source) => Some(source),
        FileContent::Binary | FileContent::Image(_) | FileContent::Unavailable(_) => None,
    }
}

fn diff_blame(path: &Path, file: &Path, revision: &Revision, old_path: &Path, content: &FileContent) -> DiffBlame {
    let mut result = DiffBlame::default();
    match revision {
        Revision::Unstaged => {
            let old_content = blob(path, OsString::from(":"), old_path);
            if let Some(source) = side_text(&old_content) {
                result.old = blame(path, old_path, source).unwrap_or_default();
            }
            if let Some(source) = side_text(content) {
                result.new = blame(path, file, source).unwrap_or_default();
            }
        }
        Revision::Staged => {
            let old_content = blob(path, OsString::from("HEAD:"), old_path);
            if let Some(source) = side_text(&old_content) {
                result.old = blame_revision(path, old_path, "HEAD", source).unwrap_or_default();
            }
            if let Some(source) = side_text(content) {
                result.new = blame(path, file, source).unwrap_or_default();
            }
        }
        Revision::Comparison(base) => {
            if let Ok(merge) = comparison_merge(path, base) {
                let old_content = blob(path, OsString::from(format!("{merge}:")), old_path);
                if let Some(source) = side_text(&old_content) {
                    result.old = blame_revision(path, old_path, &merge, source).unwrap_or_default();
                }
            }
            if let Some(source) = side_text(content) {
                result.new = blame(path, file, source).unwrap_or_default();
            }
        }
        Revision::Commit(oid) => {
            if let Ok(oid) = resolve(path, oid) {
                let parent = line(path, &["rev-list", "--parents", "-1", &oid])
                    .ok()
                    .and_then(|value| value.split_whitespace().nth(1).map(str::to_owned));
                if let Some(parent) = parent {
                    let old_content = blob(path, OsString::from(format!("{parent}:")), old_path);
                    if let Some(source) = side_text(&old_content) {
                        result.old = blame_revision(path, old_path, &parent, source).unwrap_or_default();
                    }
                }
                if let Some(source) = side_text(content) {
                    result.new = blame_revision(path, file, &oid, source).unwrap_or_default();
                }
            }
        }
    }
    result
}

fn working_blame(path: &Path, file: &Path, content: &FileContent) -> (Vec<BlameLine>, Option<String>) {
    let source = match content {
        FileContent::Text(source) => source,
        FileContent::Binary => return (Vec::new(), Some("Blame is unavailable for binary or non-UTF-8 content.".into())),
        FileContent::Image(_) => return (Vec::new(), Some("Blame is unavailable for image content.".into())),
        FileContent::Unavailable(message) => {
            return (
                Vec::new(),
                Some(format!("No readable working text for blame (deleted, unreadable, or over the 2 MiB preview limit): {message}")),
            );
        }
    };
    match blame(path, file, source) {
        Ok(blame) => (blame, None),
        Err(error) => {
            let notice = if error.contains("no such ref: HEAD") {
                "Blame is unavailable until this repository has a HEAD commit.".into()
            } else if error.contains("no such path ") && error.contains(" in HEAD") {
                format!("Blame is unavailable for this path at HEAD; Git cannot attribute untracked files or renames not recorded in the index. {error}")
            } else {
                format!("Blame is unavailable: {error}")
            };
            (Vec::new(), Some(notice))
        }
    }
}

fn blame(path: &Path, file: &Path, source: &str) -> Result<Vec<BlameLine>, String> {
    blame_with_contents(path, file, source)
}

fn blame_revision(path: &Path, file: &Path, revision: &str, source: &str) -> Result<Vec<BlameLine>, String> {
    let mut child = read_only_git_command(path)
        .args(["blame", "--line-porcelain", "--root", "--encoding=UTF-8", "--no-ext-diff", "--no-textconv", "--ignore-revs-file="])
        .arg(revision)
        .arg("--")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git blame: {error}"))?;
    let mut stdout = BufReader::new(child.stdout.take().expect("piped Git blame stdout"));
    std::thread::scope(|scope| {
        let output_task = scope.spawn(move || child.wait_with_output());
        let blame_result = parse_blame(&mut stdout, source);
        let drain_result = std::io::copy(&mut stdout, &mut std::io::sink()).map_err(|error| format!("git blame stdout: {error}"));
        let output = output_task
            .join()
            .map_err(|_| "Git blame process reader panicked".to_owned())?
            .map_err(|error| format!("git blame: {error}"))?;
        checked(output)?;
        drain_result?;
        blame_result
    })
}

fn blame_with_contents(path: &Path, file: &Path, source: &str) -> Result<Vec<BlameLine>, String> {
    // --contents defaults to HEAD. An explicit HEAD is rejected by older Git versions.
    let mut child = read_only_git_command(path)
        .args([
            "blame",
            "--line-porcelain",
            "--root",
            "--encoding=UTF-8",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-revs-file=",
            "--contents",
            "-",
            "--",
        ])
        .arg(file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git blame: {error}"))?;
    let mut stdin = child.stdin.take().expect("piped Git blame stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("piped Git blame stdout"));
    std::thread::scope(|scope| {
        // Drain stderr while parsing stdout, without buffering porcelain metadata for the whole file.
        let output_task = scope.spawn(move || child.wait_with_output());
        let input_task = scope.spawn(move || stdin.write_all(source.as_bytes()).map_err(|error| format!("git blame stdin: {error}")));
        let blame_result = parse_blame(&mut stdout, source);
        let drain_result = std::io::copy(&mut stdout, &mut std::io::sink()).map_err(|error| format!("git blame stdout: {error}"));
        let output = output_task
            .join()
            .map_err(|_| "Git blame process reader panicked".to_owned())?
            .map_err(|error| format!("git blame: {error}"))?;
        checked(output)?;
        input_task.join().map_err(|_| "Git blame stdin writer panicked".to_owned())??;
        drain_result?;
        blame_result
    })
}

fn read_blame_line(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> Result<bool, String> {
    buffer.clear();
    let count = input.read_until(b'\n', buffer).map_err(|error| format!("git blame stdout: {error}"))?;
    if buffer.last() == Some(&b'\n') {
        buffer.pop();
        if buffer.last() == Some(&b'\r') {
            buffer.pop();
        }
    }
    Ok(count > 0)
}

fn parse_blame(input: &mut impl BufRead, source: &str) -> Result<Vec<BlameLine>, String> {
    let source_line_iter = source.split_terminator('\n');
    let mut blame_list = Vec::with_capacity(source_line_iter.clone().count());
    let mut buffer = Vec::new();
    for (index, source_line) in source_line_iter.enumerate() {
        if !read_blame_line(input, &mut buffer)? {
            return Err("Git blame returned fewer lines than the loaded working text".into());
        }
        let header = std::str::from_utf8(&buffer).map_err(|_| "Invalid Git blame header")?;
        let mut part_iter = header.split_whitespace();
        let oid = part_iter.next().ok_or("Missing Git blame object ID")?;
        if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Invalid Git blame object ID".into());
        }
        part_iter.next().ok_or("Missing Git blame original line")?;
        let line = part_iter.next().and_then(|value| value.parse::<usize>().ok()).ok_or("Invalid Git blame final line")?;
        if line != index + 1 {
            return Err("Git blame line numbers do not match the loaded working text".into());
        }
        let uncommitted = oid.bytes().all(|byte| byte == b'0');
        let oid = oid.to_owned();
        let mut author = None;
        let mut summary = None;
        let mut time = None;
        let mut timezone = 0i32;
        loop {
            if !read_blame_line(input, &mut buffer)? {
                return Err("Incomplete Git blame line record".into());
            }
            if let Some(value) = buffer.strip_prefix(b"\t") {
                let expected = source_line.strip_suffix('\r').unwrap_or(source_line);
                if value != expected.as_bytes() {
                    return Err("Git transformed the loaded working text; its blame cannot be mapped to the displayed lines".into());
                }
                break;
            }
            if let Some(value) = buffer.strip_prefix(b"author ") {
                author = Some(if uncommitted {
                    "Not Committed Yet".to_owned()
                } else {
                    std::str::from_utf8(value).map_err(|_| "Git blame author is not UTF-8")?.to_owned()
                });
            } else if let Some(value) = buffer.strip_prefix(b"summary ") {
                summary = Some(std::str::from_utf8(value).map_err(|_| "Git blame summary is not UTF-8")?.to_owned());
            } else if let Some(value) = buffer.strip_prefix(b"author-time ") {
                time = Some(std::str::from_utf8(value).ok().and_then(|value| value.parse::<i64>().ok()).ok_or("Invalid Git blame author time")?);
            } else if let Some(value) = buffer.strip_prefix(b"author-tz ") {
                timezone = parse_commit_timezone(value)?;
            }
        }
        blame_list.push(BlameLine {
            line,
            oid,
            author: author.ok_or("Missing Git blame author")?,
            summary: summary.ok_or("Missing Git blame summary")?,
            time: time.ok_or("Missing Git blame author time")?,
            timezone,
            uncommitted,
        });
    }
    if read_blame_line(input, &mut buffer)? {
        return Err("Git blame returned more lines than the loaded working text".into());
    }
    Ok(blame_list)
}
/// A Git timezone field such as `+0800` as minutes east of UTC.
fn parse_commit_timezone(value: &[u8]) -> Result<i32, String> {
    let value = std::str::from_utf8(value).map_err(|_| "Git blame timezone is not UTF-8")?;
    let (sign, digits) = match value.as_bytes().first() {
        Some(b'+') => (1, &value[1..]),
        Some(b'-') => (-1, &value[1..]),
        _ => return Err("Invalid Git blame timezone".into()),
    };
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Invalid Git blame timezone".into());
    }
    let hour = digits[..2].parse::<i32>().map_err(|_| "Invalid Git blame timezone")?;
    let minute = digits[2..].parse::<i32>().map_err(|_| "Invalid Git blame timezone")?;
    Ok(sign * (hour * 60 + minute))
}

fn blob(path: &Path, mut prefix: OsString, file: &Path) -> FileContent {
    prefix.push(file);
    let size = match output(path, &[OsStr::new("cat-file"), OsStr::new("-s"), &prefix]).and_then(checked).and_then(text) {
        Ok(size) => size.trim().parse::<u64>().unwrap_or(u64::MAX),
        Err(error) => return FileContent::Unavailable(error),
    };
    if size > fs::MAX_TEXT_BYTES {
        return FileContent::Unavailable("Content exceeds the 2 MiB text preview limit".into());
    }
    match output(path, &[OsStr::new("cat-file"), OsStr::new("blob"), &prefix]).and_then(checked) {
        Ok(byte_list) => fs::content(byte_list),
        Err(error) => FileContent::Unavailable(error),
    }
}
fn added_patch(file: &Path, source: &str) -> String {
    fn quote(prefix: &str, path: &Path) -> String {
        let mut result = String::from("\"");
        result.push_str(prefix);
        for byte in git_path_bytes(path) {
            match byte {
                b'"' => result.push_str("\\\""),
                b'\\' => result.push_str("\\\\"),
                32..=126 => result.push(*byte as char),
                _ => result.push_str(&format!("\\{byte:03o}")),
            }
        }
        result.push('"');
        result
    }
    let old_name = quote("a/", file);
    let new_name = quote("b/", file);
    let mut patch = format!("diff --git {old_name} {new_name}\nnew file mode 100644\n--- /dev/null\n+++ {new_name}\n");
    let count = source.split_terminator('\n').count();
    if count > 0 {
        patch.push_str(&format!("@@ -0,0 +1,{count} @@\n"));
        for line in source.split_terminator('\n') {
            patch.push('+');
            patch.push_str(line);
            patch.push('\n');
        }
        if !source.ends_with('\n') {
            patch.push_str("\\ No newline at end of file\n");
        }
    }
    patch
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
