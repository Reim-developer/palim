use std::path::PathBuf;

use super::types::{MAX_COLS, MAX_ROWS, MAX_SHELL_ARGS, MAX_SHELL_TEXT_BYTES, MIN_COLS, MIN_ROWS};

/// Clamps a requested terminal size into the supported range.
/// Zero and oversized requests clamp instead of failing, so a
/// panel measured mid-layout never breaks the session.
#[must_use]
pub fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(MIN_COLS, MAX_COLS),
        rows.clamp(MIN_ROWS, MAX_ROWS),
    )
}

/// A resolved shell program, its arguments, and the short label
/// shown on the terminal tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSpec {
    pub program: String,
    pub args: Vec<String>,
    pub label: String,
}

/// Short tab label for a shell program: its file name without a
/// trailing `.exe`, so `/bin/zsh` and `powershell.exe` read as
/// `zsh` and `powershell`.
#[must_use]
pub fn shell_label(program: &str) -> String {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(program);
    let label = name.strip_suffix(".exe").unwrap_or(name);
    if label.is_empty() {
        "Terminal".to_owned()
    } else {
        label.to_owned()
    }
}

pub(super) fn validate_shell_text(what: &str, text: &str) -> Result<(), String> {
    if text.len() > MAX_SHELL_TEXT_BYTES {
        return Err(format!("terminal {what} is too long"));
    }
    if text.contains('\0') {
        return Err(format!("terminal {what} must not contain a null character"));
    }
    Ok(())
}

/// The default shell for a platform, from environment values.
/// `on_path` reports whether a bare program name resolves on
/// `PATH`; it is a parameter so the Windows order is testable on
/// any platform.
#[must_use]
pub fn default_shell(
    windows: bool,
    shell_env: Option<&str>,
    comspec_env: Option<&str>,
    on_path: impl Fn(&str) -> bool,
) -> ShellSpec {
    /* An environment value that no longer names an existing
     * program is stale, not a configuration: fall back instead
     * of failing every terminal until the environment is fixed.
     * A configured shell is explicit and never falls back. */
    let existing = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|program| !program.is_empty() && on_path(program))
            .map(str::to_owned)
    };
    let program = if windows {
        if on_path("pwsh.exe") {
            "pwsh.exe".to_owned()
        } else if on_path("powershell.exe") {
            "powershell.exe".to_owned()
        } else if let Some(comspec) = existing(comspec_env) {
            comspec
        } else {
            "cmd.exe".to_owned()
        }
    } else if let Some(shell) = existing(shell_env) {
        shell
    } else {
        "/bin/sh".to_owned()
    };
    let label = shell_label(&program);
    ShellSpec {
        program,
        args: Vec::new(),
        label,
    }
}

pub(super) fn on_path(program: &str) -> bool {
    let candidate = PathBuf::from(program);
    if candidate.is_absolute() || program.contains('/') || program.contains('\\') {
        return candidate.is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
}

/// Resolves the shell to run. A configured program (the
/// `terminal.shell` setting) runs exactly as written, with
/// exactly the configured arguments; surrounding whitespace is
/// an error, never trimmed away. An empty or absent program
/// selects the platform default and the configured arguments
/// still apply, so `terminal.args` alone can request a login
/// shell.
pub fn resolve_shell(
    configured_program: Option<&str>,
    configured_args: &[String],
) -> Result<ShellSpec, String> {
    if configured_args.len() > MAX_SHELL_ARGS {
        return Err(format!(
            "terminal shell takes at most {MAX_SHELL_ARGS} arguments"
        ));
    }
    for arg in configured_args {
        validate_shell_text("shell argument", arg)?;
    }
    let configured = configured_program.filter(|program| !program.is_empty());
    let mut spec = match configured {
        Some(program) => {
            validate_shell_text("shell", program)?;
            if program.trim() != program {
                return Err(
                    "terminal shell must not have leading or trailing whitespace".to_owned(),
                );
            }
            ShellSpec {
                program: program.to_owned(),
                args: Vec::new(),
                label: shell_label(program),
            }
        }
        None => default_shell(
            cfg!(windows),
            std::env::var("SHELL").ok().as_deref(),
            std::env::var("COMSPEC").ok().as_deref(),
            on_path,
        ),
    };
    spec.args = configured_args.to_vec();
    Ok(spec)
}

/// Resolves the working directory for a new session. An explicit
/// directory must exist; without one the session starts in the
/// home directory, or the process directory when there is no
/// usable home.
pub fn resolve_cwd(
    requested: Option<&str>,
    home: Option<PathBuf>,
    current: PathBuf,
) -> Result<PathBuf, String> {
    if let Some(requested) = requested.filter(|path| !path.is_empty()) {
        let path = PathBuf::from(requested);
        if !path.is_dir() {
            return Err(format!("terminal folder does not exist: {requested}"));
        }
        return Ok(path);
    }
    if let Some(home) = home.filter(|path| path.is_dir()) {
        return Ok(home);
    }
    Ok(current)
}

pub(super) fn home_directory() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}
