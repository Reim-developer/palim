//! Branch, stash, and remote tests against real repositories,
//! including a local bare remote for fetch and push.

use super::tests::Repo;
use super::{
    branches, create_branch, delete_branch, fetch, push, remotes, stash_drop, stash_list,
    stash_pop, stash_push, status, switch_branch, GitCredentials,
};

fn committed(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write("note.txt", "one\n");
    repo.stage(&["note.txt"]);
    repo.commit_all("first");
    repo
}

#[test]
fn branch_create_switch_delete_round_trip() {
    let repo = committed("branch-round-trip");
    let created = create_branch(&repo.root, "feature", false).unwrap();
    assert!(!created.current);
    let listing = branches(&repo.root).unwrap();
    assert_eq!(listing.branches.len(), 2);
    assert!(listing.branches.iter().any(|b| b.current));
    assert!(create_branch(&repo.root, "feature", false).is_err());
    assert!(create_branch(&repo.root, "bad..name", false).is_err());
    assert!(create_branch(&repo.root, "-dash", false).is_err());

    switch_branch(&repo.root, "feature").unwrap();
    repo.write("note.txt", "feature\n");
    repo.stage(&["note.txt"]);
    repo.commit_all("feature change");
    let current = branches(&repo.root)
        .unwrap()
        .branches
        .into_iter()
        .find(|b| b.current)
        .unwrap();
    assert_eq!(current.name, "feature");
    assert!(delete_branch(&repo.root, "feature", true).is_err());

    let original = branches(&repo.root)
        .unwrap()
        .branches
        .into_iter()
        .find(|b| !b.current)
        .unwrap()
        .name;
    switch_branch(&repo.root, &original).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.root.join("note.txt")).unwrap(),
        "one\n"
    );
    /* Unmerged: refused without explicit confirmation,
     * deleted with it. */
    assert!(delete_branch(&repo.root, "feature", false).is_err());
    delete_branch(&repo.root, "feature", true).unwrap();
    assert_eq!(branches(&repo.root).unwrap().branches.len(), 1);
}

#[test]
fn switch_refuses_to_overwrite_dirty_changes() {
    let repo = committed("branch-dirty");
    create_branch(&repo.root, "other", false).unwrap();
    switch_branch(&repo.root, "other").unwrap();
    repo.write("note.txt", "other\n");
    repo.stage(&["note.txt"]);
    repo.commit_all("other change");
    let original = branches(&repo.root)
        .unwrap()
        .branches
        .into_iter()
        .find(|b| !b.current)
        .unwrap()
        .name;
    switch_branch(&repo.root, &original).unwrap();
    repo.write("note.txt", "dirty\n");
    assert!(switch_branch(&repo.root, "other").is_err());
    assert_eq!(
        std::fs::read_to_string(repo.root.join("note.txt")).unwrap(),
        "dirty\n"
    );
}

#[test]
fn stash_push_list_pop_and_drop() {
    let repo = committed("stash-round-trip");
    assert!(stash_push(&repo.root, "nothing", false, false).is_err());
    repo.write("note.txt", "changed\n");
    repo.write("scratch.txt", "untracked\n");
    let entry = stash_push(&repo.root, "work in progress", true, false).unwrap();
    assert_eq!(entry.index, 0);
    assert_eq!(status(&repo.root).unwrap().entries.len(), 0);
    let listed = stash_list(&repo.root).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].message.contains("work in progress"));

    /* A stale id refuses instead of acting on the entry
     * that moved into the index. */
    assert!(stash_pop(&repo.root, 0, "0000000000000000000000000000000000000000").is_err());
    stash_pop(&repo.root, 0, &listed[0].id).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.root.join("note.txt")).unwrap(),
        "changed\n"
    );
    assert!(repo.root.join("scratch.txt").exists());
    assert!(stash_list(&repo.root).unwrap().is_empty());

    let again = stash_push(&repo.root, "again", true, false).unwrap();
    assert!(stash_drop(&repo.root, 0, &listed[0].id).is_err());
    stash_drop(&repo.root, 0, &again.id).unwrap();
    assert!(stash_list(&repo.root).unwrap().is_empty());
    assert!(stash_pop(&repo.root, 0, &again.id).is_err());
}

#[test]
fn fetch_and_push_against_a_local_bare_remote() {
    let repo = committed("remote-round-trip");
    let bare = repo.root.with_file_name(format!(
        "{}-bare.git",
        repo.root.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&bare);
    git2::Repository::init_bare(&bare).unwrap();
    {
        let repository = git2::Repository::open(&repo.root).unwrap();
        repository.remote("origin", bare.to_str().unwrap()).unwrap();
    }
    let listed = remotes(&repo.root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "origin");

    let branch = branches(&repo.root)
        .unwrap()
        .branches
        .into_iter()
        .find(|b| b.current)
        .unwrap()
        .name;
    let pushed = push(&repo.root, "origin", None, true, &GitCredentials::None).unwrap();
    assert_eq!(pushed.branch.as_deref(), Some(branch.as_str()));
    let upstream = branches(&repo.root)
        .unwrap()
        .branches
        .into_iter()
        .find(|b| b.current)
        .unwrap()
        .upstream;
    assert_eq!(
        upstream.as_deref(),
        Some(format!("origin/{branch}").as_str())
    );

    /* A second clone fetches what was pushed. */
    let clone_root = repo.root.with_file_name(format!(
        "{}-clone",
        repo.root.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&clone_root);
    git2::Repository::clone(bare.to_str().unwrap(), &clone_root).unwrap();
    repo.write("note.txt", "two\n");
    repo.stage(&["note.txt"]);
    repo.commit_all("second");
    push(&repo.root, "origin", None, false, &GitCredentials::None).unwrap();
    fetch(&clone_root, "origin", false, &GitCredentials::None).unwrap();
    let remote_branches = branches(&clone_root).unwrap();
    assert!(remote_branches
        .branches
        .iter()
        .any(|b| b.remote && b.name == format!("origin/{branch}")));
    assert!(fetch(&clone_root, "missing", false, &GitCredentials::None).is_err());
    let _ = std::fs::remove_dir_all(&bare);
    let _ = std::fs::remove_dir_all(&clone_root);
}

#[test]
fn remotes_list_a_long_multibyte_url_without_panicking() {
    /* The URL cap is 4096 bytes; a multibyte character
     * straddling it used to panic the listing. Both the
     * fetch and the push URL go through the cap. */
    let repo = committed("remote-multibyte-url");
    let prefix = "https://example.com/";
    let pad = 4096 - 1 - prefix.len();
    let url = format!("{prefix}{}\u{e9}{}", "a".repeat(pad), "b".repeat(64));
    assert!(!url.is_char_boundary(4096));
    {
        let repository = git2::Repository::open(&repo.root).unwrap();
        repository.remote("origin", &url).unwrap();
        let mut config = repository.config().unwrap();
        config.set_str("remote.origin.pushurl", &url).unwrap();
    }
    let listed = remotes(&repo.root).unwrap();
    assert_eq!(listed.len(), 1);
    let expected = format!("{prefix}{}...", "a".repeat(pad));
    assert_eq!(listed[0].url, expected);
    assert_eq!(listed[0].push_url.as_deref(), Some(expected.as_str()));
}
