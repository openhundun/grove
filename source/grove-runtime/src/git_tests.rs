use super::*;

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5, 0x1c, 0x0c,
    0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0xf8, 0x0f, 0x00, 0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xe3, 0x66, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

#[test]
fn status_keeps_index_worktree_rename_and_unusual_paths_distinct() {
    let data = parse_status(b"# branch.oid abcdef\0# branch.head feature\0# branch.ab +3 -2\x001 MM N... 100644 100644 100644 a b space\tname.rs\x002 R. N... 100644 100644 100644 a b R100 renamed.rs\0old name.rs\0? new\nfile.rs\0u UU N... 100644 100644 100644 100644 a b c conflict.rs\0", PathBuf::from("/workspace")).unwrap();
    assert_eq!(data.branch.as_deref(), Some("feature"));
    assert_eq!((data.ahead, data.behind), (Some(3), Some(2)));
    assert_eq!(
        data.staged_list.iter().map(|file| (file.path.clone(), file.status)).collect::<Vec<_>>(),
        vec![(PathBuf::from("space\tname.rs"), 'M'), (PathBuf::from("renamed.rs"), 'R'), (PathBuf::from("conflict.rs"), 'U')]
    );
    assert_eq!(data.staged_list[1].old_path, Some(PathBuf::from("old name.rs")));
    assert_eq!(data.unstaged_list[1].path, PathBuf::from("new\nfile.rs"));
    assert_eq!(data.unstaged_list[1].status, '?');
    assert_eq!(data.unstaged_list[2].status, 'U');
}

#[test]
fn worktree_registry_preserves_detached_and_locked_identity() {
    let tree_list = parse_worktrees(b"worktree /workspace/main\0HEAD abcdef\0branch refs/heads/main\0\0worktree /workspace/detached\0HEAD 123456\0detached\0locked review\0\0");
    assert_eq!(tree_list[0].branch.as_deref(), Some("main"));
    assert!(tree_list[0].primary);
    assert_eq!(tree_list[1].branch, None);
    assert!(!tree_list[1].primary);
    assert_eq!(tree_list[1].head.as_deref(), Some("123456"));
    assert!(tree_list[1].locked);
    assert_eq!(tree_list[1].path, PathBuf::from("/workspace/detached"));
}

#[test]
fn added_patch_preserves_carriage_returns_and_missing_final_newline() {
    let patch = added_patch(Path::new("new.rs"), "a\r\nb");
    assert!(patch.contains("@@ -0,0 +1,2 @@\n+a\r\n+b\n\\ No newline at end of file\n"));
    assert_eq!(added_patch(Path::new("empty"), "").lines().filter(|line| line.starts_with("@@")).count(), 0);
}

#[test]
fn relative_file_paths_cannot_escape_worktree() {
    assert!(fs::relative(Path::new("../outside")).is_err());
    assert!(fs::relative(Path::new("/absolute")).is_err());
    assert!(fs::relative(Path::new("src/file.rs")).is_ok());
}

#[test]
fn rename_numstat_consumes_both_paths_without_corrupting_next_record() {
    let mut file_list = vec![
        FileChange {
            path: "new name".into(),
            old_path: Some("old name".into()),
            status: 'R',
            additions: None,
            deletions: None,
        },
        FileChange { path: "next".into(), old_path: None, status: 'M', additions: None, deletions: None },
    ];
    apply_numstat(&mut file_list, b"2\t1\t\0old name\0new name\x003\t4\tnext\0");
    assert_eq!((file_list[0].additions, file_list[0].deletions), (Some(2), Some(1)));
    assert_eq!((file_list[1].additions, file_list[1].deletions), (Some(3), Some(4)));
}

struct GitFixture {
    path: PathBuf,
}

impl GitFixture {
    fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("grove-git-test-{}-{timestamp}-{sequence}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let fixture = Self { path };
        fixture.git(&["init", "--quiet", "--initial-branch=main", "--template="]);
        fixture.git(&["config", "core.autocrlf", "false"]);
        fixture.git(&["config", "core.attributesFile", "/dev/null"]);
        fixture
    }
    fn command(&self, argument_list: &[&str]) -> Output {
        let mut command = std::process::Command::new("git");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
        ] {
            command.env_remove(key);
        }
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Grove Fixture")
            .env("GIT_AUTHOR_EMAIL", "grove-fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Grove Fixture")
            .env("GIT_COMMITTER_EMAIL", "grove-fixture@example.invalid")
            .env("GIT_AUTHOR_DATE", "@0 +0000")
            .env("GIT_COMMITTER_DATE", "@0 +0000")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(&self.path)
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "-c", "merge.conflictStyle=merge"])
            .args(argument_list)
            .output()
            .unwrap()
    }
    fn git(&self, argument_list: &[&str]) -> String {
        let output = self.command(argument_list);
        assert!(output.status.success(), "git {argument_list:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim_end_matches('\n').to_owned()
    }
    fn write(&self, name: &str, source: impl AsRef<[u8]>) {
        std::fs::write(self.path.join(name), source).unwrap();
    }
    fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", message]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn file(&self, revision: Revision, name: &str) -> FileData {
        file(&self.path, &self.path, Some(revision), Path::new(name)).unwrap()
    }
}

impl Drop for GitFixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.path).unwrap();
    }
}

fn numbered_source() -> String {
    (1..=96).map(|index| format!("line {index:03}\n")).collect()
}

fn assert_full_patch(data: &FileData, before: &str, after: &str) {
    let patch = data.patch.as_deref().expect("readable full-context patch");
    let mut before_source = String::new();
    let mut after_source = String::new();
    let mut hunk_count = 0;
    let mut previous_side = (false, false);
    for line in patch.split_terminator('\n') {
        if line.starts_with("@@ ") {
            hunk_count += 1;
        } else if hunk_count > 0 {
            match line.as_bytes().first() {
                Some(b' ' | b'-' | b'+') => {
                    previous_side = (!line.starts_with('+'), !line.starts_with('-'));
                    if previous_side.0 {
                        before_source.push_str(&line[1..]);
                        before_source.push('\n');
                    }
                    if previous_side.1 {
                        after_source.push_str(&line[1..]);
                        after_source.push('\n');
                    }
                }
                Some(b'\\') => {
                    assert_eq!(line, "\\ No newline at end of file");
                    if previous_side.0 {
                        assert_eq!(before_source.pop(), Some('\n'));
                    }
                    if previous_side.1 {
                        assert_eq!(after_source.pop(), Some('\n'));
                    }
                }
                _ => panic!("unexpected patch line: {line:?}"),
            }
        }
    }
    assert_eq!(hunk_count, 1);
    assert_eq!(before_source, before);
    assert_eq!(after_source, after);
}

#[test]
fn full_context_keeps_staged_and_unstaged_sides_isolated() {
    let fixture = GitFixture::new();
    let head_source = format!("{}last line", numbered_source().replace('\n', "\r\n"));
    let index_source = head_source.replace("line 025\r\n", "staged first\r\n").replace("line 065\r\n", "staged second\r\n");
    let worktree_source = index_source.replace("line 035\r\n", "unstaged first\r\n").replace("line 075\r\n", "unstaged second\r\n");
    fixture.write("file.txt", &head_source);
    fixture.commit("root");
    fixture.write("file.txt", &index_source);
    fixture.git(&["add", "--", "file.txt"]);
    fixture.write("file.txt", &worktree_source);
    for (revision, before, after) in [
        (Revision::Staged, head_source.as_str(), index_source.as_str()),
        (Revision::Unstaged, index_source.as_str(), worktree_source.as_str()),
    ] {
        let data = fixture.file(revision, "file.txt");
        assert_full_patch(&data, before, after);
        assert!(matches!(&data.content, FileContent::Text(source) if source.as_ref() == after));
        assert!(data.notice.is_none(), "{:?}", data.notice);
    }
}

#[test]
fn full_context_uses_root_commit_first_parent_and_comparison_merge_base() {
    let fixture = GitFixture::new();
    let root_source = numbered_source();
    let selected_source = root_source.replace("line 025\n", "selected first\n").replace("line 065\n", "selected second\n");
    let base_source = root_source.replace("line 045\n", "comparison branch\n");
    fixture.write("file.txt", &root_source);
    let root_oid = fixture.commit("root");
    fixture.git(&["branch", "comparison-base"]);
    fixture.write("file.txt", &selected_source);
    let selected_oid = fixture.commit("selected");
    fixture.git(&["checkout", "--quiet", "comparison-base"]);
    fixture.write("file.txt", &base_source);
    fixture.commit("diverged base");
    fixture.git(&["checkout", "--quiet", "main"]);
    fixture.write("file.txt", selected_source.replace("line 035\n", "dirty index\n"));
    fixture.git(&["add", "--", "file.txt"]);
    fixture.write("file.txt", selected_source.replace("line 075\n", "dirty worktree\n"));
    // A comparison rehearses the working tree: the staged edit is reverted there, so only the
    // unstaged edit shows up net.
    let working_source = selected_source.replace("line 075\n", "dirty worktree\n");
    for (revision, before, after) in [
        (Revision::Commit(root_oid), "", root_source.as_str()),
        (Revision::Commit(selected_oid), root_source.as_str(), selected_source.as_str()),
        (Revision::Comparison("comparison-base".into()), root_source.as_str(), working_source.as_str()),
    ] {
        let data = fixture.file(revision, "file.txt");
        assert_full_patch(&data, before, after);
        assert!(matches!(&data.content, FileContent::Text(source) if source.as_ref() == after));
        assert!(data.notice.is_none(), "{:?}", data.notice);
    }
    fixture.write("file.txt", &selected_source);
    fixture.git(&["add", "--", "file.txt"]);
    fixture.git(&["merge", "--quiet", "--no-ff", "comparison-base", "--message", "merge"]);
    let merge_oid = fixture.git(&["rev-parse", "HEAD"]);
    let merged_source = selected_source.replace("line 045\n", "comparison branch\n");
    fixture.write("file.txt", "working file is not the selected commit\n");
    let data = fixture.file(Revision::Commit(merge_oid), "file.txt");
    assert_full_patch(&data, &selected_source, &merged_source);
    assert!(matches!(&data.content, FileContent::Text(source) if source.as_ref() == merged_source));
}

#[test]
fn full_context_preserves_renamed_deleted_and_untracked_content_and_metadata() {
    let fixture = GitFixture::new();
    let source = numbered_source();
    let renamed_source = source.replace("line 025\n", "renamed first\n").replace("line 065\n", "renamed second\n");
    let deleted_source = source.replace("line", "deleted line");
    let pure_source = source.replace("line", "pure line");
    fixture.write("old name.txt", &source);
    fixture.write("deleted.txt", &deleted_source);
    fixture.write("old pure.txt", &pure_source);
    fixture.write("mode.txt", "unchanged mode text\n");
    fixture.commit("root");
    std::fs::rename(fixture.path.join("old name.txt"), fixture.path.join("new name.txt")).unwrap();
    std::fs::rename(fixture.path.join("old pure.txt"), fixture.path.join("new pure.txt")).unwrap();
    std::fs::remove_file(fixture.path.join("deleted.txt")).unwrap();
    fixture.write("new name.txt", &renamed_source);
    fixture.git(&["add", "--all"]);
    fixture.git(&["update-index", "--chmod=+x", "--", "mode.txt"]);
    for revision in [Revision::Staged, Revision::Commit("HEAD".into())] {
        if matches!(&revision, Revision::Commit(_)) {
            fixture.git(&["commit", "--quiet", "--message", "rename delete and mode"]);
        }
        let data = fixture.file(revision.clone(), "new name.txt");
        assert_full_patch(&data, &source, &renamed_source);
        let patch = data.patch.as_deref().unwrap();
        assert!(patch.contains("rename from old name.txt\n"));
        assert!(patch.contains("rename to new name.txt\n"));
        let deleted = fixture.file(revision.clone(), "deleted.txt");
        assert_full_patch(&deleted, &deleted_source, "");
        assert!(matches!(deleted.content, FileContent::Unavailable(_)));
        let pure = fixture.file(revision.clone(), "new pure.txt");
        assert!(pure.patch.as_deref().unwrap().contains("similarity index 100%\n"));
        assert!(!pure.patch.as_deref().unwrap().contains("@@"));
        assert!(matches!(&pure.content, FileContent::Text(source) if source.as_ref() == pure_source));
        let mode = fixture.file(revision, "mode.txt");
        assert!(mode.patch.as_deref().unwrap().contains("old mode 100644\nnew mode 100755\n"));
        assert!(!mode.patch.as_deref().unwrap().contains("@@"));
        assert!(matches!(&mode.content, FileContent::Text(source) if source.as_ref() == "unchanged mode text\n"));
    }
    let untracked_source = format!("{}last untracked line", source.replace('\n', "\r\n"));
    let untracked_name = if cfg!(windows) { "new file.txt" } else { "new\tfile.txt" };
    fixture.write(untracked_name, &untracked_source);
    let data = fixture.file(Revision::Unstaged, untracked_name);
    assert_full_patch(&data, "", &untracked_source);
    assert!(data.notice.is_none());
}

#[test]
fn full_context_accepts_patch_above_the_text_side_limit() {
    let fixture = GitFixture::new();
    let side_bytes = fs::MAX_TEXT_BYTES as usize / 2 + 16;
    let before = format!("{}\n", "a".repeat(side_bytes));
    let after = format!("{}\n", "b".repeat(side_bytes));
    fixture.write("long.txt", &before);
    fixture.commit("root");
    fixture.write("long.txt", &after);
    let data = fixture.file(Revision::Unstaged, "long.txt");
    assert!(data.patch.as_deref().unwrap().len() as u64 > fs::MAX_TEXT_BYTES);
    assert!(data.notice.is_none(), "{:?}", data.notice);
    assert_full_patch(&data, &before, &after);
}

#[test]
fn unmerged_diff_compares_ours_and_explains_missing_staged_or_ours_sides() {
    let fixture = GitFixture::new();
    let source = numbered_source();
    let ours_source = source.replace("line 045\n", "our branch\n");
    let theirs_source = source.replace("line 045\n", "their branch\n");
    fixture.write("conflict.txt", &source);
    fixture.write("deleted-by-ours.txt", "base of deleted file\n");
    fixture.commit("root");
    fixture.git(&["branch", "theirs"]);
    fixture.write("conflict.txt", &ours_source);
    std::fs::remove_file(fixture.path.join("deleted-by-ours.txt")).unwrap();
    fixture.commit("ours");
    fixture.git(&["checkout", "--quiet", "theirs"]);
    fixture.write("conflict.txt", &theirs_source);
    fixture.write("deleted-by-ours.txt", "their modified deleted file\n");
    fixture.commit("theirs");
    fixture.git(&["checkout", "--quiet", "main"]);
    let merge = fixture.command(&["merge", "--quiet", "theirs"]);
    assert!(!merge.status.success());
    let working_source = std::fs::read_to_string(fixture.path.join("conflict.txt")).unwrap();
    assert!(working_source.contains("<<<<<<< HEAD\n"));
    let data = fixture.file(Revision::Unstaged, "conflict.txt");
    assert_full_patch(&data, &ours_source, &working_source);
    assert!(!data.patch.as_deref().unwrap().contains("@@@"));
    assert!(data.notice.as_deref().unwrap().contains("index stage 2"));
    let staged = fixture.file(Revision::Staged, "conflict.txt");
    assert!(staged.patch.is_none());
    assert!(staged.notice.as_deref().unwrap().contains("resolve and stage"));
    let missing_ours = fixture.file(Revision::Unstaged, "deleted-by-ours.txt");
    assert!(missing_ours.patch.is_none());
    assert!(missing_ours.notice.as_deref().unwrap().contains("index stage 2"));
    fixture.write("conflict.txt", &ours_source);
    let unchanged_ours = fixture.file(Revision::Unstaged, "conflict.txt");
    assert!(unchanged_ours.patch.is_none());
    assert!(unchanged_ours.notice.as_deref().unwrap().contains("resolve and stage"));
}

#[test]
fn binary_sides_and_forced_binary_patches_are_not_displayed_as_text() {
    let fixture = GitFixture::new();
    fixture.write(".gitattributes", "forced.bin diff\n");
    fixture.write("current.bin", "old text\n");
    fixture.write("previous.bin", b"old\0binary\n");
    fixture.write("forced.bin", b"forced\0binary\n");
    fixture.commit("root");
    fixture.write("current.bin", b"new\0binary\n");
    fixture.write("previous.bin", "new text\n");
    fixture.write("forced.bin", "new forced text\n");
    fixture.write("untracked.bin", b"untracked\0binary\n");
    for name in ["current.bin", "previous.bin", "forced.bin", "untracked.bin"] {
        let data = fixture.file(Revision::Unstaged, name);
        assert!(data.patch.is_none(), "{name}");
        assert!(data.notice.as_deref().unwrap().contains("Binary"), "{name}");
    }
}

#[test]
fn diff_blame_attributes_each_side_at_its_own_revision() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "first\nsecond\n");
    let root = fixture.commit("root");
    fixture.write("file.txt", "first\nchanged\n");
    let change = fixture.commit("change");
    let data = fixture.file(Revision::Commit(change.clone()), "file.txt");
    let blame = data.diff_blame.expect("diff blame");
    assert_eq!(blame.old.iter().map(|line| line.oid.as_str()).collect::<Vec<_>>(), vec![root.as_str(), root.as_str()]);
    assert_eq!(blame.new.iter().map(|line| line.oid.as_str()).collect::<Vec<_>>(), vec![root.as_str(), change.as_str()]);
    assert!(blame.new.iter().all(|line| !line.uncommitted));
    fixture.write("file.txt", "edited\nchanged\n");
    let data = fixture.file(Revision::Unstaged, "file.txt");
    let blame = data.diff_blame.expect("diff blame");
    assert_eq!(blame.old.iter().map(|line| line.oid.as_str()).collect::<Vec<_>>(), vec![root.as_str(), change.as_str()]);
    assert!(blame.old.iter().all(|line| !line.uncommitted));
    assert!(blame.new[0].uncommitted);
    assert!(!blame.new[1].uncommitted);
    fixture.git(&["add", "file.txt"]);
    let data = fixture.file(Revision::Staged, "file.txt");
    let blame = data.diff_blame.expect("diff blame");
    assert!(blame.old.iter().all(|line| !line.uncommitted));
    assert!(blame.new[0].uncommitted);
    assert!(!blame.new[1].uncommitted);
}

#[test]
fn filesystem_blame_maps_committed_and_modified_utf8_working_lines() {
    let fixture = GitFixture::new();
    let name = if cfg!(windows) { "space 名 file.txt" } else { "space 名\nfile.txt" };
    let original = "unchanged α\nreplace me\nunchanged 終\nlast without newline";
    fixture.write(name, original);
    let oid = fixture.commit("initial UTF-8 summary 摘要");
    let unchanged = file(&fixture.path, &fixture.path, None, Path::new(name)).unwrap();
    assert!(unchanged.blame_notice.is_none(), "{:?}", unchanged.blame_notice);
    assert_eq!(unchanged.blame.iter().map(|line| line.line).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    for line in &unchanged.blame {
        assert_eq!(line.oid, oid);
        assert_eq!(line.author, "Grove Fixture");
        assert_eq!(line.summary, "initial UTF-8 summary 摘要");
        assert_eq!(line.time, 0);
        assert!(!line.uncommitted);
    }
    let modified = "inserted 新\nunchanged α\nmodified β\nunchanged 終\nlast without newline";
    fixture.write(name, modified);
    let data = file(&fixture.path, &fixture.path, None, Path::new(name)).unwrap();
    assert!(matches!(&data.content, FileContent::Text(source) if source.as_ref() == modified));
    assert!(data.patch.is_none());
    assert!(data.notice.is_none());
    assert!(data.blame_notice.is_none(), "{:?}", data.blame_notice);
    assert_eq!(data.blame.iter().map(|line| line.line).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);
    for (index, line) in data.blame.iter().enumerate() {
        let uncommitted = matches!(index, 0 | 2);
        assert_eq!(line.uncommitted, uncommitted);
        if uncommitted {
            assert_eq!(line.oid, "0".repeat(oid.len()));
            assert_eq!(line.author, "Not Committed Yet");
        } else {
            assert_eq!(line.oid, oid);
            assert_eq!(line.author, "Grove Fixture");
            assert_eq!(line.summary, "initial UTF-8 summary 摘要");
            assert_eq!(line.time, 0);
        }
    }
    for revision in [Revision::Unstaged, Revision::Staged, Revision::Commit(oid), Revision::Comparison("HEAD".into())] {
        let data = fixture.file(revision, name);
        assert!(data.blame.is_empty());
        assert!(data.blame_notice.is_none());
    }
}

#[test]
fn filesystem_blame_explains_unborn_and_untracked_files_without_attribution() {
    let fixture = GitFixture::new();
    let name = "new file 名.txt";
    fixture.write(name, "no historical author\n");
    fixture.git(&["add", "--", name]);
    let unborn = file(&fixture.path, &fixture.path, None, Path::new(name)).unwrap();
    assert!(unborn.blame.is_empty());
    assert!(unborn.blame_notice.as_deref().unwrap().contains("HEAD commit"));
    fixture.commit("root");
    fixture.write("untracked name.txt", "not committed\n");
    let untracked = file(&fixture.path, &fixture.path, None, Path::new("untracked name.txt")).unwrap();
    assert!(untracked.blame.is_empty());
    assert!(untracked.blame_notice.as_deref().unwrap().contains("untracked"));
    assert!(matches!(untracked.content, FileContent::Text(_)));
}

#[test]
fn filesystem_blame_follows_indexed_renames_and_explains_untracked_renames() {
    let fixture = GitFixture::new();
    let source = "first tracked line\nsecond tracked line\n";
    fixture.write("old name.txt", source);
    let oid = fixture.commit("rename origin");
    std::fs::rename(fixture.path.join("old name.txt"), fixture.path.join("new 名 name.txt")).unwrap();
    let untracked = file(&fixture.path, &fixture.path, None, Path::new("new 名 name.txt")).unwrap();
    assert!(untracked.blame.is_empty());
    assert!(untracked.blame_notice.as_deref().unwrap().contains("renames not recorded in the index"));
    fixture.git(&["add", "--all"]);
    let indexed = file(&fixture.path, &fixture.path, None, Path::new("new 名 name.txt")).unwrap();
    assert!(indexed.blame_notice.is_none(), "{:?}", indexed.blame_notice);
    assert_eq!(indexed.blame.len(), 2);
    for line in &indexed.blame {
        assert_eq!(line.oid, oid);
        assert_eq!(line.summary, "rename origin");
        assert!(!line.uncommitted);
    }
}

#[test]
fn filesystem_blame_explains_binary_deleted_and_oversize_content() {
    let fixture = GitFixture::new();
    fixture.write("binary.bin", b"binary\0content\n");
    fixture.write("deleted.txt", "deleted working text\n");
    fixture.commit("root");
    std::fs::remove_file(fixture.path.join("deleted.txt")).unwrap();
    fixture.write("large.txt", vec![b'x'; fs::MAX_TEXT_BYTES as usize + 1]);
    for (name, notice) in [("binary.bin", "binary"), ("deleted.txt", "deleted"), ("large.txt", "2 MiB")] {
        let data = file(&fixture.path, &fixture.path, None, Path::new(name)).unwrap();
        assert!(data.blame.is_empty(), "{name}");
        assert!(data.blame_notice.as_deref().unwrap().contains(notice), "{name}: {:?}", data.blame_notice);
    }
}

#[test]
fn filesystem_blame_uses_loaded_stdin_text_and_handles_a_near_limit_line() {
    let fixture = GitFixture::new();
    fixture.write("captured.txt", "unchanged\nold text\n");
    let oid = fixture.commit("root");
    fixture.write("captured.txt", "a later filesystem version\n");
    let captured = "unchanged\ncaptured UTF-8 新 text\n";
    let data = blame(&fixture.path, Path::new("captured.txt"), captured).unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[0].oid, oid);
    assert!(!data[0].uncommitted);
    assert_eq!(data[1].line, 2);
    assert!(data[1].uncommitted);
    let long_source = "x".repeat(fs::MAX_TEXT_BYTES as usize - 1);
    fixture.write("captured.txt", &long_source);
    let data = file(&fixture.path, &fixture.path, None, Path::new("captured.txt")).unwrap();
    assert!(data.blame_notice.is_none(), "{:?}", data.blame_notice);
    assert_eq!(data.blame.len(), 1);
    assert_eq!(data.blame[0].line, 1);
    assert!(data.blame[0].uncommitted);
}

#[test]
fn blame_parser_accepts_crlf_or_lf_and_rejects_transformed_or_incomplete_mapping() {
    let oid = "1".repeat(40);
    let record = format!("{oid} 9 1 1\nauthor UTF-8 作者\nauthor-time 123\nsummary retained summary 摘要\nfilename \"space\\nname.txt\"\n\tfirst\r\n");
    for source in ["first\r\n", "first\n"] {
        let data = parse_blame(&mut record.as_bytes(), source).unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].line, 1);
        assert_eq!(data[0].oid, oid);
        assert_eq!(data[0].author, "UTF-8 作者");
        assert_eq!(data[0].summary, "retained summary 摘要");
        assert_eq!(data[0].time, 123);
    }
    assert!(parse_blame(&mut record.as_bytes(), "changed\r\n").unwrap_err().contains("transformed"));
    assert!(parse_blame(&mut record.as_bytes(), "first\r\nsecond\n").unwrap_err().contains("fewer lines"));
    let shifted = record.replacen(" 9 1 1\n", " 9 2 1\n", 1);
    assert!(parse_blame(&mut shifted.as_bytes(), "first\r\n").unwrap_err().contains("line numbers"));
}

#[test]
fn autocrlf_true_working_tree_blames_crlf_content() {
    let fixture = GitFixture::new();
    fixture.git(&["config", "core.autocrlf", "true"]);
    let root_source = numbered_source().replace('\n', "\r\n");
    fixture.write("file.txt", &root_source);
    let oid = fixture.commit("root crlf");
    let working_source = root_source.replace("line 025\r\n", "edited crlf\r\n");
    fixture.write("file.txt", &working_source);
    let preview = file(&fixture.path, &fixture.path, None, Path::new("file.txt")).unwrap();
    assert!(matches!(&preview.content, FileContent::Text(text) if text.as_ref() == working_source));
    assert!(preview.blame_notice.is_none(), "{:?}", preview.blame_notice);
    assert_eq!(preview.blame.len(), 96);
    assert!(preview.blame[24].uncommitted);
    assert_eq!(preview.blame[25].oid, oid);
    let unstaged = fixture.file(Revision::Unstaged, "file.txt");
    assert!(unstaged.notice.is_none(), "{:?}", unstaged.notice);
    assert!(unstaged.patch.is_some());
    let blame = unstaged.diff_blame.expect("diff blame");
    assert_eq!(blame.old.len(), 96);
    assert_eq!(blame.new.len(), 96);
    assert!(blame.new[24].uncommitted);
    assert!(!blame.new[25].uncommitted);
}

#[test]
fn deleted_working_tree_paths_leave_the_file_list() {
    let fixture = GitFixture::new();
    fixture.write("keep.txt", "keep\n");
    fixture.write("gone.txt", "gone\n");
    std::fs::create_dir_all(fixture.path.join("script")).unwrap();
    fixture.write("script/old.sh", "#!/bin/sh\n");
    fixture.commit("root");
    std::fs::remove_file(fixture.path.join("gone.txt")).unwrap();
    std::fs::remove_dir_all(fixture.path.join("script")).unwrap();
    let data = worktree(&fixture.path, &fixture.path).unwrap();
    assert_eq!(data.file_list, [PathBuf::from("keep.txt")]);
    assert!(data.unstaged_list.iter().any(|change| change.path == Path::new("gone.txt") && change.status == 'D'));
}

#[test]
fn worktree_and_unstaged_history_exclude_untracked_nested_repositories() {
    let fixture = GitFixture::new();
    fixture.write("tracked.txt", "tracked\n");
    fixture.commit("root");
    fixture.write("plain.txt", "plain\n");
    std::fs::create_dir_all(fixture.path.join("plain-dir")).unwrap();
    fixture.write("plain-dir/file.txt", "plain dir\n");
    fixture.git(&["init", "--quiet", "--initial-branch=main", "--template=", "nested"]);
    fixture.write("nested/file.txt", "nested\n");
    let data = worktree(&fixture.path, &fixture.path).unwrap();
    assert!(data.unstaged_list.iter().any(|change| change.path == Path::new("plain.txt") && change.status == '?'));
    assert!(data.unstaged_list.iter().any(|change| change.path == Path::new("plain-dir/file.txt") && change.status == '?'));
    assert!(!data.unstaged_list.iter().any(|change| change.path == Path::new("nested") || change.path.starts_with("nested")));
    assert!(data.file_list.contains(&PathBuf::from("plain.txt")));
    assert!(data.file_list.contains(&PathBuf::from("plain-dir/file.txt")));
    assert!(!data.file_list.iter().any(|file| file == Path::new("nested") || file.starts_with("nested")));
    let unstaged = history(&fixture.path, &fixture.path, Revision::Unstaged).unwrap();
    assert!(unstaged.file_list.iter().any(|change| change.path == Path::new("plain.txt")));
    assert!(unstaged.file_list.iter().any(|change| change.path == Path::new("plain-dir/file.txt")));
    assert!(!unstaged.file_list.iter().any(|change| change.path == Path::new("nested") || change.path.starts_with("nested")));
    let staged = history(&fixture.path, &fixture.path, Revision::Staged).unwrap();
    assert!(!staged.file_list.iter().any(|change| change.path == Path::new("nested") || change.path.starts_with("nested")));
}

#[test]
fn parallel_probe_results_preserve_input_order() {
    let item_list: Vec<usize> = (0..32).collect();
    let result_list = parallel_map(&item_list, |item| *item * *item);
    assert_eq!(result_list, item_list.iter().map(|item| *item * *item).collect::<Vec<_>>());
}

#[test]
#[should_panic(expected = "parallel worker failed")]
fn parallel_probe_propagates_worker_panic() {
    let item_list = [0, 1, 2, 3];
    let _ = parallel_map(&item_list, |item| {
        if *item == 2 {
            panic!("parallel worker failed");
        }
        *item
    });
}

#[test]
fn discover_reports_dirty_checkouts_and_untracked_content() {
    let fixture = GitFixture::new();
    fixture.write("tracked.txt", "tracked\n");
    fixture.commit("root");
    let clean = discover(&fixture.path).unwrap();
    let worktree = &clean.repository_list[0].worktree_list[0];
    assert!(!worktree.dirty);
    assert_eq!(worktree.upstream, None);
    assert_eq!(worktree.ahead, None);
    fixture.write("untracked.txt", "untracked\n");
    let dirty = discover(&fixture.path).unwrap();
    assert!(dirty.repository_list[0].worktree_list[0].dirty);
}

#[test]
fn discovery_prunes_git_ignored_directories() {
    let fixture = GitFixture::new();
    fixture.write(".gitignore", "ignored/\n");
    fixture.write("tracked.txt", "tracked\n");
    fixture.commit("root");
    std::fs::create_dir_all(fixture.path.join("ignored/nested")).unwrap();
    fixture.git(&["init", "--quiet", "--initial-branch=main", "--template=", "ignored/nested"]);
    fixture.write("ignored/nested/file.txt", "hidden\n");
    let root = grove_platform::canonicalize_path(&fixture.path).unwrap();
    let expected = vec![root.join("ignored")];
    assert_eq!(ignored_directories(&fixture.path), expected);
    let workspace = discover(&fixture.path).unwrap();
    assert_eq!(workspace.ignored_path_list, expected);
    assert_eq!(workspace.repository_list.len(), 1);
    assert_eq!(workspace.repository_list[0].common_dir, root.join(".git"));
    assert!(workspace.warning_list.is_empty(), "{:?}", workspace.warning_list);
}

#[test]
fn discovery_collects_ignored_paths_from_nested_repositories() {
    let fixture = GitFixture::new();
    fixture.write(".gitignore", "root-ignored/\n");
    fixture.write("tracked.txt", "tracked\n");
    fixture.git(&["init", "--quiet", "--initial-branch=main", "--template=", "nested"]);
    fixture.write("nested/.gitignore", "nested-ignored/\n");
    std::fs::create_dir_all(fixture.path.join("root-ignored")).unwrap();
    fixture.write("root-ignored/file.txt", "root ignored\n");
    std::fs::create_dir_all(fixture.path.join("nested/nested-ignored")).unwrap();
    fixture.write("nested/nested-ignored/file.txt", "nested ignored\n");
    fixture.git(&["-C", "nested", "add", ".gitignore"]);
    fixture.git(&["-C", "nested", "commit", "--quiet", "--message", "nested"]);
    fixture.commit("root");
    let root = grove_platform::canonicalize_path(&fixture.path).unwrap();
    let workspace = discover(&fixture.path).unwrap();
    assert_eq!(workspace.ignored_path_list, vec![root.join("nested/nested-ignored"), root.join("root-ignored")]);
    assert_eq!(workspace.repository_list.len(), 2);
    assert!(workspace.repository_list.iter().all(|repository| repository.worktree_list.iter().all(|worktree| !worktree.dirty)));
    assert!(workspace.warning_list.is_empty(), "{:?}", workspace.warning_list);
}

#[test]
fn discovery_keeps_multiple_repositories_in_stable_order() {
    let fixture = GitFixture::new();
    fixture.write("root.txt", "root\n");
    fixture.commit("root");
    for name in ["alpha", "beta"] {
        std::fs::create_dir_all(fixture.path.join(name)).unwrap();
        fixture.git(&["init", "--quiet", "--initial-branch=main", "--template=", name]);
        fixture.write(&format!("{name}/file.txt"), "file\n");
        fixture.git(&["-C", name, "add", "--all"]);
        fixture.git(&["-C", name, "commit", "--quiet", "--message", "nested"]);
    }
    let first = discover(&fixture.path).unwrap();
    let second = discover(&fixture.path).unwrap();
    assert_eq!(format!("{first:?}"), format!("{second:?}"));
    assert_eq!(first.repository_list.len(), 3);
    assert!(first.repository_list[0].workspace_root);
    let nested_name_list: Vec<&str> = first
        .repository_list
        .iter()
        .filter(|repository| !repository.workspace_root)
        .map(|repository| repository.name.as_str())
        .collect();
    assert_eq!(nested_name_list, ["alpha", "beta"]);
    assert!(first.warning_list.is_empty(), "{:?}", first.warning_list);
}

#[test]
fn discovery_sees_a_worktree_created_after_the_first_read() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "base\n");
    fixture.commit("root");
    assert_eq!(discover(&fixture.path).unwrap().repository_list[0].worktree_list.len(), 1);
    fixture.git(&["worktree", "add", "--quiet", "-b", "feature", "feature"]);
    let workspace = discover(&fixture.path).unwrap();
    let worktree = workspace.repository_list[0]
        .worktree_list
        .iter()
        .find(|worktree| worktree.branch.as_deref() == Some("feature"))
        .unwrap();
    assert_eq!(worktree.path, grove_platform::canonicalize_path(&fixture.path.join("feature")).unwrap());
    assert!(!worktree.primary);
    let main = workspace.repository_list[0].worktree_list.iter().find(|worktree| worktree.branch.as_deref() == Some("main")).unwrap();
    assert!(main.primary);
}

#[test]
fn discover_reads_the_upstream_and_its_distance() {
    let fixture = GitFixture::new();
    fixture.write("a.txt", "a\n");
    fixture.commit("root");
    fixture.git(&["init", "--quiet", "--bare", "remote.git"]);
    fixture.git(&["remote", "add", "origin", "./remote.git"]);
    fixture.git(&["push", "--quiet", "-u", "origin", "main"]);
    fixture.write("a.txt", "a\nb\n");
    fixture.commit("second");
    let workspace = discover(&fixture.path).unwrap();
    let worktree = &workspace.repository_list[0].worktree_list[0];
    assert_eq!(worktree.upstream.as_deref(), Some("origin/main"));
    assert_eq!((worktree.ahead, worktree.behind), (Some(1), Some(0)));
    assert!(!worktree.dirty);
}

#[test]
fn fetch_all_updates_ahead_and_behind_from_remote_tracking_refs() {
    let fixture = GitFixture::new();
    std::fs::create_dir_all(fixture.path.join(".git/info")).unwrap();
    fixture.write(".git/info/exclude", "remote.git/\n");
    fixture.write("a.txt", "a\n");
    fixture.commit("root");
    fixture.git(&["init", "--quiet", "--bare", "remote.git"]);
    fixture.git(&["remote", "add", "origin", "./remote.git"]);
    fixture.git(&["push", "--quiet", "-u", "origin", "main"]);
    let peer = fixture.path.with_file_name(format!("{}-peer", fixture.path.file_name().unwrap().to_string_lossy()));
    fixture.git(&["clone", "--quiet", "--branch", "main", "./remote.git", peer.to_str().unwrap()]);
    fixture.git(&["-C", peer.to_str().unwrap(), "config", "user.name", "Peer"]);
    fixture.git(&["-C", peer.to_str().unwrap(), "config", "user.email", "peer@example.invalid"]);
    fixture.git(&["-C", peer.to_str().unwrap(), "config", "commit.gpgsign", "false"]);
    std::fs::write(peer.join("peer.txt"), "peer\n").unwrap();
    fixture.git(&["-C", peer.to_str().unwrap(), "add", "--all"]);
    fixture.git(&["-C", peer.to_str().unwrap(), "commit", "--quiet", "--message", "peer"]);
    fixture.git(&["-C", peer.to_str().unwrap(), "push", "--quiet", "origin", "main"]);
    fixture.write("local.txt", "local\n");
    fixture.commit("local");
    let before = discover(&fixture.path).unwrap();
    let worktree = &before.repository_list[0].worktree_list[0];
    assert_eq!((worktree.ahead, worktree.behind), (Some(1), Some(0)));
    crate::fetch_all(&fixture.path).unwrap();
    let after = discover(&fixture.path).unwrap();
    let worktree = &after.repository_list[0].worktree_list[0];
    assert_eq!((worktree.ahead, worktree.behind), (Some(1), Some(1)));
    let _ = std::fs::remove_dir_all(peer);
}

#[test]
fn comparison_bases_open_on_the_pull_request_base_not_the_first_ref() {
    let fixture = GitFixture::new();
    std::fs::create_dir_all(fixture.path.join(".git/info")).unwrap();
    fixture.write(".git/info/exclude", "remote.git/\n");
    for directory in ["src", "develop", "feature"] {
        std::fs::create_dir_all(fixture.path.join(directory)).unwrap();
    }
    fixture.write("src/main.txt", "main v1\n");
    fixture.commit("C1 main scaffold");
    fixture.git(&["branch", "develop"]);
    fixture.write("src/main.txt", "main v2\n");
    fixture.commit("C2 main feature");
    // A monthly preview branch rebuilt from an old main commit, with other people's work.
    fixture.git(&["checkout", "--quiet", "develop"]);
    fixture.write("develop/preview.txt", "preview v1\n");
    fixture.commit("D1 develop preview");
    fixture.write("develop/wip.rs", "fn wip() {}\n");
    fixture.commit("D2 develop parallel work");
    fixture.git(&["checkout", "--quiet", "main"]);
    fixture.write("src/api.rs", "fn api() {}\n");
    fixture.commit("C3 main api");
    fixture.git(&["init", "--quiet", "--bare", "remote.git"]);
    fixture.git(&["remote", "add", "origin", "./remote.git"]);
    fixture.git(&["push", "--quiet", "origin", "main"]);
    fixture.git(&["push", "--quiet", "origin", "develop"]);
    fixture.git(&["fetch", "--quiet", "origin"]);
    fixture.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
    // The pull request branch was cut from the baseline and adds its own commits.
    fixture.git(&["checkout", "--quiet", "-b", "feature/xxx", "origin/main"]);
    fixture.write("feature/feature.rs", "pub fn feature() {}\n");
    fixture.commit("F1 feature api");
    fixture.write("feature/tests.rs", "#[test] fn feature() {}\n");
    fixture.commit("F2 feature tests");

    let data = worktree(&fixture.path, &fixture.path).unwrap();
    assert_eq!(data.branch.as_deref(), Some("feature/xxx"));
    // `develop` sorts first and the branch itself is also a ref; the request base leads instead.
    assert_eq!(data.base_ref_list.first().map(|base| base.reference.as_str()), Some("main"));
    assert_eq!(data.base_ref_list.first().and_then(|base| base.remote.as_deref()), None);
    assert!(!data.base_ref_list.iter().any(|base| base.reference == "feature/xxx"));
    for reference in ["develop", "origin/develop", "origin/main"] {
        assert!(data.base_ref_list.iter().any(|base| base.reference == reference), "{reference}");
    }
    // The menu groups local branches before remote ones, and remote refs keep their remote name.
    assert!(data.base_ref_list.iter().any(|base| base.remote.is_none()));
    let origin_start = data.base_ref_list.iter().position(|base| base.remote.as_deref() == Some("origin")).unwrap();
    assert!(data.base_ref_list[origin_start..].iter().all(|base| base.remote.as_deref() == Some("origin")));
    assert!(data.base_ref_list[..origin_start].iter().all(|base| base.remote.is_none()));

    let baseline = history(&fixture.path, &fixture.path, Revision::Comparison("main".into())).unwrap();
    let range = baseline.compare.as_ref().expect("pull request range");
    assert_eq!(range.base, "main");
    assert_eq!((range.ahead, range.behind), (2, 0));
    assert_eq!(
        range.commit_list.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(),
        ["F2 feature tests", "F1 feature api"]
    );
    // The main tip is the merge base, so only the branch's own files differ.
    assert_eq!(range.file_count, 2);
    assert_eq!(baseline.file_list.len(), 2);

    // The diverged preview branch is still offered, and its request view carries the main
    // commits the preview lacks; this is the large diff the default must not open on.
    let preview = history(&fixture.path, &fixture.path, Revision::Comparison("develop".into())).unwrap();
    let range = preview.compare.as_ref().expect("preview range");
    // Our side adds C2, C3 and the feature commits; the preview's own work stays behind.
    assert_eq!((range.ahead, range.behind), (4, 2));
    assert!(range.commit_list.iter().any(|commit| commit.subject == "C2 main feature"));
    assert!(!range.commit_list.iter().any(|commit| commit.subject == "D2 develop parallel work"));
    assert!(range.file_count > baseline.file_list.len());
}

#[test]
fn comparison_base_prefers_the_remote_tip_over_a_stale_local_baseline() {
    let fixture = GitFixture::new();
    std::fs::create_dir_all(fixture.path.join(".git/info")).unwrap();
    fixture.write(".git/info/exclude", "remote.git/\n");
    fixture.write("a.txt", "a\n");
    fixture.commit("root");
    fixture.git(&["init", "--quiet", "--bare", "remote.git"]);
    fixture.git(&["remote", "add", "origin", "./remote.git"]);
    fixture.git(&["push", "--quiet", "-u", "origin", "main"]);
    fixture.git(&["fetch", "--quiet", "origin"]);
    fixture.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
    // A peer advances the baseline remote while the local copy stays behind.
    fixture.git(&["checkout", "--quiet", "-b", "peer", "origin/main"]);
    fixture.write("b.txt", "b\n");
    fixture.commit("peer");
    fixture.git(&["push", "--quiet", "origin", "HEAD:main"]);
    fixture.git(&["checkout", "--quiet", "main"]);
    fixture.git(&["fetch", "--quiet", "origin"]);
    fixture.git(&["checkout", "--quiet", "-b", "feature/stale"]);
    fixture.write("feature.txt", "feature\n");
    fixture.commit("feature");

    let data = worktree(&fixture.path, &fixture.path).unwrap();
    // Comparing against the stale local main would replay the peer commit into the request.
    assert_eq!(data.base_ref_list.first().map(|base| base.reference.as_str()), Some("origin/main"));
    assert!(data.base_ref_list.iter().any(|base| base.reference == "main"));
}

#[test]
fn comparison_rehearses_committed_staged_unstaged_and_untracked_changes() {
    let fixture = GitFixture::new();
    fixture.write("base.txt", "base\n");
    fixture.write("staged.txt", "staged v1\n");
    fixture.write("unstaged.txt", "unstaged v1\n");
    fixture.commit("root");
    fixture.git(&["checkout", "--quiet", "-b", "feature/rehearse"]);
    fixture.write("committed.txt", "committed\n");
    fixture.commit("feature commit");
    fixture.write("staged.txt", "staged v2\n");
    fixture.git(&["add", "--", "staged.txt"]);
    fixture.write("unstaged.txt", "unstaged v2\n");
    fixture.write("untracked.txt", "untracked line\n");

    let rehearsal = history(&fixture.path, &fixture.path, Revision::Comparison("main".into())).unwrap();
    let range = rehearsal.compare.as_ref().expect("rehearsal range");
    assert_eq!(range.ahead, 1);
    let path_list: Vec<&Path> = rehearsal.file_list.iter().map(|change| change.path.as_path()).collect();
    for file in ["committed.txt", "staged.txt", "unstaged.txt", "untracked.txt"] {
        assert!(path_list.contains(&Path::new(file)), "{file}");
    }
    let untracked = rehearsal.file_list.iter().find(|change| change.path == Path::new("untracked.txt")).unwrap();
    assert_eq!((untracked.status, untracked.additions, untracked.deletions), ('A', Some(1), Some(0)));
    // The aggregate is the whole rehearsal: +1 committed, +1/-1 staged, +1/-1 unstaged, +1 untracked.
    assert_eq!((range.file_count, range.additions, range.deletions), (4, Some(4), Some(2)));

    let revision = Some(Revision::Comparison("main".into()));
    let staged = file(&fixture.path, &fixture.path, revision.clone(), Path::new("staged.txt")).unwrap();
    assert!(matches!(&staged.content, FileContent::Text(source) if source.as_ref() == "staged v2\n"));
    let patch = staged.patch.as_deref().unwrap();
    assert!(patch.contains("-staged v1") && patch.contains("+staged v2"));
    let untracked = file(&fixture.path, &fixture.path, revision, Path::new("untracked.txt")).unwrap();
    assert!(untracked.patch.as_deref().unwrap().contains("+untracked line"));
}

#[test]
fn commit_summaries_carry_line_counts_from_shortstat() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "a\nb\n");
    fixture.commit("root adds two lines");
    fixture.write("file.txt", "a\nb\nc\n");
    fixture.commit("grow adds one line");
    fixture.write("file.txt", "a\nc\n");
    fixture.commit("shrink deletes one line");
    let commit_list = commits(&fixture.path, "HEAD").unwrap();
    assert_eq!(commit_list.len(), 3);
    assert_eq!((commit_list[0].additions, commit_list[0].deletions), (Some(0), Some(1)));
    assert_eq!((commit_list[1].additions, commit_list[1].deletions), (Some(1), Some(0)));
    assert_eq!((commit_list[2].additions, commit_list[2].deletions), (Some(2), Some(0)));
}

#[test]
fn worktree_commit_summaries_refresh_when_head_moves() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "one\n");
    let first = fixture.commit("root commit");
    let first_read = worktree(&fixture.path, &fixture.path).unwrap();
    let repeated = worktree(&fixture.path, &fixture.path).unwrap();
    assert_eq!(first_read.commit_list.len(), 1);
    assert_eq!(repeated.commit_list.len(), 1);
    assert_eq!((first_read.commit_list[0].oid.as_str(), first_read.commit_list[0].subject.as_str()), (first.as_str(), "root commit"));
    assert_eq!((repeated.commit_list[0].oid.as_str(), repeated.commit_list[0].subject.as_str()), (first.as_str(), "root commit"));
    fixture.write("file.txt", "one\ntwo\n");
    let second = fixture.commit("second commit");
    let refreshed = worktree(&fixture.path, &fixture.path).unwrap();
    assert_eq!(refreshed.commit_list.len(), 2);
    assert_eq!(refreshed.commit_list[0].oid, second);
    assert_eq!(refreshed.commit_list[0].subject, "second commit");
    assert_eq!(refreshed.commit_list[1].oid, first);
}

#[test]
fn image_files_return_image_content_with_dimensions_and_bytes() {
    let fixture = GitFixture::new();
    fixture.write("pixel.png", PIXEL_PNG);
    fixture.write("note.txt", "plain text\n");
    let image = file(&fixture.path, &fixture.path, None, Path::new("pixel.png")).unwrap();
    assert!(image.notice.is_none());
    assert!(image.patch.is_none());
    assert!(image.blame.is_empty());
    assert!(image.blame_notice.as_deref().unwrap().contains("image"));
    assert!(
        matches!(&image.content, FileContent::Image(data) if data.format == ImageFormat::Png && data.width == Some(1) && data.height == Some(1) && data.bytes.as_slice() == PIXEL_PNG && data.byte_len == PIXEL_PNG.len() as u64 && data.byte_len() == PIXEL_PNG.len() as u64)
    );
    let text = file(&fixture.path, &fixture.path, None, Path::new("note.txt")).unwrap();
    assert!(matches!(&text.content, FileContent::Text(source) if source.as_ref() == "plain text\n"));
    fixture.write("broken.png", b"not an image");
    let broken = file(&fixture.path, &fixture.path, None, Path::new("broken.png")).unwrap();
    assert!(matches!(&broken.content, FileContent::Unavailable(message) if message.contains("PNG")));
}

#[test]
fn svg_images_read_dimensions_from_attributes_and_view_box() {
    let fixture = GitFixture::new();
    fixture.write(
        "sized.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12px\" height=\"8\"><rect width=\"12\" height=\"8\"/></svg>",
    );
    fixture.write("boxed.SVG", "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 16\"></svg>");
    fixture.write("unsized.svg", "<svg><circle/></svg>");
    let sized = file(&fixture.path, &fixture.path, None, Path::new("sized.svg")).unwrap();
    assert!(matches!(&sized.content, FileContent::Image(data) if data.format == ImageFormat::Svg && data.width == Some(12) && data.height == Some(8)));
    assert!(sized.blame_notice.as_deref().unwrap().contains("image"));
    let boxed = file(&fixture.path, &fixture.path, None, Path::new("boxed.SVG")).unwrap();
    assert!(matches!(&boxed.content, FileContent::Image(data) if data.format == ImageFormat::Svg && data.width == Some(24) && data.height == Some(16)));
    let plain = file(&fixture.path, &fixture.path, None, Path::new("unsized.svg")).unwrap();
    assert!(matches!(&plain.content, FileContent::Image(data) if data.format == ImageFormat::Svg && data.width.is_none() && data.height.is_none()));
}

#[test]
fn worktree_states_refreshes_only_requested_checkouts() {
    let fixture = GitFixture::new();
    fixture.write("tracked.txt", "tracked\n");
    let base = fixture.commit("root");
    fixture.git(&["worktree", "add", "--quiet", "-b", "feature", "feature"]);
    let root = grove_platform::canonicalize_path(&fixture.path).unwrap();
    let feature = grove_platform::canonicalize_path(&fixture.path.join("feature")).unwrap();
    fixture.write("root-dirty.txt", "dirty\n");
    std::fs::write(feature.join("feature-dirty.txt"), "dirty\n").unwrap();
    let snapshot_list = worktree_states(&root, std::slice::from_ref(&feature)).unwrap();
    assert_eq!(snapshot_list.len(), 1);
    let feature_state = &snapshot_list[0];
    assert_eq!(feature_state.path, feature);
    assert_eq!(feature_state.branch.as_deref(), Some("feature"));
    assert_eq!(feature_state.head.as_deref(), Some(base.as_str()));
    assert!(!feature_state.primary && !feature_state.locked);
    assert!(feature_state.dirty);
    assert_eq!((feature_state.ahead, feature_state.behind, feature_state.upstream.as_deref()), (None, None, None));
    std::fs::remove_file(feature.join("feature-dirty.txt")).unwrap();
    let clean_list = worktree_states(&root, &[feature]).unwrap();
    assert!(!clean_list[0].dirty);
    assert!(worktree_states(&root, &[PathBuf::from("/")]).is_err());
}

#[test]
fn svg_images_over_the_pixel_limit_are_unavailable() {
    let fixture = GitFixture::new();
    fixture.write("huge.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"5000\" height=\"5000\"></svg>");
    fixture.write("huge-viewbox.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 4096 4097\"></svg>");
    let huge = file(&fixture.path, &fixture.path, None, Path::new("huge.svg")).unwrap();
    assert!(matches!(&huge.content, FileContent::Unavailable(message) if message.contains("16 megapixel")));
    let huge_viewbox = file(&fixture.path, &fixture.path, None, Path::new("huge-viewbox.svg")).unwrap();
    assert!(matches!(&huge_viewbox.content, FileContent::Unavailable(message) if message.contains("16 megapixel")));
}

#[test]
fn file_history_lists_linear_changes_newest_first_and_skips_unrelated_commits() {
    let fixture = GitFixture::new();
    let name = "dir name/tracked 名.txt";
    std::fs::create_dir_all(fixture.path.join("dir name")).unwrap();
    fixture.write(name, "one\n");
    let first = fixture.commit("create tracked file");
    fixture.write("unrelated.txt", "ignored\n");
    fixture.commit("add unrelated file");
    fixture.write(name, "one\ntwo\n");
    let second = fixture.commit("edit tracked file twice");
    fixture.write("unrelated.txt", "ignored again\n");
    fixture.commit("edit unrelated file");
    fixture.write(name, "one\ntwo\nthree\n");
    let third = fixture.commit("edit tracked file thrice");
    std::fs::remove_file(fixture.path.join(name)).unwrap();
    let deleted = fixture.commit("delete tracked file");
    let data = file_history(&fixture.path, &fixture.path, Path::new(name)).unwrap();
    assert_eq!(data.path, PathBuf::from(name));
    let oid_list: Vec<&str> = data.entry_list.iter().map(|entry| entry.oid.as_str()).collect();
    assert_eq!(oid_list, vec![deleted.as_str(), third.as_str(), second.as_str(), first.as_str()]);
    let shape_list: Vec<(PathBuf, Option<PathBuf>, char)> = data.entry_list.iter().map(|entry| (entry.path.clone(), entry.old_path.clone(), entry.status)).collect();
    assert_eq!(
        shape_list,
        vec![
            (PathBuf::from(name), None, 'D'),
            (PathBuf::from(name), None, 'M'),
            (PathBuf::from(name), None, 'M'),
            (PathBuf::from(name), None, 'A'),
        ]
    );
    let subject_list: Vec<&str> = data.entry_list.iter().map(|entry| entry.subject.as_str()).collect();
    assert_eq!(subject_list, vec!["delete tracked file", "edit tracked file thrice", "edit tracked file twice", "create tracked file"]);
    let commit_list = commits(&fixture.path, "HEAD").unwrap();
    for entry in &data.entry_list {
        let summary = commit_list.iter().find(|commit| commit.oid == entry.oid).unwrap();
        assert_eq!(entry.author, "Grove Fixture");
        assert_eq!(entry.author, summary.author);
        assert_eq!(entry.date, summary.date);
        assert_eq!(entry.subject, summary.subject);
    }
}

#[test]
fn file_history_excludes_merge_commits() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "base\n");
    let base = fixture.commit("base version");
    fixture.write("file.txt", "main edit\n");
    let main_edit = fixture.commit("main edit");
    fixture.git(&["checkout", "--quiet", "-b", "topic", &base]);
    fixture.write("file.txt", "topic edit\n");
    let topic_edit = fixture.commit("topic edit");
    fixture.git(&["checkout", "--quiet", "main"]);
    let merge_output = fixture.command(&["merge", "--no-ff", "--no-commit", "topic"]);
    assert!(!merge_output.status.success());
    fixture.write("file.txt", "resolved\n");
    fixture.commit("merge topic");
    let merge = fixture.git(&["rev-parse", "HEAD"]);
    let data = file_history(&fixture.path, &fixture.path, Path::new("file.txt")).unwrap();
    let oid_list: Vec<&str> = data.entry_list.iter().map(|entry| entry.oid.as_str()).collect();
    assert_eq!(data.entry_list.len(), 3);
    assert!(oid_list.contains(&main_edit.as_str()));
    assert!(oid_list.contains(&topic_edit.as_str()));
    assert_eq!(oid_list.last().copied(), Some(base.as_str()));
    assert!(!oid_list.contains(&merge.as_str()));
}

#[test]
fn file_history_follows_rename_chain_with_original_paths_and_order() {
    let fixture = GitFixture::new();
    let old_source: String = (1..=10).map(|index| format!("line {index}\n")).collect();
    fixture.write("old name.txt", &old_source);
    let created = fixture.commit("create old file");
    fixture.write("old name.txt", format!("{old_source}old extra\n"));
    let edited_before = fixture.commit("edit old file");
    fixture.git(&["mv", "old name.txt", "middle name.txt"]);
    fixture.write("middle name.txt", format!("{old_source}old extra\nmiddle extra\n"));
    let renamed_once = fixture.commit("rename to middle");
    fixture.write("middle name.txt", format!("{old_source}old extra\nmiddle extra\nmiddle edit\n"));
    let edited_middle = fixture.commit("edit middle file");
    std::fs::create_dir_all(fixture.path.join("new dir")).unwrap();
    fixture.git(&["mv", "middle name.txt", "new dir/new 名.txt"]);
    let renamed_twice = fixture.commit("rename into new dir");
    fixture.write("new dir/new 名.txt", format!("{old_source}old extra\nmiddle extra\nmiddle edit\nfinal\n"));
    let edited_after = fixture.commit("edit new file");
    let data = file_history(&fixture.path, &fixture.path, Path::new("new dir/new 名.txt")).unwrap();
    assert_eq!(data.path, PathBuf::from("new dir/new 名.txt"));
    let shape_list: Vec<(String, PathBuf, Option<PathBuf>, char)> = data
        .entry_list
        .iter()
        .map(|entry| (entry.oid.clone(), entry.path.clone(), entry.old_path.clone(), entry.status))
        .collect();
    assert_eq!(
        shape_list,
        vec![
            (edited_after, PathBuf::from("new dir/new 名.txt"), None, 'M'),
            (renamed_twice, PathBuf::from("new dir/new 名.txt"), Some(PathBuf::from("middle name.txt")), 'R'),
            (edited_middle, PathBuf::from("middle name.txt"), None, 'M'),
            (renamed_once, PathBuf::from("middle name.txt"), Some(PathBuf::from("old name.txt")), 'R'),
            (edited_before, PathBuf::from("old name.txt"), None, 'M'),
            (created, PathBuf::from("old name.txt"), None, 'A'),
        ]
    );
    assert_eq!(data.entry_list[1].subject, "rename into new dir");
    assert_eq!(data.entry_list[3].subject, "rename to middle");
    assert_eq!(data.entry_list[1].author, "Grove Fixture");
    assert_eq!(data.entry_list[3].author, "Grove Fixture");
}

#[test]
fn file_history_returns_empty_history_for_unborn_and_untracked_files() {
    let fixture = GitFixture::new();
    fixture.write("untracked.txt", "not committed\n");
    let unborn = file_history(&fixture.path, &fixture.path, Path::new("untracked.txt")).unwrap();
    assert_eq!(unborn.path, PathBuf::from("untracked.txt"));
    assert!(unborn.entry_list.is_empty());
    std::fs::remove_file(fixture.path.join("untracked.txt")).unwrap();
    fixture.write("tracked.txt", "one\n");
    let root = fixture.commit("root commit");
    fixture.write("untracked.txt", "still not committed\n");
    let untracked = file_history(&fixture.path, &fixture.path, Path::new("untracked.txt")).unwrap();
    assert_eq!(untracked.path, PathBuf::from("untracked.txt"));
    assert!(untracked.entry_list.is_empty());
    let tracked = file_history(&fixture.path, &fixture.path, Path::new("tracked.txt")).unwrap();
    assert_eq!(tracked.entry_list.len(), 1);
    assert_eq!(tracked.entry_list[0].oid, root);
    assert_eq!(tracked.entry_list[0].status, 'A');
}

#[test]
fn file_history_rejects_outside_worktrees_and_invalid_relative_paths() {
    let fixture = GitFixture::new();
    fixture.write("file.txt", "one\n");
    fixture.commit("root");
    assert!(file_history(&fixture.path, &std::env::temp_dir(), Path::new("file.txt")).is_err());
    assert!(file_history(&fixture.path, &fixture.path, Path::new("../outside.txt")).is_err());
    assert!(file_history(&fixture.path, &fixture.path, Path::new("/absolute.txt")).is_err());
    assert!(file_history(&fixture.path, &fixture.path, Path::new("")).is_err());
    assert!(file_history(&fixture.path, &fixture.path, Path::new("dir/../file.txt")).is_err());
}
