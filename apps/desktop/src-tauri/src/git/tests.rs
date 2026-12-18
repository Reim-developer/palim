//! Backend tests against real temporary Git repositories.

use std::path::PathBuf;

use super::actions::{commit, stage, unstage};
use super::diff::diff_with_limits;
use super::status::status_with_limit;
use super::{diff, status as read_status, validate_relative_path};

/// A real repository in a fresh temporary directory, with a
/// local identity so commits work without global config.
pub(super) struct Repo {
    pub(super) root: PathBuf,
    /// Removes the repository when the test ends.
    _guard: tempfile::TempDir,
}

impl Repo {
    pub(super) fn new(_name: &str) -> Self {
        let guard = tempfile::tempdir().unwrap();
        let root = guard.path().to_path_buf();
        let repository = git2::Repository::init(&root).unwrap();
        let mut config = repository.config().unwrap();
        config.set_str("user.name", "Palim Test").unwrap();
        config
            .set_str("user.email", "test@example.invalid")
            .unwrap();
        /* Fixtures assert exact bytes after checkout and
         * stash; the runner's global autocrlf (true by
         * default on Windows) must not rewrite them. */
        config.set_str("core.autocrlf", "false").unwrap();
        drop(config);
        drop(repository);
        Self {
            root,
            _guard: guard,
        }
    }

    pub(super) fn write(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub(super) fn write_bytes(&self, relative: &str, bytes: &[u8]) {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    pub(super) fn stage(&self, paths: &[&str]) {
        let owned: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
        stage(&self.root, &owned).unwrap();
    }

    pub(super) fn commit_all(&self, message: &str) {
        commit(&self.root, message).unwrap();
    }

    fn entry<'a>(status: &'a super::GitStatus, path: &str) -> &'a super::status::GitEntry {
        status
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .unwrap_or_else(|| {
                panic!(
                    "no entry for {path}; entries: {:?}",
                    status
                        .entries
                        .iter()
                        .map(|e| (&e.path, e.staged, e.unstaged, &e.old_path))
                        .collect::<Vec<_>>()
                )
            })
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn unborn_repository_reports_branch_and_untracked() {
    let repo = Repo::new("unborn");
    repo.write("note.txt", "hello\n");
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.state, "ok");
    assert!(status.unborn);
    assert!(status.branch.is_some());
    assert_eq!(status.untracked_total, 1);
    let entry = Repo::entry(&status, "note.txt");
    assert_eq!(entry.unstaged, Some("untracked"));
    assert_eq!(entry.staged, None);
}

#[test]
fn folder_outside_a_repository_is_a_plain_state() {
    let temp_guard_25 = tempfile::tempdir().unwrap();
    let root = temp_guard_25.path().to_path_buf();
    /* The temp directory itself must not be inside a repository
     * for this to hold; if it ever is, the state is "ok" and the
     * test says so instead of passing silently. */
    let status = read_status(&root).unwrap();
    assert_eq!(status.state, "not-repository");
}

#[test]
fn staged_and_unstaged_changes_are_separate() {
    let repo = Repo::new("separate");
    repo.write("a.txt", "one\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("first");
    repo.write("a.txt", "two\n");
    repo.stage(&["a.txt"]);
    repo.write("a.txt", "three\n");
    repo.write("b.txt", "new\n");

    let status = read_status(&repo.root).unwrap();
    assert!(!status.unborn);
    assert_eq!(status.staged_total, 1);
    assert_eq!(status.unstaged_total, 1);
    assert_eq!(status.untracked_total, 1);
    let entry = Repo::entry(&status, "a.txt");
    assert_eq!(entry.staged, Some("modified"));
    assert_eq!(entry.unstaged, Some("modified"));

    let staged_diff = diff(&repo.root, "a.txt", true).unwrap();
    let texts: Vec<&str> = staged_diff.lines.iter().map(|l| l.text.as_str()).collect();
    assert!(texts.contains(&"two"), "{texts:?}");
    assert!(!texts.contains(&"three"), "{texts:?}");
    let unstaged_diff = diff(&repo.root, "a.txt", false).unwrap();
    let texts: Vec<&str> = unstaged_diff
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert!(texts.contains(&"three"), "{texts:?}");

    let untracked_diff = diff(&repo.root, "b.txt", false).unwrap();
    assert!(untracked_diff
        .lines
        .iter()
        .any(|line| line.kind == "add" && line.text == "new"));
}

#[test]
fn stage_unstage_and_commit_round_trip() {
    let repo = Repo::new("roundtrip");
    repo.write("a.txt", "one\n");
    /* Nothing staged: commit is refused, never implicit. */
    assert!(commit(&repo.root, "nope").is_err());
    repo.stage(&["a.txt"]);
    /* Unstage before the first commit removes the index entry. */
    unstage(&repo.root, &["a.txt".to_owned()]).unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.staged_total, 0);
    assert_eq!(status.untracked_total, 1);

    repo.stage(&["a.txt"]);
    let made = commit(&repo.root, "  first commit  ").unwrap();
    assert_eq!(made.short_id.len(), 7);
    let status = read_status(&repo.root).unwrap();
    assert_eq!(
        status.staged_total + status.unstaged_total + status.untracked_total,
        0
    );

    /* Modify, stage, unstage: back to a plain modification, and
     * the working tree content is untouched throughout. */
    repo.write("a.txt", "two\n");
    repo.stage(&["a.txt"]);
    unstage(&repo.root, &["a.txt".to_owned()]).unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(Repo::entry(&status, "a.txt").unstaged, Some("modified"));
    assert_eq!(
        std::fs::read_to_string(repo.root.join("a.txt")).unwrap(),
        "two\n"
    );
    /* Empty message and nothing-staged are both refused. */
    assert!(commit(&repo.root, "   ").is_err());
    assert!(commit(&repo.root, "again").is_err());
}

#[test]
fn deletion_stages_and_unstages() {
    let repo = Repo::new("deletion");
    repo.write("gone.txt", "x\n");
    repo.stage(&["gone.txt"]);
    repo.commit_all("add");
    std::fs::remove_file(repo.root.join("gone.txt")).unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(Repo::entry(&status, "gone.txt").unstaged, Some("deleted"));
    repo.stage(&["gone.txt"]);
    let status = read_status(&repo.root).unwrap();
    assert_eq!(Repo::entry(&status, "gone.txt").staged, Some("deleted"));
    unstage(&repo.root, &["gone.txt".to_owned()]).unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(Repo::entry(&status, "gone.txt").unstaged, Some("deleted"));
}

#[test]
fn staged_rename_reports_old_path() {
    let repo = Repo::new("rename");
    repo.write("old name.txt", "same content\n".repeat(4).as_str());
    repo.stage(&["old name.txt"]);
    repo.commit_all("add");
    std::fs::rename(
        repo.root.join("old name.txt"),
        repo.root.join("new name.txt"),
    )
    .unwrap();
    repo.stage(&["new name.txt", "old name.txt"]);
    let status = read_status(&repo.root).unwrap();
    let entry = Repo::entry(&status, "new name.txt");
    assert_eq!(entry.staged, Some("renamed"));
    assert_eq!(entry.old_path.as_deref(), Some("old name.txt"));
    /* Unstaging both sides restores the pre-rename index. */
    unstage(
        &repo.root,
        &["new name.txt".to_owned(), "old name.txt".to_owned()],
    )
    .unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.staged_total, 0);
}

#[test]
fn ahead_and_behind_against_upstream() {
    let repo = Repo::new("ahead-behind");
    repo.write("a.txt", "one\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("first");
    let repository = git2::Repository::open(&repo.root).unwrap();
    let head = repository.head().unwrap();
    let branch = head.shorthand().unwrap().to_owned();
    let target = head.target().unwrap();
    repository
        .branch("upstream", &repository.find_commit(target).unwrap(), false)
        .unwrap();
    let mut config = repository.config().unwrap();
    config
        .set_str(&format!("branch.{branch}.remote"), ".")
        .unwrap();
    config
        .set_str(&format!("branch.{branch}.merge"), "refs/heads/upstream")
        .unwrap();
    drop(config);
    drop(head);
    drop(repository);

    repo.write("a.txt", "two\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("second");
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.ahead, 1);
    assert_eq!(status.behind, 0);
    assert!(status.upstream.is_some());
}

#[test]
fn hostile_paths_are_refused_and_odd_names_work() {
    for bad in [
        "../escape.txt",
        "a/../../escape.txt",
        "/absolute.txt",
        ".git/config",
        ".GIT/config",
        "sub/.git/config",
        "a\\..\\escape.txt",
        "C:/windows.txt",
        "a//b.txt",
        "./a.txt",
        "",
    ] {
        assert!(validate_relative_path(bad).is_err(), "{bad}");
    }
    let repo = Repo::new("odd-names");
    /* A glob character in a name is the odd case; `*`
     * cannot exist in a Windows file name at all. */
    #[cfg(not(windows))]
    let names = [
        "[draft] *.txt",
        "-leading-dash.txt",
        "sp ace.txt",
        "ünïcode.txt",
    ];
    #[cfg(windows)]
    let names = [
        "[draft].txt",
        "-leading-dash.txt",
        "sp ace.txt",
        "ünïcode.txt",
    ];
    for name in names {
        repo.write(name, "content\n");
        repo.stage(&[name]);
        let shown = diff(&repo.root, name, true).unwrap();
        assert!(
            shown.lines.iter().any(|line| line.text == "content"),
            "{name}"
        );
    }
    repo.commit_all("odd names");
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.entries.len(), 0);
    /* Staging outside the repository is refused end to end. */
    assert!(stage(&repo.root, &["../outside.txt".to_owned()]).is_err());
    assert!(stage(&repo.root, &[".git/config".to_owned()]).is_err());
}

#[test]
fn windows_alias_paths_are_refused() {
    /* Regression: trailing dots/spaces, ADS colons, and
     * reserved device names alias other files on Windows, so
     * a path accepted here must name itself there too. */
    for bad in [
        "config.",
        "config ",
        "dir./file.txt",
        "dir /file.txt",
        "file.txt:hidden",
        "dir:stream/file.txt",
        "CON",
        "con.txt",
        "dir/NUL.txt",
        "COM1.txt",
        "lpt9",
        "aux .txt",
        "prn/file.txt",
    ] {
        assert!(validate_relative_path(bad).is_err(), "accepted: {bad}");
    }
    for good in [
        "console.txt",
        "con-artist.txt",
        "com10.txt",
        "auxiliary/file.txt",
        "my file.txt",
        ".gitignore",
    ] {
        assert!(validate_relative_path(good).is_ok(), "rejected: {good}");
    }
}

#[test]
fn diff_of_one_huge_line_is_bounded_and_reported() {
    /* Regression: the whole line was copied before the caps
     * bit. The display text is now sliced from the borrowed
     * bytes; the cap and its marker still report truncation. */
    let repo = Repo::new("huge-line");
    let mut content = "x".repeat(200_000);
    content.push('\n');
    content.push_str(&"\u{e9}".repeat(5_000));
    content.push('\n');
    repo.write("bundle.txt", &content);
    let shown = diff(&repo.root, "bundle.txt", false).unwrap();
    assert!(shown.truncated);
    for line in &shown.lines {
        assert!(
            line.text.chars().count() <= super::DIFF_LINE_CHAR_LIMIT + 4,
            "{} chars",
            line.text.chars().count()
        );
    }
    let adds: Vec<&str> = shown
        .lines
        .iter()
        .filter(|line| line.kind == "add")
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(adds.len(), 2);
    assert!(adds[0].ends_with(" ..."), "marker missing");
    assert_eq!(adds[1].chars().count(), super::DIFF_LINE_CHAR_LIMIT + 4);
}

#[test]
fn ignored_files_are_not_listed_and_cannot_be_staged() {
    let repo = Repo::new("ignored");
    repo.write(".gitignore", "secret.txt\n");
    repo.write("secret.txt", "shh\n");
    let status = read_status(&repo.root).unwrap();
    assert!(status
        .entries
        .iter()
        .all(|entry| entry.path != "secret.txt"));
    assert!(stage(&repo.root, &["secret.txt".to_owned()]).is_err());
}

#[test]
fn binary_diff_carries_no_lines() {
    let repo = Repo::new("binary");
    repo.write_bytes("blob.bin", &[0, 1, 2, 0, 255, 0, 3]);
    let shown = diff(&repo.root, "blob.bin", false).unwrap();
    assert!(shown.binary);
    assert!(shown.lines.iter().all(|line| line.kind == "meta"));
}

#[test]
fn diff_and_status_caps_report_truncation() {
    let repo = Repo::new("caps");
    let mut many = String::new();
    for n in 0..500 {
        use std::fmt::Write as _;
        let _ = writeln!(many, "line {n}");
    }
    repo.write("many.txt", &many);
    let shown = diff_with_limits(&repo.root, "many.txt", false, 20, 1024).unwrap();
    assert!(shown.truncated);
    assert!(shown.lines.len() <= 20);
    let bytes: usize = shown.lines.iter().map(|line| line.text.len()).sum();
    assert!(bytes <= 1024);

    for n in 0..10 {
        repo.write(&format!("f{n}.txt"), "x\n");
    }
    let status = status_with_limit(&repo.root, 3).unwrap();
    assert!(status.truncated);
    assert_eq!(status.entries.len(), 3);
    assert_eq!(status.untracked_total, 11);
}

#[test]
fn long_diff_lines_are_shortened_visibly() {
    let repo = Repo::new("long-line");
    repo.write("min.txt", &format!("{}\n", "x".repeat(5000)));
    let shown = diff(&repo.root, "min.txt", false).unwrap();
    assert!(shown.truncated);
    assert!(shown
        .lines
        .iter()
        .all(|line| line.text.chars().count() <= 1004));
}

#[test]
fn commit_without_identity_says_what_to_set() {
    let temp_guard_26 = tempfile::tempdir().unwrap();
    let root = temp_guard_26.path().to_path_buf();
    let repository = git2::Repository::init(&root).unwrap();
    /* Isolate from any global identity on the test machine. */
    let mut config = repository.config().unwrap();
    config.set_str("user.useConfigOnly", "true").unwrap();
    drop(config);
    drop(repository);
    std::fs::write(root.join("a.txt"), "x\n").unwrap();
    stage(&root, &["a.txt".to_owned()]).unwrap();
    /* A machine with a global identity still commits; only the
     * refusal wording is asserted when it refuses. */
    if let Err(error) = commit(&root, "first") {
        assert!(error.contains("user.name"), "{error}");
    }
}

#[test]
fn operation_in_progress_blocks_commit() {
    let repo = Repo::new("merge");
    repo.write("a.txt", "base\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("base");
    let repository = git2::Repository::open(&repo.root).unwrap();
    let branch = repository.head().unwrap().shorthand().unwrap().to_owned();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("side", &base, false).unwrap();
    drop(base);
    drop(repository);

    repo.write("a.txt", "main\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("main work");

    /* A cherry-pick marker blocks committing outright. */
    let git_dir = repo.root.join(".git");
    let head_id = std::fs::read_to_string(git_dir.join("HEAD")).unwrap();
    std::fs::write(git_dir.join("CHERRY_PICK_HEAD"), "0".repeat(40)).unwrap();
    repo.write("b.txt", "x\n");
    repo.stage(&["b.txt"]);
    let refused = commit(&repo.root, "during cherry-pick");
    assert!(refused.is_err(), "{head_id}");
    std::fs::remove_file(git_dir.join("CHERRY_PICK_HEAD")).unwrap();
    unstage(&repo.root, &["b.txt".to_owned()]).unwrap();
    std::fs::remove_file(repo.root.join("b.txt")).unwrap();
    let _ = branch;
}

/* Linux only: APFS rejects non-UTF-8 names outright, so
 * the fixture cannot be created on macOS. */
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_filename_is_flagged_lossy() {
    use std::os::unix::ffi::OsStrExt;
    let repo = Repo::new("lossy");
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff.txt");
    std::fs::write(repo.root.join(name), "x\n").unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.untracked_total, 1);
    assert!(status.entries[0].lossy_path);
}

#[test]
fn status_from_a_subfolder_uses_repository_paths() {
    let repo = Repo::new("subfolder");
    repo.write("src/main.txt", "x\n");
    let status = read_status(&repo.root.join("src")).unwrap();
    assert_eq!(status.state, "ok");
    assert_eq!(
        Repo::entry(&status, "src/main.txt").unstaged,
        Some("untracked")
    );
    /* Staging by repository-relative path works from there too,
     * because the panel always sends repository paths. */
    stage(&repo.root.join("src"), &["src/main.txt".to_owned()]).unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.staged_total, 1);
}

#[test]
fn detached_head_reports_short_id() {
    let repo = Repo::new("detached");
    repo.write("a.txt", "x\n");
    repo.stage(&["a.txt"]);
    let made = commit(&repo.root, "first").unwrap();
    let repository = git2::Repository::open(&repo.root).unwrap();
    repository
        .set_head_detached(git2::Oid::from_str(&made.id).unwrap())
        .unwrap();
    drop(repository);
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.branch, None);
    assert_eq!(status.detached.as_deref(), Some(made.short_id.as_str()));
}

#[test]
fn merge_commit_has_both_parents_and_clears_state() {
    let repo = Repo::new("merge-commit");
    repo.write("a.txt", "base\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("base");
    let repository = git2::Repository::open(&repo.root).unwrap();
    let main_branch = repository.head().unwrap().shorthand().unwrap().to_owned();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("side", &base, false).unwrap();
    drop(base);
    drop(repository);

    repo.write("main.txt", "main\n");
    repo.stage(&["main.txt"]);
    repo.commit_all("main work");

    /* Side branch adds its own file, then back to main. */
    let checkout = |branch: &str| {
        let repository = git2::Repository::open(&repo.root).unwrap();
        repository
            .set_head(&format!("refs/heads/{branch}"))
            .unwrap();
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
    };
    checkout("side");
    repo.write("side.txt", "side\n");
    repo.stage(&["side.txt"]);
    repo.commit_all("side work");
    checkout(&main_branch);

    let repository = git2::Repository::open(&repo.root).unwrap();
    let side = repository
        .find_branch("side", git2::BranchType::Local)
        .unwrap()
        .into_reference();
    let annotated = repository.reference_to_annotated_commit(&side).unwrap();
    repository.merge(&[&annotated], None, None).unwrap();
    assert_eq!(repository.state(), git2::RepositoryState::Merge);
    drop(annotated);
    drop(side);
    drop(repository);

    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.operation, Some("merge"));
    let made = commit(&repo.root, "merge side").unwrap();
    let repository = git2::Repository::open(&repo.root).unwrap();
    assert_eq!(repository.state(), git2::RepositoryState::Clean);
    let merge_commit = repository
        .find_commit(git2::Oid::from_str(&made.id).unwrap())
        .unwrap();
    assert_eq!(merge_commit.parent_count(), 2);
    drop(merge_commit);
    drop(repository);
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.entries.len(), 0);
}

#[test]
fn conflicted_file_blocks_commit_until_resolved_and_staged() {
    let repo = Repo::new("conflict");
    repo.write("a.txt", "base\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("base");
    let repository = git2::Repository::open(&repo.root).unwrap();
    let main_branch = repository.head().unwrap().shorthand().unwrap().to_owned();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("side", &base, false).unwrap();
    drop(base);
    drop(repository);

    repo.write("a.txt", "main\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("main work");
    let checkout = |branch: &str| {
        let repository = git2::Repository::open(&repo.root).unwrap();
        repository
            .set_head(&format!("refs/heads/{branch}"))
            .unwrap();
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
    };
    checkout("side");
    repo.write("a.txt", "side\n");
    repo.stage(&["a.txt"]);
    repo.commit_all("side work");
    checkout(&main_branch);

    let repository = git2::Repository::open(&repo.root).unwrap();
    let side = repository
        .find_branch("side", git2::BranchType::Local)
        .unwrap()
        .into_reference();
    let annotated = repository.reference_to_annotated_commit(&side).unwrap();
    repository.merge(&[&annotated], None, None).unwrap();
    drop(annotated);
    drop(side);
    drop(repository);

    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.conflicted_total, 1);
    assert_eq!(Repo::entry(&status, "a.txt").unstaged, Some("conflicted"));
    assert!(commit(&repo.root, "merge").is_err());
    /* Unstaging a conflicted path is refused, not destructive. */
    assert!(unstage(&repo.root, &["a.txt".to_owned()]).is_err());

    repo.write("a.txt", "resolved\n");
    repo.stage(&["a.txt"]);
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.conflicted_total, 0);
    commit(&repo.root, "merge side").unwrap();
    let status = read_status(&repo.root).unwrap();
    assert_eq!(status.entries.len(), 0);
}

#[test]
fn path_validator_never_accepts_an_escape() {
    /* Deterministic fuzz over hostile segment soup: anything
     * accepted must rebuild to normal components only, with no
     * separator or drive tricks left in it. */
    let pieces = [
        "..",
        ".",
        ".git",
        ".GIT",
        "a",
        "b.txt",
        "",
        "\\",
        "C:",
        "sp ace",
        "[x]",
        "-rf",
        "ünï",
        "a\\b",
        "...",
        ".gitignore",
    ];
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..20_000 {
        let count = usize::try_from(next() % 4 + 1).unwrap();
        let path = (0..count)
            .map(|_| pieces[usize::try_from(next() % pieces.len() as u64).unwrap()])
            .collect::<Vec<_>>()
            .join("/");
        if let Ok(clean) = validate_relative_path(&path) {
            assert!(!path.contains('\\'), "{path}");
            assert!(!path.starts_with('/'), "{path}");
            for component in clean.components() {
                assert!(
                    matches!(component, std::path::Component::Normal(_)),
                    "{path} -> {clean:?}"
                );
            }
            assert!(
                !clean
                    .components()
                    .any(|c| c.as_os_str().eq_ignore_ascii_case(".git")),
                "{path}"
            );
        }
    }
}
