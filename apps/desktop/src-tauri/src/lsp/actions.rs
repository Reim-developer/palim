use serde_json::Value;

use super::edit::{bounded_opaque, normalize_workspace_edit};
use super::normalize::cap_display;
use super::types::{LspCodeAction, LspCommand};
use super::CODE_ACTION_LIMIT;

/// One `Command` object, when it is runnable: a non-empty
/// command id and bounded arguments.
fn normalize_command(value: Option<&Value>) -> Option<LspCommand> {
    let value = value?;
    let command = value.get("command")?.as_str()?;
    if command.is_empty() || command.chars().count() > 200 {
        return None;
    }
    let arguments = value.get("arguments");
    if arguments.is_some_and(|arguments| !arguments.is_null())
        && bounded_opaque(arguments).is_none()
    {
        return None;
    }
    Some(LspCommand {
        title: cap_display(
            value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            200,
        ),
        command: command.to_owned(),
        arguments: bounded_opaque(arguments),
    })
}

/// One code action, literal or bare command. An action whose
/// edit Palim cannot apply stays listed with the reason, so
/// the user sees the server offered it and why it is off.
fn normalize_code_action(value: &Value) -> Option<LspCodeAction> {
    /* A bare Command has `command` and `title` but no `kind`
     * or `edit`; it is an action that only executes. */
    if value.get("edit").is_none() && value.get("kind").is_none() {
        if let Some(command) = normalize_command(Some(value)) {
            return Some(LspCodeAction {
                title: if command.title.is_empty() {
                    command.command.clone()
                } else {
                    command.title.clone()
                },
                kind: None,
                is_preferred: false,
                edit: None,
                command: Some(command),
                data: None,
                disabled_reason: None,
            });
        }
        /* A bare command Palim cannot run (empty id, oversized
         * arguments) stays listed, disabled with the reason,
         * instead of vanishing from the list. */
        if value.get("command").is_some_and(Value::is_string) {
            let title = value
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("Untitled action");
            return Some(LspCodeAction {
                title: cap_display(title, 500),
                kind: None,
                is_preferred: false,
                edit: None,
                command: None,
                data: None,
                disabled_reason: Some(
                    "action command is malformed or too large to carry".to_owned(),
                ),
            });
        }
    }
    let title = value.get("title")?.as_str()?;
    if title.trim().is_empty() {
        return None;
    }
    let disabled_reason = value
        .get("disabled")
        .and_then(|disabled| disabled.get("reason"))
        .and_then(Value::as_str)
        .map(|reason| cap_display(reason, 500));
    let (edit, edit_error) = match value.get("edit") {
        Some(raw) if !raw.is_null() => match normalize_workspace_edit(raw) {
            Ok(edit) => (Some(edit), None),
            Err(reason) => (None, Some(reason)),
        },
        _ => (None, None),
    };
    let command = normalize_command(value.get("command"));
    /* A command the server sent but Palim cannot carry is a
     * broken half of the action, exactly like an unappliable
     * edit: running only the other half would do something
     * the server never offered on its own. Either broken
     * half disables the whole action, with the reason. */
    let command_error = (command.is_none()
        && value
            .get("command")
            .is_some_and(|command| !command.is_null()))
    .then(|| "action command is malformed or too large to carry".to_owned());
    let data = bounded_opaque(value.get("data"));
    let disabled_reason = disabled_reason
        .or(edit_error)
        .or(command_error)
        .or_else(|| {
            if edit.is_some() || command.is_some() || data.is_some() {
                None
            } else if value.get("data").is_some_and(|data| !data.is_null()) {
                Some("action payload is too large to carry".to_owned())
            } else {
                Some("server gave no edit or command for this action".to_owned())
            }
        });
    Some(LspCodeAction {
        title: cap_display(title, 500),
        kind: value
            .get("kind")
            .and_then(Value::as_str)
            .map(|kind| cap_display(kind, 100)),
        is_preferred: value
            .get("isPreferred")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        edit,
        command,
        data,
        disabled_reason,
    })
}

/// The code-action list, capped. Preferred actions keep the
/// server's order; the UI marks them, it does not re-rank.
pub(super) fn normalize_code_actions(result: &Value) -> Vec<LspCodeAction> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(CODE_ACTION_LIMIT)
        .filter_map(normalize_code_action)
        .collect()
}

/// A resolved action from `codeAction/resolve`. The server
/// returns the whole action again; normalization is the
/// same, so a hostile resolve cannot smuggle a bigger edit.
pub(super) fn normalize_resolved_action(result: &Value) -> Option<LspCodeAction> {
    normalize_code_action(result)
}
