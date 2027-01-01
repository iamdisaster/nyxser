//! Android file picking. Dialogs return content URIs, so picked bytes are copied
//! into the app cache before the rest of Nyxser reads a normal filesystem path.
//! Those copies are not encrypted, so they are deleted as soon as they are used.

use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_fs::{FsExt, OpenOptions};
use uuid::Uuid;

use crate::store::sanitize_file_name;

pub async fn pick_open(
    app: &AppHandle,
    title: &str,
    filter: Option<(&str, &[&str])>,
    fallback_name: &str,
) -> Result<Option<String>, String> {
    let Some(picked) = pick_file(app, title, filter).await? else {
        return Ok(None);
    };
    let path = materialize(app, picked, fallback_name).await?;
    Ok(Some(path))
}

pub async fn save_bytes(
    app: &AppHandle,
    suggested_name: &str,
    bytes: &[u8],
) -> Result<Option<String>, String> {
    let Some(picked) = save_file(app, suggested_name).await? else {
        return Ok(None);
    };
    write_picked(app, picked, bytes).await.map(Some)
}

/// Deletes the copy of a picked file. Does nothing for any other path.
pub fn forget_copy(app: &AppHandle, path: &str) {
    if let Ok(dir) = cache_dir(app) {
        let path = Path::new(path);
        if path.parent() == Some(dir.as_path()) {
            if let Err(err) = std::fs::remove_file(path) {
                tracing::warn!("cannot delete the copy of a picked file: {err}");
            }
        }
    }
}

/// Deletes copies that were picked and never used.
pub fn forget_all_copies(app: &AppHandle) {
    if let Ok(dir) = cache_dir(app) {
        if dir.is_dir() {
            if let Err(err) = std::fs::remove_dir_all(&dir) {
                tracing::warn!("cannot delete the copies of picked files: {err}");
            }
        }
    }
}

async fn pick_file(
    app: &AppHandle,
    title: &str,
    filter: Option<(&str, &[&str])>,
) -> Result<Option<FilePath>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file().set_title(title);
    if let Some((name, extensions)) = filter {
        builder = builder.add_filter(name, extensions);
    }
    builder.pick_file(move |file| {
        let _ = tx.send(file);
    });
    rx.await
        .map_err(|_| "file picker closed unexpectedly".to_string())
}

async fn save_file(app: &AppHandle, suggested_name: &str) -> Result<Option<FilePath>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Save attachment as")
        .set_file_name(suggested_name)
        .save_file(move |file| {
            let _ = tx.send(file);
        });
    rx.await
        .map_err(|_| "save dialog closed unexpectedly".to_string())
}

async fn materialize(
    app: &AppHandle,
    picked: FilePath,
    fallback_name: &str,
) -> Result<String, String> {
    if let Some(path) = picked.as_path() {
        if path.is_file() {
            return Ok(path.display().to_string());
        }
    }

    let bytes = app
        .fs()
        .read(picked.clone())
        .map_err(|e| format!("cannot read the selected file: {e}"))?;
    if bytes.is_empty() {
        return Err("the selected file is empty".to_string());
    }

    let name = guessed_name(&picked, fallback_name, &bytes);
    let dir = cache_dir(app)?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let dest = dir.join(format!("{}-{name}", Uuid::new_v4()));
    tokio::fs::write(&dest, &bytes)
        .await
        .map_err(|e| format!("cannot cache {}: {e}", dest.display()))?;
    Ok(dest.display().to_string())
}

async fn write_picked(app: &AppHandle, picked: FilePath, bytes: &[u8]) -> Result<String, String> {
    if let Ok(path) = picked.clone().into_path() {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
        return Ok(path.display().to_string());
    }

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    let mut file = app
        .fs()
        .open(picked.clone(), options)
        .map_err(|e| format!("cannot open the save destination: {e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("cannot save the attachment: {e}"))?;
    file.flush()
        .map_err(|e| format!("cannot finish saving the attachment: {e}"))?;
    Ok(file_path_label(&picked))
}

fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|dir| dir.join("picked"))
        .map_err(|e| format!("cache dir: {e}"))
}

fn guessed_name(picked: &FilePath, fallback_name: &str, bytes: &[u8]) -> String {
    let raw = match picked {
        FilePath::Path(path) => path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(fallback_name)
            .to_string(),
        FilePath::Url(url) => url
            .path_segments()
            .and_then(|mut parts| parts.next_back())
            .filter(|part| !part.is_empty())
            .unwrap_or(fallback_name)
            .to_string(),
    };
    let cleaned = sanitize_file_name(&raw);
    if Path::new(&cleaned).extension().is_some() {
        cleaned
    } else {
        sniff_extension(&cleaned, bytes)
    }
}

fn sniff_extension(name: &str, bytes: &[u8]) -> String {
    let ext = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else if bytes.starts_with(b"%PDF") {
        "pdf"
    } else if bytes.first() == Some(&b'{') || bytes.first() == Some(&b'[') {
        "json"
    } else {
        return name.to_string();
    };
    format!("{name}.{ext}")
}

fn file_path_label(path: &FilePath) -> String {
    match path {
        FilePath::Path(buf) => buf.display().to_string(),
        FilePath::Url(url) => url.to_string(),
    }
}
