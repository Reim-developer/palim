use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::lsp;
use crate::state::{lock, summaries, DocumentSummary, EditorState};

#[tauri::command]
pub async fn pick_open_file(app: AppHandle) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog().file().pick_file(move |path| {
        let _ = sender.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "file dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/// Native save-file dialog with a suggested file name.
#[tauri::command]
pub async fn pick_save_file(app: AppHandle, default_name: &str) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name(default_name)
        .save_file(move |path| {
            let _ = sender.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "file dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/// One entry in a directory listing.
#[derive(Serialize)]
pub struct DirectoryEntryDto {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub is_symlink: bool,
}

/// One directory level for the file tree. Directories expand
/// lazily: listing never walks children, and a level past the cap
/// reports `truncated` instead of silently omitting entries.
#[derive(Serialize)]
pub struct DirectoryListingDto {
    pub path: String,
    pub name: String,
    pub entries: Vec<DirectoryEntryDto>,
    pub truncated: bool,
}

/// Entries returned per directory level.
const DIRECTORY_LIMIT: usize = 2000;

pub fn list_directory_at(path: &Path, limit: usize) -> Result<DirectoryListingDto, String> {
    if !path.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    let mut entries = Vec::new();
    let mut skipped = false;
    for entry in std::fs::read_dir(path).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let entry_path = entry.path();
        let name = entry.file_name();
        /* Journal artifacts are Palim's own state, not user
         * files; non-UTF-8 names cannot be addressed honestly
         * through the string path contract, so they are omitted
         * and the listing reports itself truncated. */
        if name.to_string_lossy().ends_with(".palim-journal") {
            continue;
        }
        let Some(name) = name.to_str().map(str::to_owned) else {
            skipped = true;
            continue;
        };
        let is_symlink = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        entries.push(DirectoryEntryDto {
            name,
            is_directory: entry_path.is_dir(),
            is_symlink,
            path: entry_path.display().to_string(),
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_directory
            .cmp(&left.is_directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    let truncated = skipped || entries.len() > limit;
    entries.truncate(limit);
    Ok(DirectoryListingDto {
        name: path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        path: path.display().to_string(),
        entries,
        truncated,
    })
}

/// Lists one directory level for file-tree expansion.
#[tauri::command]
pub fn list_directory(path: &str) -> Result<DirectoryListingDto, String> {
    list_directory_at(Path::new(path), DIRECTORY_LIMIT)
}

/// Native open-directory dialog. Returns the chosen path, or
/// `None` when the user cancels.
#[tauri::command]
pub async fn pick_open_directory(app: AppHandle) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog().file().pick_folder(move |path| {
        let _ = sender.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "directory dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/* ---- Files panel operations ----
 * Create, rename, move, copy, trash, reveal, and tab reorder.
 * Recursive copy/move goes through fs_extra, filesystem errors
 * through fs_err, deletion through the trash crate (never a
 * permanent delete), and reveal through tauri-plugin-opener.
 * Open documents under a moved path follow it, journal included,
 * so unsaved edits stay recoverable under the new name. */

pub fn validate_entry_name(name: &str, allow_segments: bool) -> Result<Vec<String>, String> {
    let segments: Vec<String> = name
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    if segments.is_empty()
        || segments
            .iter()
            .any(|segment| segment == "." || segment == "..")
        || (!allow_segments && segments.len() != 1)
    {
        return Err(format!("\"{name}\" is not a valid file name"));
    }
    Ok(segments)
}

pub fn journal_beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".palim-journal");
    path.with_file_name(name)
}

pub fn unique_copy_target(target: &Path) -> PathBuf {
    if !target.exists() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name.as_ref(), ""),
    };
    for n in 1.. {
        let suffix = if n == 1 {
            " copy".to_owned()
        } else {
            format!(" copy {n}")
        };
        let candidate = parent.join(format!("{stem}{suffix}{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

pub fn remove_journals_under(root: &Path) {
    let Ok(entries) = fs_err::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_journals_under(&path);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".palim-journal"))
        {
            let _ = fs_err::remove_file(&path);
        }
    }
}

pub fn copy_entry(source: &Path, target: &Path) -> Result<(), String> {
    if source.is_dir() {
        fs_err::create_dir_all(target).map_err(|error| error.to_string())?;
        let options = fs_extra::dir::CopyOptions::new().content_only(true);
        fs_extra::dir::copy(source, target, &options).map_err(|error| error.to_string())?;
        /* Journals are recovery state, not content: a copy
         * starts clean. */
        remove_journals_under(target);
    } else {
        fs_err::copy(source, target).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn move_entry(source: &Path, target: &Path) -> Result<(), String> {
    if fs_err::rename(source, target).is_ok() {
        return Ok(());
    }
    /* Cross-device or locked: copy, then remove. */
    copy_entry(source, target)?;
    fs_extra::remove_items(&[source]).map_err(|error| error.to_string())
}

/// Rebinds every open document under `source` to its path under
/// `target`, closing the old LSP documents and opening the new.
pub fn rebind_open_documents(
    state: &State<'_, EditorState>,
    source: &Path,
    target: &Path,
) -> Result<(), String> {
    let mut snapshots = Vec::new();
    {
        let mut documents = lock(state)?;
        for open in documents.by_id.values_mut() {
            let Some(old) = open.path().map(Path::to_path_buf) else {
                continue;
            };
            let Ok(rest) = old.strip_prefix(source) else {
                continue;
            };
            let new = target.join(rest);
            state.lsp.closed(&old);
            if let Some(image) = &mut open.image {
                image.path.clone_from(&new);
            } else {
                open.document
                    .rebind_path(&new)
                    .map_err(|error| error.to_string())?;
                if let Ok(text) = open.document.table().text() {
                    snapshots.push(lsp::Snapshot { path: new, text });
                }
            }
        }
    }
    for snapshot in &snapshots {
        let _ = state.lsp.sync(snapshot);
    }
    Ok(())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn create_entry(parent: String, name: String, is_directory: bool) -> Result<String, String> {
    let segments = validate_entry_name(&name, true)?;
    let mut target = PathBuf::from(&parent);
    for segment in &segments {
        target.push(segment);
    }
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    if let Some(dir) = target.parent() {
        fs_err::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    if is_directory {
        fs_err::create_dir_all(&target).map_err(|error| error.to_string())?;
    } else {
        fs_err::File::create_new(&target).map_err(|error| error.to_string())?;
    }
    Ok(target.display().to_string())
}

pub fn transfer(
    state: &State<'_, EditorState>,
    source: &Path,
    target: &Path,
    copy: bool,
) -> Result<String, String> {
    if !source.exists() {
        return Err(format!("{} does not exist", source.display()));
    }
    if source.is_dir() && target.starts_with(source) {
        return Err("a folder cannot be moved into itself".to_owned());
    }
    if target == source && !copy {
        return Ok(target.display().to_string());
    }
    let target = if target.exists() {
        if !copy {
            return Err(format!("{} already exists", target.display()));
        }
        unique_copy_target(target)
    } else {
        target.to_path_buf()
    };
    if copy {
        copy_entry(source, &target)?;
    } else {
        let was_file = source.is_file();
        move_entry(source, &target)?;
        if was_file {
            /* The journal beside the file moves with it; a stale
             * journal at the target belongs to another document. */
            let old_journal = journal_beside(source);
            let new_journal = journal_beside(&target);
            if old_journal.exists() {
                let _ = fs_err::remove_file(&new_journal);
                let _ = fs_err::rename(&old_journal, &new_journal);
            }
        }
        rebind_open_documents(state, source, &target)?;
    }
    Ok(target.display().to_string())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn rename_entry(
    state: State<'_, EditorState>,
    path: String,
    new_name: String,
) -> Result<String, String> {
    let segments = validate_entry_name(&new_name, false)?;
    let source = PathBuf::from(&path);
    let target = source
        .parent()
        .ok_or("path has no parent directory")?
        .join(&segments[0]);
    transfer(&state, &source, &target, false)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn transfer_entry(
    state: State<'_, EditorState>,
    path: String,
    destination_directory: String,
    copy: bool,
) -> Result<String, String> {
    let source = PathBuf::from(&path);
    let name = source.file_name().ok_or("path has no file name")?;
    let target = PathBuf::from(&destination_directory).join(name);
    transfer(&state, &source, &target, copy)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn delete_entries(state: State<'_, EditorState>, paths: Vec<String>) -> Result<(), String> {
    let targets: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let mut closed_paths = Vec::new();
    {
        let mut documents = lock(&state)?;
        let doomed: Vec<u64> = documents
            .order
            .iter()
            .copied()
            .filter(|id| {
                documents
                    .by_id
                    .get(id)
                    .and_then(|open| open.path())
                    .is_some_and(|path| targets.iter().any(|target| path.starts_with(target)))
            })
            .collect();
        for id in doomed {
            if let Some(open) = documents.by_id.get_mut(&id) {
                if let Some(path) = open.path().map(Path::to_path_buf) {
                    closed_paths.push(path);
                }
                if open.image.is_none() {
                    let _ = open.document.discard_journal();
                }
            }
            documents.by_id.remove(&id);
            documents.order.retain(|open_id| *open_id != id);
        }
    }
    for path in &closed_paths {
        state.lsp.closed(path);
    }
    let mut trash_paths: Vec<PathBuf> = targets
        .iter()
        .filter(|path| path.exists())
        .cloned()
        .collect();
    for target in &targets {
        let journal = journal_beside(target);
        if journal.exists() {
            trash_paths.push(journal);
        }
    }
    if !trash_paths.is_empty() {
        trash::delete_all(&trash_paths).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn reveal_entry(path: String, app: AppHandle) -> Result<(), String> {
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn reorder_documents(
    state: State<'_, EditorState>,
    ids: Vec<u64>,
) -> Result<Vec<DocumentSummary>, String> {
    let result = {
        let mut documents = lock(&state)?;
        documents.order.sort_by_key(|id| {
            ids.iter()
                .position(|known| known == id)
                .unwrap_or(usize::MAX)
        });
        let summaries = summaries(&documents);
        drop(documents);
        summaries
    };
    Ok(result)
}
