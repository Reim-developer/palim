use super::*;

#[test]
fn size_clamps_zero_and_huge_requests() {
    assert_eq!(clamp_size(0, 0), (MIN_COLS, MIN_ROWS));
    assert_eq!(clamp_size(u16::MAX, u16::MAX), (MAX_COLS, MAX_ROWS));
    assert_eq!(clamp_size(80, 24), (80, 24));
}

#[test]
fn shell_label_strips_directories_and_exe() {
    assert_eq!(shell_label("/bin/zsh"), "zsh");
    assert_eq!(shell_label("C:\\Windows\\powershell.exe"), "powershell");
    assert_eq!(shell_label("fish"), "fish");
    assert_eq!(shell_label(""), "Terminal");
}

#[test]
fn default_shell_follows_platform_order() {
    let unix = default_shell(false, Some("/usr/bin/fish"), None, |name| {
        name == "/usr/bin/fish"
    });
    assert_eq!(unix.program, "/usr/bin/fish");
    let unix_fallback = default_shell(false, Some("  "), None, |_| false);
    assert_eq!(unix_fallback.program, "/bin/sh");
    /* A stale SHELL that no longer exists falls back. */
    let stale = default_shell(false, Some("/gone/fish"), None, |_| false);
    assert_eq!(stale.program, "/bin/sh");
    let windows = default_shell(true, None, Some("C:\\cmd.exe"), |name| {
        name == "powershell.exe"
    });
    assert_eq!(windows.program, "powershell.exe");
    let windows_comspec = default_shell(true, None, Some("C:\\cmd.exe"), |name| {
        name == "C:\\cmd.exe"
    });
    assert_eq!(windows_comspec.program, "C:\\cmd.exe");
    let stale_comspec = default_shell(true, None, Some("C:\\gone.exe"), |_| false);
    assert_eq!(stale_comspec.program, "cmd.exe");
    let windows_fallback = default_shell(true, None, None, |_| false);
    assert_eq!(windows_fallback.program, "cmd.exe");
}

#[test]
fn configured_shell_and_args_are_exact_and_validated() {
    let spec = resolve_shell(Some("/bin/bash"), &[" -l ".to_owned()]).unwrap();
    assert_eq!(spec.program, "/bin/bash");
    /* Arguments are exact, spaces included. */
    assert_eq!(spec.args, vec![" -l ".to_owned()]);
    /* The program is never trimmed silently. */
    assert!(resolve_shell(Some(" /bin/bash "), &[]).is_err());
    assert!(resolve_shell(Some("/bin/sh\0"), &[]).is_err());
    let many = vec!["x".to_owned(); MAX_SHELL_ARGS + 1];
    assert!(resolve_shell(Some("/bin/sh"), &many).is_err());
    let long = vec!["x".repeat(MAX_SHELL_TEXT_BYTES + 1)];
    assert!(resolve_shell(Some("/bin/sh"), &long).is_err());
}

#[test]
fn cwd_must_exist_when_explicit() {
    let missing = PathBuf::from("/palim-no-such-folder-xyz");
    assert!(resolve_cwd(Some("/palim-no-such-folder-xyz"), None, PathBuf::from(".")).is_err());
    assert!(!missing.is_dir());
    let home = std::env::temp_dir();
    assert_eq!(
        resolve_cwd(None, Some(home.clone()), PathBuf::from(".")).unwrap(),
        home
    );
    assert_eq!(
        resolve_cwd(Some(""), None, PathBuf::from("/tmp")).unwrap(),
        PathBuf::from("/tmp")
    );
    /* A whitespace folder name is exact, not trimmed away. */
    assert!(resolve_cwd(Some("  "), None, PathBuf::from("/tmp")).is_err());
}
