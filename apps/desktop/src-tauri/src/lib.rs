#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Palim desktop shell: Tauri commands over `palim-core`.
//!
//! The frontend renders a virtualized window of lines and sends edits
//! as (line, column) operations against a document id; every open
//! document, its journal, and its undo history live here in Rust, so
//! the GUI never holds a whole file. Opening a path that is already
//! open activates the existing document instead of opening a second
//! copy, which would fight over the same journal.

mod commands;
mod git;
mod lsp;
mod state;
mod terminal;
mod webview;

use state::EditorState;
use tauri::Manager;
use webview::{evict_network_process, trim_webview};

#[cfg(target_os = "linux")]
fn default_linux_env() {
    for key in ["JSC_useDFGJIT", "JSC_useFTLJIT"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "false");
        }
    }
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::missing_const_for_fn)]
fn default_linux_env() {}

/// Every interface command, registered in one list.
#[allow(clippy::too_many_lines)] // A registry list, not logic.
fn command_handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::documents::open_document,
        commands::documents::new_document,
        commands::documents::activate_document,
        commands::documents::list_documents,
        commands::documents::close_document,
        commands::documents::get_lines,
        commands::documents::get_image_data,
        commands::documents::insert_text,
        commands::documents::delete_range,
        commands::documents::undo,
        commands::documents::redo,
        commands::documents::save,
        commands::documents::save_as,
        commands::search::find,
        commands::search::set_encoding,
        commands::search::set_line_ending,
        commands::search::replace_all,
        commands::search::set_filter,
        commands::search::get_filtered_lines,
        commands::search::row_of_line,
        commands::search::poll_tail,
        commands::search::search_folder,
        commands::files::pick_open_file,
        commands::files::pick_save_file,
        commands::files::pick_open_directory,
        commands::files::list_directory,
        commands::files::create_entry,
        commands::files::rename_entry,
        commands::files::transfer_entry,
        commands::files::delete_entries,
        commands::files::reveal_entry,
        commands::files::reorder_documents,
        commands::settings::load_settings,
        commands::settings::write_settings,
        commands::settings::ensure_settings,
        commands::lsp::lsp_status,
        commands::lsp::lsp_diagnostics,
        commands::lsp::lsp_completion,
        commands::lsp::lsp_hover,
        commands::lsp::lsp_definition,
        commands::lsp::lsp_prepare_rename,
        commands::lsp::lsp_rename,
        commands::lsp::lsp_references,
        commands::lsp::lsp_code_actions,
        commands::lsp::lsp_resolve_code_action,
        commands::lsp::lsp_execute_command,
        commands::lsp::lsp_apply_edit,
        commands::lsp::lsp_signature_help,
        commands::terminal::terminal_spawn,
        commands::terminal::terminal_ack,
        commands::terminal::terminal_write,
        commands::terminal::terminal_resize,
        commands::terminal::terminal_close,
        commands::git::git_status,
        commands::git::git_diff,
        commands::git::git_stage,
        commands::git::git_unstage,
        commands::git::git_commit,
        commands::git::git_branches,
        commands::git::git_create_branch,
        commands::git::git_switch_branch,
        commands::git::git_delete_branch,
        commands::git::git_stash_list,
        commands::git::git_stash_push,
        commands::git::git_stash_pop,
        commands::git::git_stash_drop,
        commands::git::git_remotes,
        commands::git::git_fetch,
        commands::git::git_push,
        commands::database::db_open,
        commands::database::db_schema,
        commands::database::db_columns,
        commands::database::db_table_page,
        commands::database::db_query,
        commands::database::db_close,
        commands::database::db_open_writable,
        commands::database::db_connect_postgres,
        commands::database::db_execute,
        commands::database::db_begin,
        commands::database::db_commit,
        commands::database::db_rollback,
        commands::plugin::plugin_list,
        commands::plugin::plugin_call,
        commands::plugin::plugin_inspect,
        commands::plugin::plugin_install,
        commands::plugin::plugin_enable,
        commands::plugin::plugin_disable,
        commands::plugin::plugin_uninstall,
        commands::plugin::plugin_call_text,
        commands::image_edit::image_apply_plugin,
        commands::image_edit::image_save_edit,
        commands::image_edit::image_discard_edit,
        commands::review::merge::merge_start,
        commands::review::merge::merge_apply,
        commands::review::merge::merge_discard,
        commands::review::agent::agent_propose,
        commands::review::agent::agent_apply,
        commands::review::agent::agent_discard,
        commands::review::agent::agent_rollback,
        commands::review::agent::agent_discard_applied,
        commands::review::review_list
    ]
}

/// Runs the Palim desktop application.
///
/// # Panics
///
/// Panics if the Tauri runtime fails to start.
pub fn run() {
    // The frontend is editor chrome; heavy work runs in Rust and
    // WASM. JavaScriptCore's optimizing JIT tiers (DFG/FTL) cost
    // resident memory for no editor-visible gain, so default them
    // off on Linux unless the user already set them. Must happen
    // before the web process spawns to be inherited.
    default_linux_env();
    tauri::Builder::default()
        .on_page_load(|_window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                evict_network_process();
            }
        })
        .setup(|app| {
            trim_webview(app);
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(EditorState::default())
        .manage(commands::database::DatabaseState::default())
        .manage(commands::plugin::PluginState::default())
        .manage(commands::image_edit::ImageEditState::default())
        .manage(commands::review::ReviewState::default())
        .invoke_handler(command_handler())
        .build(tauri::generate_context!())
        .expect("failed to build Palim")
        .run(|app_handle, event| {
            /* No shell or grandchild outlives the application. */
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                if let Some(state) = app_handle.try_state::<EditorState>() {
                    state.terminals.close_all_for_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use palim_core::Document;

    use crate::commands::files::list_directory_at;
    use crate::state::*;
    #[cfg(target_os = "linux")]
    use crate::webview::stat_parent_pid;

    fn temp_file(_name: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
        let guard = tempfile::tempdir().unwrap();
        let directory = guard.path().to_path_buf();
        let path = directory.join("note.txt");
        std::fs::write(&path, text).unwrap();
        (guard, path)
    }

    #[test]
    fn documents_keep_tab_order_and_find_by_path() {
        let (_temp_guard_131, first) = temp_file("order-first", "one");
        let (_temp_guard_132, second) = temp_file("order-second", "two");
        let mut documents = Documents::default();
        let first_id = documents.insert(Document::open(&first).unwrap(), None);
        let untitled_id = documents.insert(Document::untitled(), Some("Untitled-1".to_owned()));
        let second_id = documents.insert(Document::open(&second).unwrap(), None);
        assert_eq!(documents.order, vec![first_id, untitled_id, second_id]);
        assert_eq!(documents.id_for_path(&first), Some(first_id));
        assert_eq!(documents.id_for_path(&second), Some(second_id));
        let names: Vec<String> = summaries(&documents)
            .into_iter()
            .map(|summary| summary.name)
            .collect();
        assert_eq!(names, vec!["note.txt", "Untitled-1", "note.txt"]);
        assert!(documents.get_mut(999).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_parent_pid_parses_past_comm() {
        assert_eq!(
            stat_parent_pid("123 (WebKitNetworkPr) S 45 123 123 0 -1"),
            Some(45)
        );
        assert_eq!(stat_parent_pid("7 (a b) c) R 9 7 7 0 -1"), Some(9));
        assert_eq!(stat_parent_pid("garbage"), None);
    }

    #[test]
    fn directory_listing_is_one_level_directories_first() {
        let temp_guard_16 = tempfile::tempdir().unwrap();
        let root = temp_guard_16.path().to_path_buf();
        std::fs::create_dir_all(root.join("src").join("nested")).unwrap();
        std::fs::create_dir_all(root.join(".palim")).unwrap();
        std::fs::write(root.join("README.md"), "hi").unwrap();
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}").unwrap();

        let listing = list_directory_at(&root, 2000).unwrap();
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec![".palim", "src", "README.md"]);
        assert!(listing.entries[1].is_directory);
        assert!(!listing.truncated);

        let capped = list_directory_at(&root, 2).unwrap();
        assert_eq!(capped.entries.len(), 2);
        assert!(capped.truncated);
        assert!(list_directory_at(&root.join("README.md"), 2000).is_err());
    }

    #[test]
    fn image_documents_are_read_only_views() {
        assert_eq!(
            image_mime_for_path(Path::new("photo.WEBP")),
            Some("image/webp")
        );
        assert_eq!(
            image_mime_for_path(Path::new("photo.avif")),
            Some("image/avif")
        );
        assert_eq!(image_mime_for_path(Path::new("logo.svg")), None);
        assert_eq!(image_mime_for_path(Path::new("notes.md")), None);

        let mut documents = Documents::default();
        let id = documents.insert_image(ImageDocument {
            path: PathBuf::from("/tmp/photo.png"),
            mime: "image/png",
            bytes: 1234,
        });
        assert_eq!(documents.id_for_path(Path::new("/tmp/photo.png")), Some(id));
        let open = documents.get_mut(id).unwrap();
        assert!(ensure_text(open).is_err());
        let summary = &summaries(&documents)[0];
        assert_eq!(summary.kind, "image");
        assert_eq!(summary.name, "photo.png");
        assert!(!summary.dirty);
        let stats = stats(id, documents.get_mut(id).unwrap());
        assert_eq!(stats.kind, "image");
        assert_eq!(stats.image_mime.as_deref(), Some("image/png"));
        assert_eq!(stats.bytes, 1234);
        assert_eq!(stats.lines, 0);
    }

    #[test]
    fn editing_one_document_leaves_the_other_alone() {
        let (_temp_guard_133, first) = temp_file("independent-first", "one");
        let (_temp_guard_134, second) = temp_file("independent-second", "two");
        let mut documents = Documents::default();
        let first_id = documents.insert(Document::open(&first).unwrap(), None);
        let second_id = documents.insert(Document::open(&second).unwrap(), None);
        documents
            .get_mut(first_id)
            .unwrap()
            .document
            .insert(3, "!")
            .unwrap();
        assert!(documents.get_mut(first_id).unwrap().document.is_dirty());
        assert!(!documents.get_mut(second_id).unwrap().document.is_dirty());
        assert_eq!(
            documents
                .get_mut(second_id)
                .unwrap()
                .document
                .table()
                .text()
                .unwrap(),
            "two"
        );
    }
}
