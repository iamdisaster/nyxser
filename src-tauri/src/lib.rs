#[cfg(target_os = "android")]
mod android_files;
#[cfg(target_os = "android")]
mod android_tls;
mod auto;
mod chat;
mod qr;
mod store;
mod vault;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chat::{
    add_contact, choose_topology, connect_identity, create_identity, delete_conversation,
    disconnect, import_topology, list_contacts, list_conversations,
    load_attachment_preview, load_messages, mark_conversation_read,
    peer_telemetry, remove_contact, remove_topology, retry_chat, rotate_peer_circuit, save_contact,
    save_settings, search_messages, send_chat, send_file, set_peer_traffic_mode, toggle_reaction,
    BootstrapView, ChatState, CircuitView, ConversationView, SessionView,
};
use vault::VaultStatus;
use store::{
    destroy_messenger_data, Contact, IdentityRecord, SearchHit, Settings, StoredMessage,
    TopologyRecord,
};
use tauri::Manager;

static DATADIR: OnceLock<PathBuf> = OnceLock::new();
static WINDOW_CLOSING: AtomicBool = AtomicBool::new(false);

pub fn set_datadir(path: impl AsRef<Path>) -> Result<PathBuf, String> {
    let dir = prepare_datadir(path.as_ref())?;
    DATADIR
        .set(dir.clone())
        .map_err(|_| "datadir is already set".to_string())?;
    Ok(dir)
}

fn prepare_datadir(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("datadir path is empty".to_string());
    }
    if path.exists() && !path.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    std::fs::create_dir_all(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let dir = std::fs::canonicalize(path)
        .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    let empty = std::fs::read_dir(&dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .next()
        .is_none();
    if empty {
        store::Store::open(dir.clone())?;
    }
    Ok(dir)
}

fn open_store(app: &tauri::AppHandle) -> Result<store::Store, String> {
    let dir = if let Some(dir) = DATADIR.get() {
        dir.clone()
    } else {
        app.path()
            .app_data_dir()
            .map_err(|e| format!("app data dir: {e}"))?
    };
    store::Store::open(dir)
}

#[tauri::command]
async fn vault_status(state: tauri::State<'_, Arc<ChatState>>) -> Result<VaultStatus, String> {
    state.vault_status().await
}

#[tauri::command]
async fn vault_skip(state: tauri::State<'_, Arc<ChatState>>) -> Result<VaultStatus, String> {
    state.vault_skip().await
}

#[tauri::command]
async fn vault_enable(
    state: tauri::State<'_, Arc<ChatState>>,
    master_key: String,
    confirm: String,
) -> Result<VaultStatus, String> {
    state.vault_enable(master_key, confirm).await
}

#[tauri::command]
async fn vault_unlock(
    state: tauri::State<'_, Arc<ChatState>>,
    master_key: String,
) -> Result<VaultStatus, String> {
    state.vault_unlock(master_key).await
}

#[tauri::command]
async fn bootstrap(state: tauri::State<'_, Arc<ChatState>>) -> Result<BootstrapView, String> {
    state.bootstrap().await
}

#[tauri::command]
async fn session(state: tauri::State<'_, Arc<ChatState>>) -> Result<SessionView, String> {
    Ok(state.session().await)
}

#[tauri::command]
async fn pick_topology_file(app: tauri::AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        return android_files::pick_open(
            &app,
            "Import topology",
            Some(("JSON", &["json"])),
            "topology.json",
        )
        .await;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        pick_desktop_file(
            "Import topology",
            Some("JSON | *.json"),
            Some("*.json | JSON"),
        )
        .await
    }
}

#[cfg(not(target_os = "android"))]
async fn pick_desktop_file(
    title: &str,
    zenity_filter: Option<&str>,
    kdialog_filter: Option<&str>,
) -> Result<Option<String>, String> {
    let mut zenity_cmd = tokio::process::Command::new("zenity");
    zenity_cmd.args(["--file-selection", &format!("--title={title}")]);
    if let Some(filter) = zenity_filter {
        zenity_cmd.arg(format!("--file-filter={filter}"));
    }
    let zenity = zenity_cmd.output().await;

    let output = match zenity {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut kdialog = tokio::process::Command::new("kdialog");
            kdialog.arg("--getopenfilename").arg(".");
            if let Some(filter) = kdialog_filter {
                kdialog.arg(filter);
            }
            kdialog
                .output()
                .await
                .map_err(|e| format!("cannot open the file picker (zenity/kdialog): {e}"))?
        }
        Err(err) => return Err(format!("cannot open the file picker: {err}")),
    };

    if !output.status.success() {
        return Ok(None);
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        Ok(None)
    } else {
        Ok(Some(path))
    }
}

#[tauri::command]
async fn pick_attachment_file(app: tauri::AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        return android_files::pick_open(
            &app,
            "Select file or image to send",
            None,
            "attachment.bin",
        )
        .await;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        pick_desktop_file("Select file or image to send", None, None).await
    }
}

#[tauri::command]
async fn import_topology_file(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    path: String,
) -> Result<TopologyRecord, String> {
    let imported = import_topology(&state, path.clone()).await;
    #[cfg(target_os = "android")]
    android_files::forget_copy(&app, &path);
    #[cfg(not(target_os = "android"))]
    let _ = app;
    imported
}

#[tauri::command]
async fn choose_topology_file(
    state: tauri::State<'_, Arc<ChatState>>,
    id: String,
) -> Result<BootstrapView, String> {
    choose_topology(&state, id).await
}

#[tauri::command]
async fn delete_topology_file(
    state: tauri::State<'_, Arc<ChatState>>,
    id: String,
) -> Result<BootstrapView, String> {
    remove_topology(&state, id).await
}

#[tauri::command]
async fn create_messenger_identity(
    state: tauri::State<'_, Arc<ChatState>>,
    label: String,
    persistent: bool,
) -> Result<IdentityRecord, String> {
    create_identity(&state, label, persistent).await
}

#[tauri::command]
async fn open_identity(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    persistent: bool,
    remember: bool,
) -> Result<SessionView, String> {
    connect_identity(app, Arc::clone(&state), peer_id, persistent, remember).await
}

#[tauri::command]
async fn close_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
) -> Result<SessionView, String> {
    disconnect(Some(app), Arc::clone(&state)).await
}

#[tauri::command]
async fn conversations(
    state: tauri::State<'_, Arc<ChatState>>,
) -> Result<Vec<ConversationView>, String> {
    list_conversations(&state).await
}

#[tauri::command]
async fn add_messenger_contact(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    name: String,
) -> Result<Contact, String> {
    add_contact(&state, peer_id, name).await
}

#[tauri::command]
async fn conversation_messages(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<Vec<StoredMessage>, String> {
    load_messages(&state, peer_id).await
}

#[tauri::command]
async fn search_conversation_messages(
    state: tauri::State<'_, Arc<ChatState>>,
    query: String,
) -> Result<Vec<SearchHit>, String> {
    search_messages(&state, query).await
}

#[tauri::command]
async fn send_message(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    text: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    send_chat(app, Arc::clone(&state), peer_id, text, reply_to_id).await
}

#[tauri::command]
async fn toggle_message_reaction(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    message_id: String,
    emoji: String,
) -> Result<StoredMessage, String> {
    toggle_reaction(app, Arc::clone(&state), peer_id, message_id, emoji).await
}

#[tauri::command]
async fn send_attachment(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    file_path: String,
    caption: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    let sent = send_file(
        app.clone(),
        Arc::clone(&state),
        peer_id,
        file_path.clone(),
        caption,
        reply_to_id,
    )
    .await;
    // After an error, the file is still attached and can be sent again.
    #[cfg(target_os = "android")]
    if sent.is_ok() {
        android_files::forget_copy(&app, &file_path);
    }
    sent
}

#[tauri::command]
async fn attachment_preview(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    message_id: String,
) -> Result<Option<String>, String> {
    load_attachment_preview(&state, peer_id, message_id).await
}

#[tauri::command]
async fn save_attachment_as(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    message_id: String,
    suggested_name: String,
) -> Result<Option<String>, String> {
    let safe = store::sanitize_file_name(&suggested_name);
    #[cfg(target_os = "android")]
    {
        let bytes = chat::load_attachment_bytes(&state, peer_id, message_id).await?;
        return android_files::save_bytes(&app, &safe, &bytes).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        save_attachment_desktop(&state, peer_id, message_id, safe).await
    }
}

#[cfg(not(target_os = "android"))]
async fn save_attachment_desktop(
    state: &ChatState,
    peer_id: String,
    message_id: String,
    safe: String,
) -> Result<Option<String>, String> {
    let zenity = tokio::process::Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title=Save attachment as",
            &format!("--filename={safe}"),
        ])
        .output()
        .await;

    let output = match zenity {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tokio::process::Command::new("kdialog")
                .args(["--getsavefilename", &safe])
                .output()
                .await
                .map_err(|e| format!("cannot open save dialog (zenity/kdialog): {e}"))?
        }
        Err(err) => return Err(format!("cannot open save dialog: {err}")),
    };

    if !output.status.success() {
        return Ok(None);
    }
    let dest = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if dest.is_empty() {
        return Ok(None);
    }
    let saved = chat::export_attachment(&state, peer_id, message_id, dest).await?;
    Ok(Some(saved))
}

#[tauri::command]
async fn circuit_telemetry(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<CircuitView, String> {
    peer_telemetry(&state, peer_id).await
}

#[tauri::command]
async fn rotate_circuit(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<(), String> {
    rotate_peer_circuit(&state, peer_id).await
}

#[tauri::command]
async fn switch_traffic_mode(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    mode: String,
) -> Result<String, String> {
    set_peer_traffic_mode(&state, peer_id, mode).await
}

#[tauri::command]
async fn retry_message(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    message_id: String,
) -> Result<StoredMessage, String> {
    retry_chat(app, Arc::clone(&state), peer_id, message_id).await
}

#[tauri::command]
async fn update_settings(
    state: tauri::State<'_, Arc<ChatState>>,
    settings: Settings,
) -> Result<Settings, String> {
    save_settings(&state, settings).await
}

#[tauri::command]
async fn clear_remember(state: tauri::State<'_, Arc<ChatState>>) -> Result<(), String> {
    state.clear_remember().await
}

#[tauri::command]
async fn contacts(state: tauri::State<'_, Arc<ChatState>>) -> Result<Vec<Contact>, String> {
    list_contacts(&state).await
}

#[tauri::command]
async fn save_messenger_contact(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
    name: String,
) -> Result<Contact, String> {
    save_contact(&state, peer_id, name).await
}

#[tauri::command]
async fn delete_messenger_conversation(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<(), String> {
    delete_conversation(&state, peer_id).await
}

#[tauri::command]
async fn remove_messenger_contact(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<(), String> {
    remove_contact(&state, peer_id).await
}

#[tauri::command]
async fn mark_messenger_read(
    state: tauri::State<'_, Arc<ChatState>>,
    peer_id: String,
) -> Result<(), String> {
    mark_conversation_read(&state, peer_id).await
}

#[tauri::command]
fn qr_code(text: String) -> Result<qr::QrView, String> {
    qr::encode(&text)
}

/// Copy without asking the page. Returns false where only the page can copy.
#[tauri::command]
fn copy_text(text: String) -> bool {
    #[cfg(target_os = "linux")]
    if gtk::is_initialized_main_thread() {
        gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(&text);
        return true;
    }
    let _ = text;
    false
}

pub fn destroy() -> Result<(), String> {
    if other_nyxser_running() {
        return Err("close Nyxser before --destroy".to_string());
    }
    let root = if let Some(dir) = DATADIR.get() {
        dir.clone()
    } else {
        messenger_data_dir()?
    };
    let report = destroy_messenger_data(&root)?;
    println!("destroyed {}", root.display());
    println!("topologies: {}", report.topologies);
    println!("identities: {}", report.identities);
    println!("contacts: {}", report.contacts);
    println!("conversations: {}", report.conversations);
    Ok(())
}

fn messenger_data_dir() -> Result<std::path::PathBuf, String> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return Ok(std::path::PathBuf::from(xdg).join("net.nyxser.messenger"));
        }
    }
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    Ok(std::path::PathBuf::from(home).join(".local/share/net.nyxser.messenger"))
}

fn other_nyxser_running() -> bool {
    let self_pid = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if comm.trim() == "nyxser" {
            return true;
        }
    }
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_target(false)
        .try_init()
        .ok();

    #[cfg(target_os = "android")]
    if let Err(err) = android_tls::ensure_initialized() {
        tracing::error!("{err}");
    }

    #[cfg(target_os = "android")]
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init());
    #[cfg(not(target_os = "android"))]
    let builder = tauri::Builder::default();

    builder
        .setup(|app| {
            #[cfg(target_os = "android")]
            android_files::forget_all_copies(app.handle());
            let store = open_store(app.handle())?;
            let state = ChatState::new(store).map_err(|e| e.to_string())?;
            app.manage(Arc::new(state));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if WINDOW_CLOSING.load(Ordering::SeqCst) {
                    return;
                }
                let state = window.app_handle().state::<Arc<ChatState>>().inner().clone();
                if !state.has_active_session_hint() {
                    return;
                }
                if WINDOW_CLOSING.swap(true, Ordering::SeqCst) {
                    return;
                }
                api.prevent_close();
                let win = window.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(5), disconnect(None, state))
                        .await;
                    let _ = win.close();
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            vault_status,
            vault_skip,
            vault_enable,
            vault_unlock,
            bootstrap,
            session,
            pick_topology_file,
            pick_attachment_file,
            import_topology_file,
            choose_topology_file,
            delete_topology_file,
            create_messenger_identity,
            open_identity,
            close_session,
            conversations,
            add_messenger_contact,
            conversation_messages,
            search_conversation_messages,
            send_message,
            toggle_message_reaction,
            send_attachment,
            attachment_preview,
            save_attachment_as,
            circuit_telemetry,
            rotate_circuit,
            switch_traffic_mode,
            retry_message,
            update_settings,
            clear_remember,
            contacts,
            save_messenger_contact,
            delete_messenger_conversation,
            remove_messenger_contact,
            mark_messenger_read,
            copy_text,
            qr_code
        ])
        .run(tauri::generate_context!())
        .expect("error while running Nyxser");
}
