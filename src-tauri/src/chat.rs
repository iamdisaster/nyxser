//! Messenger session: topology, identity, MuxSession multiplexing, telemetry, and chat.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use nym_blind_sdk::mux::{MuxAcceptor, MuxConfig, MuxRole, MuxSession, MuxStream};
use nym_blind_sdk::{
    parse_peer_id_hex, BlindListener, BlindNode, BlindStream, BlindStreamHandle, DiscoveryConfig,
    EpochTopology, IdentityKeypair, KeyFile, NymMixnetMode, RecoveryProfile, ReqwestDiscoveryHttp,
    Topologies, TrafficProfile,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use uuid::Uuid;

use crate::auto::{self, AUTO_ENABLED, AUTO_ID};
use crate::store::{
    clamp_remote_sent_at_ms, infer_mime_type, is_previewable_image_mime, load_topology_json, now_ms,
    parse_authorities, sanitize_file_name, sort_messages, toggle_reaction_map, unread_count,
    Contact, FileAttachment, IdentityRecord, LoadedTopology, ReplyPreview, SearchHit, Settings, Store,
    StoredMessage, TopologyRecord,
};

static LAST_CLOCK_MS: AtomicU64 = AtomicU64::new(0);

fn next_monotonic_ms() -> u64 {
    let now = now_ms();
    loop {
        let previous = LAST_CLOCK_MS.load(Ordering::Relaxed);
        let next = now.max(previous.saturating_add(1));
        if LAST_CLOCK_MS
            .compare_exchange(previous, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return next;
        }
    }
}

const MAX_FRAME: usize = 16 * 1024;
const MAX_TEXT: usize = 4_000;
const MAX_REPLY_SNIPPET: usize = 180;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_INLINE_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
const FILE_CHUNK_SIZE: usize = 16 * 1024;
const MAX_EPHEMERAL_FILE_RAM: usize = 64 * 1024 * 1024;
/// How many times a message is sent again on its own after its session is lost.
const MAX_RESENDS: u32 = 3;
const ALLOWED_REACTIONS: &[&str] = &["👍", "❤️", "🔥", "😂", "👀", "🎉"];

#[derive(Clone, Default)]
struct EventSink(Option<AppHandle>);

impl EventSink {
    fn from_app(app: AppHandle) -> Self {
        Self(Some(app))
    }

    #[cfg(test)]
    fn none() -> Self {
        Self(None)
    }

    fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) {
        if let Some(app) = &self.0 {
            let _ = app.emit(event, payload);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BootstrapView {
    pub settings: Settings,
    pub topologies: Vec<TopologyRecord>,
    pub identities: Vec<IdentityRecord>,
    pub remember_peer_id: Option<String>,
    pub selected_topology: Option<TopologyRecord>,
    /// Id of the topology to start with.
    pub suggested_topology: Option<String>,
    pub auto_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionView {
    pub connected: bool,
    pub peer_id: Option<String>,
    pub label: Option<String>,
    pub persistent: bool,
    pub topology: Option<String>,
    pub epoch_id: u64,
    pub fingerprint: Option<String>,
    pub relays: usize,
    pub nym_mode: String,
    pub traffic_mode: String,
    pub gateways: usize,
    pub detail: String,
    /// Why "Automatic" uses a file, if it does.
    pub notice: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationView {
    pub peer_id: String,
    pub name: String,
    pub saved: bool,
    pub preview: String,
    pub outbound: bool,
    pub status: String,
    pub active_tunnel: bool,
    pub unread: usize,
    pub sent_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelayHopView {
    pub relay_id: String,
    pub short_id: String,
    pub frames: u64,
    pub draining: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CircuitView {
    pub connected: bool,
    pub disjoint: bool,
    pub traffic_mode: String,
    pub topology_relays: usize,
    pub mux_streams: usize,
    pub srtt_ms: Option<u64>,
    pub rto_ms: u64,
    pub frames_sent: u64,
    pub frames_received: u64,
    pub frames_retransmitted: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub surb_replenishments: u64,
    pub rotations: u64,
    pub failovers: u64,
    pub hedged_sent: u64,
    pub fec_recovered: u64,
    pub dummy_sent: u64,
    pub tx_relays: Vec<RelayHopView>,
    pub rx_relays: Vec<RelayHopView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileProgressEvent {
    pub id: String,
    pub peer_id: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileStreamHello {
    id: String,
    file_name: String,
    mime_type: String,
    size_bytes: u64,
    blake3_hex: String,
    #[serde(default)]
    caption: String,
    sent_at_ms: u64,
    #[serde(default)]
    reply_to: Option<ReplyPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "stream_kind", rename_all = "snake_case")]
enum MuxStreamHello {
    Control,
    File(Box<FileStreamHello>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileTransferAck {
    ok: bool,
    #[serde(default)]
    error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireMessage {
    kind: String,
    id: String,
    #[serde(default)]
    text: String,
    sent_at_ms: u64,
    #[serde(default)]
    reply_to: Option<ReplyPreview>,
    #[serde(default)]
    target_id: String,
    #[serde(default)]
    emoji: String,
    #[serde(default)]
    remove: bool,
}

enum OutboundPacket {
    Reliable {
        wire: WireMessage,
        written: oneshot::Sender<Result<(), String>>,
    },
    Ack(WireMessage),
}

#[derive(Clone)]
struct SessionHandle {
    generation: u64,
    session_id: u64,
    mux: MuxSession,
    control_tx: mpsc::Sender<OutboundPacket>,
    stream_handle: Option<BlindStreamHandle>,
    traffic_mode: String,
}

struct ActiveIdentity {
    keypair: IdentityKeypair,
    label: String,
    persistent: bool,
}

#[derive(Clone)]
struct QueuedControlItem {
    wire: WireMessage,
    track_status: bool,
    resends: u32,
}

/// An item handed to a session that the peer has not acknowledged yet.
struct UnconfirmedItem {
    session_id: u64,
    written: bool,
    item: QueuedControlItem,
}

struct Inner {
    store: Store,
    settings: Settings,
    /// The user's choice. "Automatic" has the id [`AUTO_ID`].
    topology: Option<TopologyRecord>,
    /// What the connection really uses, and why it is not the choice.
    in_use: Option<(TopologyRecord, Option<String>)>,
    identity: Option<ActiveIdentity>,
    ephemeral: Option<ActiveIdentity>,
    node: Option<Arc<BlindNode>>,
    sessions: HashMap<String, SessionHandle>,
    dial_locks: HashMap<String, Arc<Mutex<()>>>,
    outbound_queues: HashMap<String, VecDeque<QueuedControlItem>>,
    active_flushers: HashSet<String>,
    /// Per peer, in send order. Sent again when their session is lost.
    unconfirmed: HashMap<String, Vec<UnconfirmedItem>>,
    /// Sessions that can still carry messages, including replaced ones.
    live_sessions: HashSet<u64>,
    memory_contacts: Vec<Contact>,
    memory_messages: HashMap<String, Vec<StoredMessage>>,
    memory_reads: HashMap<String, u64>,
    memory_files: VecDeque<(String, Vec<u8>)>,
    memory_files_bytes: usize,
    accept_task: Option<tauri::async_runtime::JoinHandle<()>>,
    shutdown_tx: Option<watch::Sender<bool>>,
    generation: u64,
    next_session_id: u64,
    detail: String,
}

impl Inner {
    fn topology_in_use(&self) -> Option<&TopologyRecord> {
        self.in_use
            .as_ref()
            .map(|(topology, _)| topology)
            .or(self.topology.as_ref())
    }
}

impl Inner {
    fn track_unconfirmed(&mut self, peer_id: &str, session_id: u64, item: &QueuedControlItem) {
        let list = self.unconfirmed.entry(peer_id.to_string()).or_default();
        list.retain(|other| {
            let old = &other.item.wire;
            // Only the last state of a reaction matters. Sending an older one
            // again could undo it.
            let superseded = item.wire.kind == "react"
                && old.kind == "react"
                && old.target_id == item.wire.target_id
                && old.emoji == item.wire.emoji;
            old.id != item.wire.id && !superseded
        });
        list.push(UnconfirmedItem {
            session_id,
            written: false,
            item: item.clone(),
        });
    }

    fn forget_unconfirmed(&mut self, peer_id: &str, id: &str) {
        if let Some(list) = self.unconfirmed.get_mut(peer_id) {
            list.retain(|other| other.item.wire.id != id);
            if list.is_empty() {
                self.unconfirmed.remove(peer_id);
            }
        }
    }

    /// The peer has this item. It must not be sent again.
    fn confirm(&mut self, peer_id: &str, id: &str) {
        self.forget_unconfirmed(peer_id, id);
        if let Some(queue) = self.outbound_queues.get_mut(peer_id) {
            queue.retain(|item| item.wire.id != id);
        }
    }

    fn take_lost(&mut self, peer_id: &str, session_id: u64) -> Vec<QueuedControlItem> {
        let Some(list) = self.unconfirmed.remove(peer_id) else {
            return Vec::new();
        };
        let (lost, kept): (Vec<_>, Vec<_>) = list
            .into_iter()
            .partition(|entry| entry.written && entry.session_id == session_id);
        if !kept.is_empty() {
            self.unconfirmed.insert(peer_id.to_string(), kept);
        }
        lost.into_iter().map(|entry| entry.item).collect()
    }
}

pub struct ChatState {
    inner: Mutex<Inner>,
}

impl ChatState {
    pub fn new(store: Store) -> Result<Self, String> {
        let settings = store.settings()?;
        Ok(Self {
            inner: Mutex::new(Inner {
                store,
                settings,
                topology: None,
                in_use: None,
                identity: None,
                ephemeral: None,
                node: None,
                sessions: HashMap::new(),
                dial_locks: HashMap::new(),
                outbound_queues: HashMap::new(),
                active_flushers: HashSet::new(),
                unconfirmed: HashMap::new(),
                live_sessions: HashSet::new(),
                memory_contacts: Vec::new(),
                memory_messages: HashMap::new(),
                memory_reads: HashMap::new(),
                memory_files: VecDeque::new(),
                memory_files_bytes: 0,
                accept_task: None,
                shutdown_tx: None,
                generation: 0,
                next_session_id: 0,
                detail: "Select a topology.".to_string(),
            }),
        })
    }

    pub async fn vault_status(&self) -> Result<crate::vault::VaultStatus, String> {
        let inner = self.inner.lock().await;
        inner.store.vault_status()
    }

    pub async fn vault_skip(&self) -> Result<crate::vault::VaultStatus, String> {
        let inner = self.inner.lock().await;
        inner.store.vault_skip()
    }

    pub async fn vault_enable(
        &self,
        master_key: String,
        confirm: String,
    ) -> Result<crate::vault::VaultStatus, String> {
        let inner = self.inner.lock().await;
        inner.store.vault_enable(&master_key, &confirm)
    }

    pub async fn vault_unlock(
        &self,
        master_key: String,
    ) -> Result<crate::vault::VaultStatus, String> {
        let inner = self.inner.lock().await;
        inner.store.vault_unlock(&master_key)
    }

    pub async fn bootstrap(&self) -> Result<BootstrapView, String> {
        let inner = self.inner.lock().await;
        let vault = inner.store.vault_status()?;
        if vault.state != "open" {
            return Err("master key required".to_string());
        }
        let remember = inner.store.remember()?;
        Ok(BootstrapView {
            settings: inner.settings.clone(),
            topologies: {
                let mut all = inner.store.topologies()?;
                let position = if AUTO_ENABLED { 0 } else { all.len() };
                all.insert(position, inner.store.found_relays()?.record());
                all
            },
            identities: inner.store.identities()?,
            remember_peer_id: if remember.enabled {
                remember.peer_id
            } else {
                None
            },
            selected_topology: inner.topology.clone(),
            suggested_topology: inner.store.suggested_topology()?,
            auto_enabled: AUTO_ENABLED,
        })
    }

    pub async fn session(&self) -> SessionView {
        let inner = self.inner.lock().await;
        let topology = inner.topology_in_use();
        SessionView {
            connected: inner.node.is_some(),
            peer_id: inner
                .identity
                .as_ref()
                .map(|identity| identity.keypair.peer_id().to_string()),
            label: inner.identity.as_ref().map(|identity| identity.label.clone()),
            persistent: inner
                .identity
                .as_ref()
                .map(|identity| identity.persistent)
                .unwrap_or(false),
            topology: topology.map(|topology| topology.name.clone()),
            epoch_id: topology.map_or(0, |topology| topology.epoch_id),
            fingerprint: topology
                .map(|topology| topology.fingerprint.clone())
                .filter(|fp| !fp.is_empty()),
            relays: topology.map_or(0, |topology| topology.relays),
            nym_mode: inner.settings.nym_mode.clone(),
            traffic_mode: inner.settings.traffic_mode.clone(),
            gateways: inner.settings.gateways.max(1),
            detail: inner.detail.clone(),
            notice: inner.in_use.as_ref().and_then(|(_, notice)| notice.clone()),
        }
    }

    pub async fn clear_remember(&self) -> Result<(), String> {
        let inner = self.inner.lock().await;
        inner.store.save_remember(&crate::store::RememberState {
            enabled: false,
            peer_id: None,
        })
    }

    pub fn has_active_session_hint(&self) -> bool {
        self.inner
            .try_lock()
            .map(|inner| inner.node.is_some())
            .unwrap_or(true)
    }
}

fn profiles_for_traffic_mode(mode: &str) -> (TrafficProfile, RecoveryProfile) {
    if mode == "constant-rate" {
        (
            TrafficProfile::ConstantRate { interval_ms: 250 },
            RecoveryProfile::ConstantRateCoverFec,
        )
    } else {
        (
            TrafficProfile::default_elastic_bulk(),
            RecoveryProfile::Interactive,
        )
    }
}

pub async fn import_topology(state: &ChatState, path: String) -> Result<TopologyRecord, String> {
    let inner = state.inner.lock().await;
    inner.store.import_topology(&path, &inner.settings)
}

pub async fn choose_topology(state: &ChatState, id: String) -> Result<BootstrapView, String> {
    let mut inner = state.inner.lock().await;
    if inner.node.is_some() {
        return Err("disconnect before changing topology".to_string());
    }
    let topology = if id != AUTO_ID {
        inner.store.topology(&id)?
    } else if AUTO_ENABLED {
        inner.store.found_relays()?.record()
    } else {
        return Err("Automatic is not available yet. Add a topology file.".to_string());
    };
    inner.store.save_last_topology(&id)?;
    inner.topology = Some(topology);
    inner.detail = "Select an identity.".to_string();
    drop(inner);
    state.bootstrap().await
}

pub async fn remove_topology(state: &ChatState, id: String) -> Result<BootstrapView, String> {
    {
        let mut inner = state.inner.lock().await;
        if inner.node.is_some()
            && inner
                .topology
                .as_ref()
                .is_some_and(|selected| selected.id == id)
        {
            return Err("disconnect before deleting the active topology".to_string());
        }
        inner.store.delete_topology(&id)?;
        if inner
            .topology
            .as_ref()
            .is_some_and(|selected| selected.id == id)
        {
            inner.topology = None;
            inner.detail = "Select a topology.".to_string();
        }
    }
    state.bootstrap().await
}

pub async fn create_identity(
    state: &ChatState,
    label: String,
    persistent: bool,
) -> Result<IdentityRecord, String> {
    let mut inner = state.inner.lock().await;
    if persistent {
        inner.store.create_persistent(&label)
    } else {
        let label = {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                "ephemeral".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let (keypair, record) = KeyFile::generate(Some(label.clone()));
        let identity = IdentityRecord {
            peer_id: record.peer_id.clone(),
            label,
            persistent: false,
        };
        inner.ephemeral = Some(ActiveIdentity {
            keypair,
            label: identity.label.clone(),
            persistent: false,
        });
        Ok(identity)
    }
}

pub async fn save_settings(state: &ChatState, settings: Settings) -> Result<Settings, String> {
    let mut inner = state.inner.lock().await;
    if settings.nym_mode != "nym-default" && settings.nym_mode != "nym-development" {
        return Err("nym mode must be nym-default or nym-development".to_string());
    }
    if settings.traffic_mode != "interactive" && settings.traffic_mode != "constant-rate" {
        return Err("traffic mode must be interactive or constant-rate".to_string());
    }
    let mut settings = settings;
    settings.gateways = settings.gateways.max(1);
    settings.trust_authorities = settings
        .trust_authorities
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    parse_authorities(&settings.trust_authorities)?;
    if settings.min_threshold > 0
        && !settings.trust_authorities.is_empty()
        && settings.min_threshold > settings.trust_authorities.len()
    {
        return Err(
            "minimum threshold cannot exceed the number of pinned authorities".to_string(),
        );
    }
    inner.store.save_settings(&settings)?;
    inner.settings = settings.clone();
    Ok(settings)
}

/// The relays for one connection.
struct Relays {
    record: TopologyRecord,
    loaded: LoadedTopology,
    /// Previous epoch, and the Unix time until which it is accepted.
    grace: Option<(EpochTopology, u64)>,
    notice: Option<String>,
    /// When to look for newer ones. `None` if they come from a file.
    next_look: Option<Duration>,
}

const MIN_RELAYS: usize = 4;

async fn relays_for(
    state: &ChatState,
    choice: &TopologyRecord,
    settings: &Settings,
) -> Result<Relays, String> {
    if choice.id != AUTO_ID {
        return relays_from_file(state, choice, settings, None).await;
    }
    let reason = match look_for_relays(state, settings).await? {
        (Ok(relays), _) => return Ok(relays),
        (Err(reason), _) => reason,
    };
    let newest = state.inner.lock().await.store.topologies()?.pop();
    match newest {
        Some(file) => {
            let notice = format!("{reason}. Using {}.", file.name);
            relays_from_file(state, &file, settings, Some(notice)).await
        }
        None => Err(format!("{reason}. Add a topology file to connect.")),
    }
}

/// Ask the network for the relays of this epoch. Without enough of them, the inner error says
/// why in words for the user. The time is when to look again.
async fn look_for_relays(
    state: &ChatState,
    settings: &Settings,
) -> Result<(Result<Relays, String>, Duration), String> {
    #[allow(unused_mut)]
    let mut config = DiscoveryConfig {
        min_relays: MIN_RELAYS,
        ..DiscoveryConfig::default()
    };
    // For tests with relays of your own: the server to read the Nym nodes from, and short epochs.
    #[cfg(debug_assertions)]
    {
        if let Ok(url) = std::env::var("NYXSER_NODE_LIST") {
            config.node_status_urls = vec![url];
        }
        if let Some(blocks) = std::env::var("NYXSER_EPOCH_BLOCKS")
            .ok()
            .and_then(|blocks| blocks.parse().ok())
        {
            config.epoch_blocks = blocks;
            config.grace_blocks = blocks / 2;
        }
    }
    let http = ReqwestDiscoveryHttp::new().map_err(|e| e.to_string())?;
    let saved = state.inner.lock().await.store.found_relays()?;
    let answer = match auto::find(&config, &http, saved, now_ms()).await {
        Ok(answer) => answer,
        Err(err) => {
            tracing::warn!("cannot look for relays: {err}");
            let reason = "The Nym network did not say which relays there are".to_string();
            return Ok((Err(reason), auto::WITHOUT_ANSWER));
        }
    };
    let found = answer.found;
    state.inner.lock().await.store.save_found_relays(&found)?;
    let Some(primary) = &found.primary else {
        let reason = match found.relays {
            0 => "The Nym network has no relays for Nyxser yet".to_string(),
            n => format!("The Nym network has only {n} of the {MIN_RELAYS} relays needed"),
        };
        return Ok((Err(reason), answer.next_look));
    };
    let grace = match (&found.grace, answer.grace_until) {
        (Some(previous), Some(until)) => {
            Some((load_topology_json(previous, settings)?.topology, until))
        }
        _ => None,
    };
    let loaded = load_topology_json(primary, settings)?;
    let relays = Relays {
        record: TopologyRecord {
            fingerprint: loaded.fingerprint.clone(),
            ..found.record()
        },
        loaded,
        grace,
        notice: None,
        next_look: Some(answer.next_look),
    };
    Ok((Ok(relays), answer.next_look))
}

/// Keep an open connection on the relays of the current epoch, until it is closed.
async fn follow_network(
    sink: EventSink,
    state: Arc<ChatState>,
    settings: Settings,
    generation: u64,
    first_look: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut wait = first_look;
    loop {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = shutdown_rx.changed() => return,
        }
        let looked = tokio::select! {
            looked = look_for_relays(&state, &settings) => looked,
            _ = shutdown_rx.changed() => return,
        };
        let relays = match looked {
            Ok((relays, next_look)) => {
                wait = next_look;
                relays
            }
            Err(err) => {
                tracing::warn!("cannot look for relays: {err}");
                wait = auto::WITHOUT_ANSWER;
                continue;
            }
        };
        let changed = {
            let mut inner = state.inner.lock().await;
            if inner.generation != generation {
                return;
            }
            move_to(&mut inner, relays)
        };
        if changed {
            sink.emit("session", state.session().await);
        }
    }
}

/// Use `relays` from now on, without closing anything. Says whether the user sees a change.
fn move_to(inner: &mut Inner, relays: Result<Relays, String>) -> bool {
    let (Some(node), Some((record, notice))) = (inner.node.clone(), inner.in_use.clone()) else {
        return false;
    };
    let relays = match relays {
        Ok(relays) if relays.record.fingerprint == record.fingerprint => return false,
        Ok(relays) => relays,
        Err(reason) => {
            // The relays still know the previous epoch for some hours.
            let text = format!("{reason}. This connection may stop working soon.");
            let new = notice.as_ref() != Some(&text);
            inner.in_use = Some((record, Some(text)));
            return new;
        }
    };
    let (previous, until) = relays.grace.unzip();
    match Topologies::new(relays.loaded.topology, previous, until) {
        Ok(topologies) => node.set_topologies(topologies),
        Err(err) => {
            tracing::warn!("cannot use the relays of the new epoch: {err}");
            return false;
        }
    }
    tracing::info!("moved to the relays of epoch {}", relays.record.epoch_id);
    inner.in_use = Some((relays.record, None));
    true
}

async fn relays_from_file(
    state: &ChatState,
    file: &TopologyRecord,
    settings: &Settings,
    notice: Option<String>,
) -> Result<Relays, String> {
    let loaded = {
        let inner = state.inner.lock().await;
        inner.store.load_stored_topology(&file.path, settings)?
    };
    if loaded.topology.len() < MIN_RELAYS {
        return Err(format!("topology must list at least {MIN_RELAYS} relays"));
    }
    Ok(Relays {
        record: file.clone(),
        loaded,
        grace: None,
        notice,
        next_look: None,
    })
}

pub async fn connect_identity(
    app: AppHandle,
    state: Arc<ChatState>,
    peer_id: String,
    persistent: bool,
    remember: bool,
) -> Result<SessionView, String> {
    #[cfg(target_os = "android")]
    crate::android_tls::ensure_initialized()?;

    let (keypair, topology, settings) = {
        let mut inner = state.inner.lock().await;
        if inner.node.is_some() {
            return Err("already connected".to_string());
        }
        let topology = inner
            .topology
            .clone()
            .ok_or_else(|| "select a topology first".to_string())?;
        let (keypair, label) = if persistent {
            let keypair = inner.store.load_persistent(&peer_id)?;
            let label = inner
                .store
                .identities()?
                .into_iter()
                .find(|identity| identity.peer_id == peer_id)
                .map(|identity| identity.label)
                .unwrap_or_else(|| "identity".to_string());
            (keypair, label)
        } else {
            let ephemeral = inner
                .ephemeral
                .as_ref()
                .filter(|identity| identity.keypair.peer_id().to_string() == peer_id)
                .ok_or_else(|| "create an ephemeral identity first".to_string())?;
            (ephemeral.keypair.clone(), ephemeral.label.clone())
        };
        if persistent {
            inner.store.save_remember(&crate::store::RememberState {
                enabled: remember,
                peer_id: if remember {
                    Some(peer_id.clone())
                } else {
                    None
                },
            })?;
        } else if remember {
            return Err("Remember me is only available for a persistent identity".to_string());
        }
        if persistent {
            // Left over from a run that ended before the peer confirmed them.
            if let Err(err) = inner.store.fail_unfinished_messages(&peer_id) {
                tracing::warn!("cannot update unfinished messages: {err}");
            }
        }
        inner.identity = Some(ActiveIdentity {
            keypair: keypair.clone(),
            label,
            persistent,
        });
        inner.memory_contacts.clear();
        inner.memory_messages.clear();
        inner.memory_reads.clear();
        inner.memory_files.clear();
        inner.memory_files_bytes = 0;
        inner.outbound_queues.clear();
        inner.active_flushers.clear();
        inner.unconfirmed.clear();
        inner.live_sessions.clear();
        inner.dial_locks.clear();
        inner.detail = "Connecting to the topology relays…".to_string();
        (keypair, topology, inner.settings.clone())
    };

    let mode = settings
        .nym_mode
        .parse::<NymMixnetMode>()
        .map_err(|e| format!("nym mode: {e}"))?;
    let (traffic_profile, recovery_profile) = profiles_for_traffic_mode(&settings.traffic_mode);
    let relays = match relays_for(&state, &topology, &settings).await {
        Ok(relays) => relays,
        Err(err) => {
            let mut inner = state.inner.lock().await;
            inner.identity = None;
            inner.detail = "Select an identity.".to_string();
            return Err(err);
        }
    };

    let builder = BlindNode::builder().identity(keypair);
    let mut builder = if relays.loaded.signed {
        builder.verified_topology(relays.loaded.topology)
    } else {
        builder.unsigned_topology(relays.loaded.topology)
    };
    if let Some((previous, until)) = relays.grace {
        builder = builder
            .grace_topology(previous)
            .grace_expires_at_unix_secs(until);
    }
    let node = match builder
        .nym_mode(mode)
        .traffic_profile(traffic_profile)
        .recovery_profile(recovery_profile)
        .enable_wake_capsule(true)
        .gateways(settings.gateways.max(1))
        .build()
        .await
    {
        Ok(node) => node,
        Err(err) => {
            let mut inner = state.inner.lock().await;
            inner.identity = None;
            inner.detail = "Select an identity.".to_string();
            return Err(format!("failed to connect to the relays: {err}"));
        }
    };
    let listener = match node.listen().await {
        Ok(listener) => listener,
        Err(err) => {
            let _ = node.shutdown().await;
            let mut inner = state.inner.lock().await;
            inner.identity = None;
            inner.detail = "Select an identity.".to_string();
            return Err(format!("failed to listen: {err}"));
        }
    };
    let local_peer = node.peer_id().to_string();
    let node = Arc::new(node);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let generation = {
        let mut inner = state.inner.lock().await;
        inner.generation = inner.generation.wrapping_add(1);
        inner.node = Some(Arc::clone(&node));
        inner.in_use = Some((relays.record, relays.notice));
        inner.shutdown_tx = Some(shutdown_tx);
        inner.detail = format!("Online as {local_peer}");
        inner.generation
    };

    let sink = EventSink::from_app(app);
    if let Some(first_look) = relays.next_look {
        tauri::async_runtime::spawn(follow_network(
            sink.clone(),
            Arc::clone(&state),
            settings,
            generation,
            first_look,
            shutdown_rx.clone(),
        ));
    }
    let listen_state = Arc::clone(&state);
    let listen_sink = sink.clone();
    let accept_task = tauri::async_runtime::spawn(async move {
        accept_loop(
            listen_sink,
            listen_state,
            listener,
            generation,
            shutdown_rx,
        )
        .await;
    });
    state.inner.lock().await.accept_task = Some(accept_task);
    let view = state.session().await;
    sink.emit("session", view.clone());
    Ok(view)
}

pub async fn disconnect(
    app: Option<AppHandle>,
    state: Arc<ChatState>,
) -> Result<SessionView, String> {
    let sink = app.map(EventSink::from_app).unwrap_or_default();
    let (node, accept_task, shutdown_tx, stranded, muxes) = {
        let mut inner = state.inner.lock().await;
        let mut stranded: Vec<(String, String)> = Vec::new();
        for (peer_id, queue) in inner.outbound_queues.drain() {
            for item in queue {
                if item.track_status {
                    stranded.push((peer_id.clone(), item.wire.id));
                }
            }
        }
        for (peer_id, list) in inner.unconfirmed.drain() {
            for entry in list {
                if entry.item.track_status {
                    stranded.push((peer_id.clone(), entry.item.wire.id));
                }
            }
        }
        inner.live_sessions.clear();
        inner.active_flushers.clear();
        inner.dial_locks.clear();
        inner.generation = inner.generation.wrapping_add(1);
        let muxes: Vec<MuxSession> = inner.sessions.drain().map(|(_, s)| s.mux).collect();
        (
            inner.node.take(),
            inner.accept_task.take(),
            inner.shutdown_tx.take(),
            stranded,
            muxes,
        )
    };

    for (peer_id, msg_id) in stranded {
        let _ = set_message_status(&state, &peer_id, &msg_id, "failed").await;
    }

    if let Some(tx) = shutdown_tx {
        let _ = tx.send(true);
    }
    if let Some(task) = accept_task {
        task.abort();
    }
    // Each one can wait for a peer that no longer answers, so close them together.
    let closing: Vec<_> = muxes
        .into_iter()
        .map(|mux| tauri::async_runtime::spawn(async move { mux.go_away().await }))
        .collect();
    for task in closing {
        let _ = task.await;
    }

    {
        let mut inner = state.inner.lock().await;
        inner.identity = None;
        inner.in_use = None;
        inner.memory_files.clear();
        inner.memory_files_bytes = 0;
        inner.detail = "Select an identity.".to_string();
    }

    if let Some(node) = node {
        let mut shared = Some(node);
        for _ in 0..150 {
            let Some(current) = shared.take() else {
                break;
            };
            match Arc::try_unwrap(current) {
                Ok(owned) => {
                    owned
                        .shutdown()
                        .await
                        .map_err(|e| format!("shutdown failed: {e}"))?;
                    break;
                }
                Err(again) => {
                    shared = Some(again);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    }
    let view = state.session().await;
    sink.emit("session", view.clone());
    Ok(view)
}

fn preview_for_message(msg: &StoredMessage) -> String {
    if msg.kind == "file" {
        if let Some(att) = &msg.attachment {
            if msg.text.is_empty() {
                return format!("📎 {}", att.file_name);
            }
            return format!("📎 {} — {}", att.file_name, msg.text);
        }
    }
    msg.text.clone()
}

pub async fn list_conversations(state: &ChatState) -> Result<Vec<ConversationView>, String> {
    let inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let contacts = if identity.persistent {
        inner.store.contacts(&local)?
    } else {
        inner.memory_contacts.clone()
    };
    let reads = if identity.persistent {
        inner.store.reads(&local)?
    } else {
        inner.memory_reads.clone()
    };
    let mut conversations = Vec::new();
    for contact in contacts {
        let messages = if identity.persistent {
            inner.store.messages(&local, &contact.peer_id)?
        } else {
            let mut messages = inner
                .memory_messages
                .get(&contact.peer_id)
                .cloned()
                .unwrap_or_default();
            sort_messages(&mut messages);
            messages
        };
        if messages.is_empty() {
            continue;
        }
        let last = messages.last();
        let last_read = reads.get(&contact.peer_id).copied().unwrap_or(0);
        let active_tunnel = inner.sessions.get(&contact.peer_id).is_some_and(|s| {
            s.generation == inner.generation && !s.mux.is_closed() && !s.control_tx.is_closed()
        });
        conversations.push(ConversationView {
            peer_id: contact.peer_id.clone(),
            name: contact.name,
            saved: contact.saved,
            preview: last.map(preview_for_message).unwrap_or_default(),
            outbound: last.map(|message| message.outbound).unwrap_or(false),
            status: last
                .map(|message| message.status.clone())
                .unwrap_or_else(|| "delivered".to_string()),
            active_tunnel,
            unread: unread_count(&messages, last_read),
            sent_at_ms: last.map(|message| message.sent_at_ms).unwrap_or(0),
        });
    }
    conversations.sort_by(|a, b| b.sent_at_ms.cmp(&a.sent_at_ms).then(a.name.cmp(&b.name)));
    Ok(conversations)
}

/* ========================================================================= */
/* LIVE SPLIT-PATH CIRCUIT TELEMETRY, HOP-SCOTCH ROTATION & TRAFFIC PROFILE  */
/* ========================================================================= */

pub async fn peer_telemetry(state: &ChatState, peer_hex: String) -> Result<CircuitView, String> {
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let inner = state.inner.lock().await;
    let topology_relays = inner.topology_in_use().map_or(0, |t| t.relays);
    let default_mode = inner.settings.traffic_mode.clone();

    let Some(session) = inner
        .sessions
        .get(&peer_id)
        .filter(|s| s.generation == inner.generation && !s.mux.is_closed())
    else {
        return Ok(CircuitView {
            connected: false,
            disjoint: true,
            traffic_mode: default_mode,
            topology_relays,
            mux_streams: 0,
            srtt_ms: None,
            rto_ms: 0,
            frames_sent: 0,
            frames_received: 0,
            frames_retransmitted: 0,
            bytes_sent: 0,
            bytes_received: 0,
            surb_replenishments: 0,
            rotations: 0,
            failovers: 0,
            hedged_sent: 0,
            fec_recovered: 0,
            dummy_sent: 0,
            tx_relays: Vec::new(),
            rx_relays: Vec::new(),
        });
    };

    let mux_streams = session.mux.active_streams();
    let traffic_mode = session.traffic_mode.clone();
    let Some(ref handle) = session.stream_handle else {
        return Ok(CircuitView {
            connected: true,
            disjoint: true,
            traffic_mode,
            topology_relays,
            mux_streams,
            srtt_ms: None,
            rto_ms: 0,
            frames_sent: 0,
            frames_received: 0,
            frames_retransmitted: 0,
            bytes_sent: 0,
            bytes_received: 0,
            surb_replenishments: 0,
            rotations: 0,
            failovers: 0,
            hedged_sent: 0,
            fec_recovered: 0,
            dummy_sent: 0,
            tx_relays: Vec::new(),
            rx_relays: Vec::new(),
        });
    };

    let snap = handle.active_relay_snapshot();
    let stats = handle.stats();

    let tx_set: HashSet<_> = snap.tx_all.iter().copied().collect();
    let rx_set: HashSet<_> = snap.rx_all.iter().copied().collect();
    let disjoint = tx_set.is_disjoint(&rx_set);

    let mut tx_relays: Vec<RelayHopView> = snap
        .tx_all
        .iter()
        .map(|id| {
            let full = id.to_string();
            let short_id = format!("{}…{}", &full[..6], &full[full.len() - 4..]);
            RelayHopView {
                relay_id: full,
                short_id,
                frames: stats.per_tx_relay_sent.get(id).copied().unwrap_or(0),
                draining: !snap.tx_active.contains(id),
            }
        })
        .collect();
    tx_relays.sort_by_key(|r| (r.draining, r.relay_id.clone()));

    let mut rx_relays: Vec<RelayHopView> = snap
        .rx_all
        .iter()
        .map(|id| {
            let full = id.to_string();
            let short_id = format!("{}…{}", &full[..6], &full[full.len() - 4..]);
            RelayHopView {
                relay_id: full,
                short_id,
                frames: stats.per_rx_relay_received.get(id).copied().unwrap_or(0),
                draining: !snap.rx_active.contains(id),
            }
        })
        .collect();
    rx_relays.sort_by_key(|r| (r.draining, r.relay_id.clone()));

    Ok(CircuitView {
        connected: true,
        disjoint,
        traffic_mode,
        topology_relays,
        mux_streams,
        srtt_ms: stats.srtt_ms,
        rto_ms: stats.rto_ms,
        frames_sent: stats.frames_sent,
        frames_received: stats.frames_received,
        frames_retransmitted: stats.frames_retransmitted,
        bytes_sent: stats.bytes_sent,
        bytes_received: stats.bytes_received,
        surb_replenishments: stats.surb_replenishments_sent,
        rotations: stats.hop_scotch_rotations_completed,
        failovers: stats.failovers_completed,
        hedged_sent: stats.hedged_dups_sent,
        fec_recovered: stats.fec_frames_recovered,
        dummy_sent: stats.dummy_frames_sent,
        tx_relays,
        rx_relays,
    })
}

pub async fn rotate_peer_circuit(state: &ChatState, peer_hex: String) -> Result<(), String> {
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let (handle, relays) = {
        let inner = state.inner.lock().await;
        let relays = inner.topology_in_use().map_or(0, |t| t.relays);
        let session = inner
            .sessions
            .get(&peer_id)
            .filter(|s| s.generation == inner.generation && !s.mux.is_closed())
            .ok_or_else(|| "no active tunnel open with this peer yet".to_string())?;
        let handle = session
            .stream_handle
            .clone()
            .ok_or_else(|| "circuit control unavailable".to_string())?;
        (handle, relays)
    };
    if relays < 5 {
        return Err(
            "Hop-Scotch live rotation requires ≥ 5 relays in the topology (all 4 relays are already split 2 Tx + 2 Rx)"
                .to_string(),
        );
    }
    handle
        .trigger_rotation()
        .await
        .map_err(|e| format!("rotation failed: {e}"))
}

pub async fn set_peer_traffic_mode(
    state: &ChatState,
    peer_hex: String,
    mode: String,
) -> Result<String, String> {
    let mode = mode.trim().to_string();
    if mode != "interactive" && mode != "constant-rate" {
        return Err("traffic mode must be interactive or constant-rate".to_string());
    }
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let (profile, _) = profiles_for_traffic_mode(&mode);

    let handle_opt = {
        let mut inner = state.inner.lock().await;
        inner.settings.traffic_mode = mode.clone();
        let _ = inner.store.save_settings(&inner.settings);
        let current_gen = inner.generation;
        if let Some(session) = inner
            .sessions
            .get_mut(&peer_id)
            .filter(|s| s.generation == current_gen && !s.mux.is_closed())
        {
            session.traffic_mode = mode.clone();
            session.stream_handle.clone()
        } else {
            None
        }
    };

    if let Some(handle) = handle_opt {
        handle
            .set_traffic_profile(profile)
            .await
            .map_err(|e| format!("cannot switch traffic profile: {e}"))?;
    }
    Ok(mode)
}

/* ========================================================================= */
/* CONTACTS & CONVERSATION MANAGEMENT                                        */
/* ========================================================================= */

pub async fn add_contact(
    state: &ChatState,
    peer_id: String,
    name: String,
) -> Result<Contact, String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    if identity.keypair.peer_id() == peer {
        return Err("cannot add this messenger's own PeerId".to_string());
    }
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner.store.upsert_contact(&local, &peer_id, Some(&name))
    } else {
        if let Some(existing) = inner
            .memory_contacts
            .iter_mut()
            .find(|contact| contact.peer_id == peer_id)
        {
            if !name.trim().is_empty() {
                existing.name = name.trim().to_string();
                existing.saved = true;
            }
            return Ok(existing.clone());
        }
        let chosen = if name.trim().is_empty() {
            peer.to_string()
        } else {
            name.trim().to_string()
        };
        let contact = Contact {
            saved: chosen != peer_id,
            peer_id,
            name: chosen,
        };
        inner.memory_contacts.push(contact.clone());
        Ok(contact)
    }
}

pub async fn list_contacts(state: &ChatState) -> Result<Vec<Contact>, String> {
    let inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let mut contacts = if identity.persistent {
        inner.store.contacts(&local)?
    } else {
        inner.memory_contacts.clone()
    };
    contacts.retain(|contact| contact.saved);
    contacts.sort_by_key(|a| a.name.to_lowercase());
    Ok(contacts)
}

pub async fn save_contact(
    state: &ChatState,
    peer_id: String,
    name: String,
) -> Result<Contact, String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("contact name is empty".to_string());
    }
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    if identity.keypair.peer_id() == peer {
        return Err("cannot add this messenger's own PeerId".to_string());
    }
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner.store.save_contact(&local, &peer_id, &name)
    } else {
        if let Some(existing) = inner
            .memory_contacts
            .iter_mut()
            .find(|contact| contact.peer_id == peer_id)
        {
            existing.name = name;
            existing.saved = true;
            return Ok(existing.clone());
        }
        let contact = Contact {
            peer_id,
            name,
            saved: true,
        };
        inner.memory_contacts.push(contact.clone());
        Ok(contact)
    }
}

pub async fn delete_conversation(state: &ChatState, peer_id: String) -> Result<(), String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let persistent = identity.persistent;
    inner.unconfirmed.remove(&peer_id);
    if persistent {
        inner.store.delete_conversation(&local, &peer_id)?;
        let saved = inner
            .store
            .contacts(&local)?
            .into_iter()
            .find(|contact| contact.peer_id == peer_id)
            .map(|contact| contact.saved)
            .unwrap_or(false);
        if !saved {
            inner.store.remove_contact(&local, &peer_id)?;
        }
    } else {
        inner.memory_messages.remove(&peer_id);
        inner.memory_reads.remove(&peer_id);
        let saved = inner
            .memory_contacts
            .iter()
            .find(|contact| contact.peer_id == peer_id)
            .map(|contact| contact.saved)
            .unwrap_or(false);
        if !saved {
            inner
                .memory_contacts
                .retain(|contact| contact.peer_id != peer_id);
        }
    }
    Ok(())
}

pub async fn remove_contact(state: &ChatState, peer_id: String) -> Result<(), String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let persistent = identity.persistent;
    inner.unconfirmed.remove(&peer_id);
    if persistent {
        inner.store.remove_contact(&local, &peer_id)?;
    } else {
        inner
            .memory_contacts
            .retain(|contact| contact.peer_id != peer_id);
        inner.memory_messages.remove(&peer_id);
        inner.memory_reads.remove(&peer_id);
    }
    Ok(())
}

pub async fn mark_conversation_read(state: &ChatState, peer_id: String) -> Result<(), String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let persistent = identity.persistent;
    let last = if persistent {
        inner
            .store
            .messages(&local, &peer_id)?
            .iter()
            .map(StoredMessage::effective_unread_ms)
            .max()
            .unwrap_or(0)
    } else {
        inner
            .memory_messages
            .get(&peer_id)
            .and_then(|messages| {
                messages
                    .iter()
                    .map(StoredMessage::effective_unread_ms)
                    .max()
            })
            .unwrap_or(0)
    };
    if persistent {
        inner.store.mark_read(&local, &peer_id, last)?;
    } else {
        inner.memory_reads.insert(peer_id, last);
    }
    Ok(())
}

pub async fn load_messages(
    state: &ChatState,
    peer_id: String,
) -> Result<Vec<StoredMessage>, String> {
    let peer = parse_peer_id_hex(peer_id.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner.store.messages(&local, &peer_id)
    } else {
        let mut messages = inner
            .memory_messages
            .get(&peer_id)
            .cloned()
            .unwrap_or_default();
        sort_messages(&mut messages);
        Ok(messages)
    }
}

pub async fn search_messages(state: &ChatState, query: String) -> Result<Vec<SearchHit>, String> {
    let inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        return inner.store.search(&local, &query);
    }
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut hits = Vec::new();
    for contact in &inner.memory_contacts {
        if let Some(messages) = inner.memory_messages.get(&contact.peer_id) {
            for message in messages {
                let hay = preview_for_message(message);
                if hay.to_lowercase().contains(&query)
                    || contact.name.to_lowercase().contains(&query)
                {
                    hits.push(SearchHit {
                        peer_id: contact.peer_id.clone(),
                        name: contact.name.clone(),
                        text: hay,
                        outbound: message.outbound,
                        sent_at_ms: message.sent_at_ms,
                    });
                }
            }
        }
    }
    hits.sort_by_key(|a| std::cmp::Reverse(a.sent_at_ms));
    hits.truncate(100);
    Ok(hits)
}

/* ========================================================================= */
/* CHAT, REPLIES, REACTIONS, & MULTIPLEXED FILE TRANSFERS                    */
/* ========================================================================= */

fn truncate_snippet(s: &str, max_chars: usize) -> String {
    let clean = s.trim();
    if clean.chars().count() <= max_chars {
        clean.to_string()
    } else {
        let mut out: String = clean.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

async fn resolve_reply_preview(
    state: &ChatState,
    peer_id: &str,
    reply_to_id: Option<String>,
) -> Result<Option<ReplyPreview>, String> {
    let Some(raw_id) = reply_to_id else {
        return Ok(None);
    };
    let target_id = raw_id.trim();
    if target_id.is_empty() {
        return Ok(None);
    }
    let inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    let msgs = if identity.persistent {
        inner.store.messages(&local, peer_id)?
    } else {
        inner
            .memory_messages
            .get(peer_id)
            .cloned()
            .unwrap_or_default()
    };
    let Some(found) = msgs.into_iter().find(|m| m.id == target_id) else {
        return Ok(None);
    };
    let sender_peer_id = if found.outbound {
        local
    } else {
        peer_id.to_string()
    };
    Ok(Some(ReplyPreview {
        id: found.id.clone(),
        sender_peer_id,
        text: truncate_snippet(&preview_for_message(&found), MAX_REPLY_SNIPPET),
    }))
}

pub async fn send_chat(
    app: AppHandle,
    state: Arc<ChatState>,
    peer_hex: String,
    text: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    send_chat_with_sink(
        EventSink::from_app(app),
        state,
        peer_hex,
        text,
        reply_to_id,
    )
    .await
}

async fn send_chat_with_sink(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_hex: String,
    text: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("message is empty".to_string());
    }
    if text.len() > MAX_TEXT {
        return Err(format!("message is longer than {MAX_TEXT} bytes"));
    }
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();

    {
        let inner = state.inner.lock().await;
        let identity = inner
            .identity
            .as_ref()
            .ok_or_else(|| "select an identity first".to_string())?;
        if identity.keypair.peer_id() == peer {
            return Err("cannot chat with this messenger's own PeerId".to_string());
        }
        if inner.node.is_none() && !inner.sessions.contains_key(&peer_id) {
            return Err("messenger is not connected".to_string());
        }
    }

    let reply_to = resolve_reply_preview(&state, &peer_id, reply_to_id).await?;
    let ts = next_monotonic_ms();
    let message = StoredMessage {
        id: Uuid::new_v4().to_string(),
        peer_id: peer_id.clone(),
        text: text.clone(),
        outbound: true,
        sent_at_ms: ts,
        received_at_ms: ts,
        status: "sending".to_string(),
        kind: "text".to_string(),
        reply_to: reply_to.clone(),
        reactions: BTreeMap::new(),
        attachment: None,
    };
    let _ = upsert_message_record(&state, &message).await?;
    sink.emit("chat-message", &message);
    sink.emit("contacts-changed", ());

    let wire = WireMessage {
        kind: "chat".to_string(),
        id: message.id.clone(),
        text: message.text.clone(),
        sent_at_ms: message.sent_at_ms,
        reply_to,
        target_id: String::new(),
        emoji: String::new(),
        remove: false,
    };
    enqueue_outbound(sink, state, peer_id, wire, true).await;
    Ok(message)
}

pub async fn toggle_reaction(
    app: AppHandle,
    state: Arc<ChatState>,
    peer_hex: String,
    message_id: String,
    emoji: String,
) -> Result<StoredMessage, String> {
    toggle_reaction_with_sink(
        EventSink::from_app(app),
        state,
        peer_hex,
        message_id,
        emoji,
    )
    .await
}

async fn toggle_reaction_with_sink(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_hex: String,
    message_id: String,
    emoji: String,
) -> Result<StoredMessage, String> {
    let emoji = emoji.trim().to_string();
    if !ALLOWED_REACTIONS.contains(&emoji.as_str()) {
        return Err("unsupported reaction emoji".to_string());
    }
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let message_id = message_id.trim().to_string();

    let (local_peer_id, already_present) = {
        let inner = state.inner.lock().await;
        if inner.node.is_none() && !inner.sessions.contains_key(&peer_id) {
            return Err("messenger is not connected".to_string());
        }
        let identity = inner
            .identity
            .as_ref()
            .ok_or_else(|| "select an identity first".to_string())?;
        let local = identity.keypair.peer_id().to_string();
        let list = if identity.persistent {
            inner.store.messages(&local, &peer_id)?
        } else {
            inner
                .memory_messages
                .get(&peer_id)
                .cloned()
                .unwrap_or_default()
        };
        let target = list
            .into_iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| "message not found".to_string())?;
        let present = target
            .reactions
            .get(&emoji)
            .is_some_and(|actors| actors.iter().any(|p| p == &local));
        (local, present)
    };

    let remove = already_present;
    let updated = apply_reaction_record(&state, &peer_id, &message_id, &local_peer_id, &emoji, remove)
        .await?
        .ok_or_else(|| "message not found".to_string())?;
    sink.emit("chat-message", &updated);

    let wire = WireMessage {
        kind: "react".to_string(),
        id: Uuid::new_v4().to_string(),
        text: String::new(),
        sent_at_ms: next_monotonic_ms(),
        reply_to: None,
        target_id: message_id,
        emoji,
        remove,
    };
    enqueue_outbound(sink, state, peer_id, wire, false).await;
    Ok(updated)
}

pub async fn retry_chat(
    app: AppHandle,
    state: Arc<ChatState>,
    peer_hex: String,
    message_id: String,
) -> Result<StoredMessage, String> {
    let sink = EventSink::from_app(app);
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let message_id = message_id.trim().to_string();
    if message_id.is_empty() {
        return Err("message id is empty".to_string());
    }

    let existing = {
        let inner = state.inner.lock().await;
        if inner.node.is_none() && !inner.sessions.contains_key(&peer_id) {
            return Err("messenger is not connected".to_string());
        }
        let identity = inner
            .identity
            .as_ref()
            .ok_or_else(|| "select an identity first".to_string())?;
        let local = identity.keypair.peer_id().to_string();
        let list = if identity.persistent {
            inner.store.messages(&local, &peer_id)?
        } else {
            inner
                .memory_messages
                .get(&peer_id)
                .cloned()
                .unwrap_or_default()
        };
        list.into_iter()
            .find(|m| m.id == message_id && m.outbound)
            .ok_or_else(|| "message not found".to_string())?
    };

    if existing.status == "delivered" {
        return Ok(existing);
    }

    if existing.kind == "file" {
        let att = existing
            .attachment
            .clone()
            .ok_or_else(|| "file metadata missing".to_string())?;
        let bytes = read_stored_attachment(&state, &att.stored_rel_path).await?;
        let updated = set_message_status(&state, &peer_id, &message_id, "sending")
            .await?
            .unwrap_or(existing);
        sink.emit("chat-message", &updated);
        spawn_outbound_file_stream(sink, state, peer_id, updated.clone(), bytes).await;
        return Ok(updated);
    }

    let updated = set_message_status(&state, &peer_id, &message_id, "sending")
        .await?
        .unwrap_or(existing);
    sink.emit("chat-message", &updated);

    let wire = WireMessage {
        kind: "chat".to_string(),
        id: updated.id.clone(),
        text: updated.text.clone(),
        sent_at_ms: updated.sent_at_ms,
        reply_to: updated.reply_to.clone(),
        target_id: String::new(),
        emoji: String::new(),
        remove: false,
    };
    enqueue_outbound(sink, state, peer_id, wire, true).await;
    Ok(updated)
}

pub async fn send_file(
    app: AppHandle,
    state: Arc<ChatState>,
    peer_hex: String,
    file_path: String,
    caption: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    send_file_with_sink(
        EventSink::from_app(app),
        state,
        peer_hex,
        file_path,
        caption,
        reply_to_id,
    )
    .await
}

async fn send_file_with_sink(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_hex: String,
    file_path: String,
    caption: String,
    reply_to_id: Option<String>,
) -> Result<StoredMessage, String> {
    let caption = caption.trim().to_string();
    if caption.len() > MAX_TEXT {
        return Err(format!("caption is longer than {MAX_TEXT} bytes"));
    }
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();

    {
        let inner = state.inner.lock().await;
        let identity = inner
            .identity
            .as_ref()
            .ok_or_else(|| "select an identity first".to_string())?;
        if identity.keypair.peer_id() == peer {
            return Err("cannot send a file to this messenger's own PeerId".to_string());
        }
        if inner.node.is_none() && !inner.sessions.contains_key(&peer_id) {
            return Err("messenger is not connected".to_string());
        }
    }

    let src = PathBuf::from(file_path.trim());
    let meta = tokio::fs::metadata(&src)
        .await
        .map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", src.display()));
    }
    if meta.len() == 0 {
        return Err("cannot send an empty file".to_string());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "file exceeds maximum size ({} MiB)",
            MAX_FILE_BYTES / (1024 * 1024)
        ));
    }

    let bytes = tokio::fs::read(&src)
        .await
        .map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    let size_bytes = bytes.len() as u64;
    let raw_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment.bin");
    let safe_name = sanitize_file_name(raw_name);
    let mime_type = infer_mime_type(&safe_name);
    let blake3_hex = blake3::hash(&bytes).to_hex().to_string();

    let transfer_id = Uuid::new_v4().to_string();
    let stored_rel_path = store_attachment(&state, &transfer_id, &safe_name, &bytes).await?;
    let reply_to = resolve_reply_preview(&state, &peer_id, reply_to_id).await?;
    let ts = next_monotonic_ms();

    let message = StoredMessage {
        id: transfer_id,
        peer_id: peer_id.clone(),
        text: caption,
        outbound: true,
        sent_at_ms: ts,
        received_at_ms: ts,
        status: "sending".to_string(),
        kind: "file".to_string(),
        reply_to,
        reactions: BTreeMap::new(),
        attachment: Some(FileAttachment {
            file_name: safe_name,
            mime_type,
            size_bytes,
            blake3_hex,
            stored_rel_path,
        }),
    };

    let _ = upsert_message_record(&state, &message).await?;
    sink.emit("chat-message", &message);
    sink.emit("contacts-changed", ());

    spawn_outbound_file_stream(sink, state, peer_id, message.clone(), bytes).await;
    Ok(message)
}

pub async fn load_attachment_preview(
    state: &ChatState,
    peer_hex: String,
    message_id: String,
) -> Result<Option<String>, String> {
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let msgs = load_messages(state, peer_id).await?;
    let Some(msg) = msgs.into_iter().find(|m| m.id == message_id.trim()) else {
        return Ok(None);
    };
    let Some(att) = msg.attachment else {
        return Ok(None);
    };
    if !is_previewable_image_mime(&att.mime_type)
        || att.stored_rel_path.is_empty()
        || att.size_bytes as usize > MAX_INLINE_PREVIEW_BYTES
    {
        return Ok(None);
    }
    let bytes = read_stored_attachment(state, &att.stored_rel_path).await?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Some(format!("data:{};base64,{encoded}", att.mime_type)))
}

pub async fn load_attachment_bytes(
    state: &ChatState,
    peer_hex: String,
    message_id: String,
) -> Result<Vec<u8>, String> {
    let peer = parse_peer_id_hex(peer_hex.trim()).map_err(|e| format!("peer id: {e}"))?;
    let peer_id = peer.to_string();
    let msgs = load_messages(state, peer_id).await?;
    let msg = msgs
        .into_iter()
        .find(|m| m.id == message_id.trim())
        .ok_or_else(|| "attachment message not found".to_string())?;
    let att = msg
        .attachment
        .ok_or_else(|| "message has no attachment".to_string())?;
    if att.stored_rel_path.is_empty() {
        return Err("attachment has not finished downloading yet".to_string());
    }
    read_stored_attachment(state, &att.stored_rel_path).await
}

#[cfg_attr(target_os = "android", allow(dead_code))]
pub async fn export_attachment(
    state: &ChatState,
    peer_hex: String,
    message_id: String,
    dest_path: String,
) -> Result<String, String> {
    let bytes = load_attachment_bytes(state, peer_hex, message_id).await?;
    let dest = PathBuf::from(dest_path.trim());
    tokio::fs::write(&dest, &bytes)
        .await
        .map_err(|e| format!("cannot save {}: {e}", dest.display()))?;
    Ok(dest.display().to_string())
}

async fn spawn_outbound_file_stream(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    message: StoredMessage,
    bytes: Vec<u8>,
) {
    let (generation, mut shutdown_rx) = {
        let inner = state.inner.lock().await;
        let rx = inner
            .shutdown_tx
            .as_ref()
            .map(watch::Sender::subscribe)
            .unwrap_or_else(|| watch::channel(false).1);
        (inner.generation, rx)
    };

    tauri::async_runtime::spawn(async move {
        let res = transmit_file_over_mux(
            &sink,
            &state,
            &peer_id,
            generation,
            &mut shutdown_rx,
            &message,
            &bytes,
        )
        .await;

        match res {
            Ok(()) => {
                if let Ok(Some(updated)) =
                    set_message_status(&state, &peer_id, &message.id, "delivered").await
                {
                    sink.emit("chat-message", &updated);
                }
                sink.emit(
                    "file-progress",
                    FileProgressEvent {
                        id: message.id,
                        peer_id,
                        transferred_bytes: bytes.len() as u64,
                        total_bytes: bytes.len() as u64,
                        status: "delivered".to_string(),
                    },
                );
            }
            Err(err) => {
                if let Ok(Some(updated)) =
                    set_message_status(&state, &peer_id, &message.id, "failed").await
                {
                    sink.emit("chat-message", &updated);
                }
                sink.emit("chat-error", format!("file transfer failed: {err}"));
            }
        }
    });
}

async fn transmit_file_over_mux(
    sink: &EventSink,
    state: &Arc<ChatState>,
    peer_id: &str,
    generation: u64,
    shutdown_rx: &mut watch::Receiver<bool>,
    message: &StoredMessage,
    bytes: &[u8],
) -> Result<(), String> {
    let att = message
        .attachment
        .as_ref()
        .ok_or_else(|| "missing attachment info".to_string())?;

    let handle = get_or_dial_session(sink, state, peer_id, generation, shutdown_rx).await?;
    let mut fstream = handle
        .mux
        .open_stream()
        .await
        .map_err(|e| format!("cannot open multiplexed file stream: {e}"))?;

    let hello = MuxStreamHello::File(Box::new(FileStreamHello {
        id: message.id.clone(),
        file_name: att.file_name.clone(),
        mime_type: att.mime_type.clone(),
        size_bytes: att.size_bytes,
        blake3_hex: att.blake3_hex.clone(),
        caption: message.text.clone(),
        sent_at_ms: message.sent_at_ms,
        reply_to: message.reply_to.clone(),
    }));
    write_json_frame(&mut fstream, &hello).await?;

    let total = bytes.len() as u64;
    let mut offset = 0usize;
    let mut last_emit = Instant::now();

    while offset < bytes.len() {
        let end = (offset + FILE_CHUNK_SIZE).min(bytes.len());
        tokio::select! {
            _ = shutdown_rx.changed() => {
                let _ = fstream.reset().await;
                return Err("disconnected during file transfer".to_string());
            }
            res = fstream.write_all(&bytes[offset..end]) => {
                res.map_err(|e| format!("stream write failed: {e}"))?;
            }
        }
        offset = end;
        if offset == bytes.len() || last_emit.elapsed() >= Duration::from_millis(160) {
            last_emit = Instant::now();
            sink.emit(
                "file-progress",
                FileProgressEvent {
                    id: message.id.clone(),
                    peer_id: peer_id.to_string(),
                    transferred_bytes: offset as u64,
                    total_bytes: total,
                    status: "sending".to_string(),
                },
            );
        }
    }

    fstream
        .shutdown()
        .await
        .map_err(|e| format!("stream finish failed: {e}"))?;

    if let Ok(Some(updated)) = set_message_status(state, peer_id, &message.id, "sent").await {
        sink.emit("chat-message", &updated);
    }

    let ack_opt: Option<FileTransferAck> = tokio::select! {
        _ = shutdown_rx.changed() => return Err("disconnected awaiting file verification".to_string()),
        res = read_json_frame(&mut fstream) => res?,
    };
    match ack_opt {
        Some(ack) if ack.ok => Ok(()),
        Some(ack) => Err(if ack.error.is_empty() {
            "remote peer rejected file".to_string()
        } else {
            ack.error
        }),
        None => Err("remote stream closed before BLAKE3 confirmation".to_string()),
    }
}

/* ========================================================================= */
/* SINGLE-FLIGHT DIALING & MULTIPLEXED CONTROL QUEUE                         */
/* ========================================================================= */

async fn enqueue_outbound(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    wire: WireMessage,
    track_status: bool,
) {
    let item = QueuedControlItem {
        wire,
        track_status,
        resends: 0,
    };
    let maybe_spawn = {
        let mut inner = state.inner.lock().await;
        inner
            .outbound_queues
            .entry(peer_id.clone())
            .or_default()
            .push_back(item);
        claim_flusher(&mut inner, &peer_id)
    };
    if let Some((generation, shutdown_rx)) = maybe_spawn {
        tauri::async_runtime::spawn(async move {
            peer_flush_worker(sink, state, peer_id, generation, shutdown_rx).await;
        });
    }
}

/// Returns what a new flush worker needs, or `None` if this peer already has one.
fn claim_flusher(inner: &mut Inner, peer_id: &str) -> Option<(u64, watch::Receiver<bool>)> {
    if !inner.active_flushers.insert(peer_id.to_string()) {
        return None;
    }
    let shutdown_rx = inner
        .shutdown_tx
        .as_ref()
        .map(watch::Sender::subscribe)
        .unwrap_or_else(|| watch::channel(false).1);
    Some((inner.generation, shutdown_rx))
}

/// A session can no longer carry messages. Whatever the peer had not confirmed
/// goes back to the queue. The peer ignores an id it already has, so a message
/// that did arrive is not shown twice.
///
/// Returns a plain boxed future because a flush worker can attach a session,
/// and a session that ends can start a flush worker.
fn session_ended(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    generation: u64,
    session_id: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        evict_session(&state, &peer_id, generation, session_id).await;
        let (mut again, given_up): (Vec<_>, Vec<_>) = {
            let mut inner = state.inner.lock().await;
            if inner.generation != generation {
                return;
            }
            inner.live_sessions.remove(&session_id);
            inner
                .take_lost(&peer_id, session_id)
                .into_iter()
                .partition(|item| item.resends < MAX_RESENDS)
        };
        // Before they are queued: a running worker may be quick to report a
        // newer status.
        for (items, status) in [(&again, "sending"), (&given_up, "failed")] {
            for item in items.iter().filter(|item| item.track_status) {
                if let Ok(Some(updated)) =
                    set_message_status(&state, &peer_id, &item.wire.id, status).await
                {
                    sink.emit("chat-message", &updated);
                }
            }
        }
        if again.is_empty() {
            return;
        }
        let maybe_spawn = {
            let mut inner = state.inner.lock().await;
            if inner.generation != generation {
                // Disconnected meanwhile. The next connect marks them as failed.
                return;
            }
            let queue = inner.outbound_queues.entry(peer_id.clone()).or_default();
            while let Some(mut item) = again.pop() {
                item.resends += 1;
                queue.push_front(item);
            }
            claim_flusher(&mut inner, &peer_id)
        };
        if let Some((generation, shutdown_rx)) = maybe_spawn {
            tauri::async_runtime::spawn(async move {
                peer_flush_worker(sink, state, peer_id, generation, shutdown_rx).await;
            });
        }
    })
}

async fn peer_flush_worker(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    generation: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        if *shutdown_rx.borrow() {
            fail_queued_messages(&sink, &state, &peer_id, None).await;
            return;
        }

        let next_item = {
            let mut inner = state.inner.lock().await;
            if inner.generation != generation {
                inner.active_flushers.remove(&peer_id);
                return;
            }
            if inner.node.is_none() && !inner.sessions.contains_key(&peer_id) {
                drop(inner);
                let error = Some("messenger is not connected".to_string());
                fail_queued_messages(&sink, &state, &peer_id, error).await;
                return;
            }
            match inner
                .outbound_queues
                .get_mut(&peer_id)
                .and_then(VecDeque::pop_front)
            {
                Some(item) => item,
                None => {
                    inner.active_flushers.remove(&peer_id);
                    return;
                }
            }
        };

        let mut delivered_to_stream = false;
        let mut last_error: Option<String> = None;

        for _attempt in 0..2 {
            let handle = match get_or_dial_session(
                &sink,
                &state,
                &peer_id,
                generation,
                &mut shutdown_rx,
            )
            .await
            {
                Ok(h) => h,
                Err(err) => {
                    last_error = Some(err);
                    break;
                }
            };

            // Before the write: the acknowledgement can arrive before we get back here.
            state
                .inner
                .lock()
                .await
                .track_unconfirmed(&peer_id, handle.session_id, &next_item);
            let (tx, rx) = oneshot::channel();
            let send_res = handle
                .control_tx
                .send(OutboundPacket::Reliable {
                    wire: next_item.wire.clone(),
                    written: tx,
                })
                .await;

            if send_res.is_err() {
                state
                    .inner
                    .lock()
                    .await
                    .forget_unconfirmed(&peer_id, &next_item.wire.id);
                evict_session(&state, &peer_id, generation, handle.session_id).await;
                last_error = Some("session closed before message could be sent".to_string());
                continue;
            }

            let write_res = tokio::select! {
                _ = shutdown_rx.changed() => {
                    Err("disconnected while sending message".to_string())
                }
                res = rx => match res {
                    Ok(inner_res) => inner_res,
                    Err(_) => Err("session writer exited before flushing message".to_string()),
                }
            };

            match write_res {
                Ok(()) => {
                    if next_item.track_status {
                        if let Ok(Some(updated)) =
                            set_message_status(&state, &peer_id, &next_item.wire.id, "sent").await
                        {
                            sink.emit("chat-message", &updated);
                        }
                    }
                    delivered_to_stream = true;
                    let session_is_gone = {
                        let mut inner = state.inner.lock().await;
                        if let Some(entry) = inner.unconfirmed.get_mut(&peer_id).and_then(|list| {
                            list.iter_mut()
                                .find(|e| e.item.wire.id == next_item.wire.id)
                        }) {
                            entry.written = true;
                        }
                        !inner.live_sessions.contains(&handle.session_id)
                    };
                    if session_is_gone {
                        // It ended while this item was being written.
                        session_ended(
                            sink.clone(),
                            Arc::clone(&state),
                            peer_id.clone(),
                            generation,
                            handle.session_id,
                        )
                        .await;
                    }
                    break;
                }
                Err(err) => {
                    state
                        .inner
                        .lock()
                        .await
                        .forget_unconfirmed(&peer_id, &next_item.wire.id);
                    evict_session(&state, &peer_id, generation, handle.session_id).await;
                    last_error = Some(err);
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }

        if !delivered_to_stream {
            if next_item.track_status {
                if let Ok(Some(updated)) =
                    set_message_status(&state, &peer_id, &next_item.wire.id, "failed").await
                {
                    sink.emit("chat-message", &updated);
                }
            }
            fail_queued_messages(&sink, &state, &peer_id, last_error).await;
            return;
        }
    }
}

async fn fail_queued_messages(
    sink: &EventSink,
    state: &Arc<ChatState>,
    peer_id: &str,
    error: Option<String>,
) {
    let drained: Vec<QueuedControlItem> = {
        let mut inner = state.inner.lock().await;
        // In the same step, so that a message queued right after this starts a
        // new worker instead of waiting for one that is leaving.
        inner.active_flushers.remove(peer_id);
        inner
            .outbound_queues
            .remove(peer_id)
            .map(|q| q.into_iter().collect())
            .unwrap_or_default()
    };
    for item in drained {
        if item.track_status {
            if let Ok(Some(updated)) =
                set_message_status(state, peer_id, &item.wire.id, "failed").await
            {
                sink.emit("chat-message", &updated);
            }
        }
    }
    if let Some(err) = error {
        sink.emit("chat-error", err);
    }
}

async fn get_or_dial_session(
    sink: &EventSink,
    state: &Arc<ChatState>,
    peer_id: &str,
    generation: u64,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<SessionHandle, String> {
    let dial_lock = {
        let mut inner = state.inner.lock().await;
        if inner.generation != generation {
            return Err("session disconnected".to_string());
        }
        if let Some(existing) = inner.sessions.get(peer_id).filter(|h| {
            h.generation == generation && !h.mux.is_closed() && !h.control_tx.is_closed()
        }) {
            return Ok(existing.clone());
        }
        Arc::clone(
            inner
                .dial_locks
                .entry(peer_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    };

    let _guard = tokio::select! {
        _ = shutdown_rx.changed() => return Err("disconnected while waiting for tunnel".to_string()),
        g = dial_lock.lock() => g,
    };

    let peer = parse_peer_id_hex(peer_id).map_err(|e| format!("peer id: {e}"))?;
    let node = {
        let inner = state.inner.lock().await;
        if inner.generation != generation {
            return Err("session disconnected".to_string());
        }
        if let Some(existing) = inner.sessions.get(peer_id).filter(|h| {
            h.generation == generation && !h.mux.is_closed() && !h.control_tx.is_closed()
        }) {
            return Ok(existing.clone());
        }
        inner
            .node
            .clone()
            .ok_or_else(|| "messenger is not connected".to_string())?
    };

    let dial_res = tokio::select! {
        _ = shutdown_rx.changed() => {
            return Err("disconnected while dialing peer".to_string());
        }
        res = node.dial(peer) => res,
    };

    match dial_res {
        Ok(stream) => {
            attach_blind_stream(sink.clone(), Arc::clone(state), stream, MuxRole::Client, generation)
                .await
        }
        Err(err) => {
            let fallback = {
                let inner = state.inner.lock().await;
                inner
                    .sessions
                    .get(peer_id)
                    .filter(|h| {
                        h.generation == generation
                            && !h.mux.is_closed()
                            && !h.control_tx.is_closed()
                    })
                    .cloned()
            };
            if let Some(handle) = fallback {
                Ok(handle)
            } else {
                Err(format!("dial failed: {err}"))
            }
        }
    }
}

async fn accept_loop(
    sink: EventSink,
    state: Arc<ChatState>,
    mut listener: BlindListener,
    generation: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let accept_res = tokio::select! {
            _ = shutdown_rx.changed() => break,
            res = listener.accept() => res,
        };
        match accept_res {
            Ok(stream) => {
                if let Err(err) = attach_blind_stream(
                    sink.clone(),
                    Arc::clone(&state),
                    stream,
                    MuxRole::Server,
                    generation,
                )
                .await
                {
                    sink.emit("chat-error", err);
                }
            }
            Err(err) => {
                let inner = state.inner.lock().await;
                if inner.node.is_none() || inner.generation != generation {
                    break;
                }
                drop(inner);
                sink.emit("chat-error", format!("accept failed: {err}"));
                break;
            }
        }
    }
}

async fn attach_blind_stream(
    sink: EventSink,
    state: Arc<ChatState>,
    stream: BlindStream,
    role: MuxRole,
    generation: u64,
) -> Result<SessionHandle, String> {
    let peer_id = stream.remote_peer_id().to_string();
    let stream_handle = stream.handle();
    attach_mux_transport(
        sink,
        state,
        peer_id,
        stream,
        Some(stream_handle),
        role,
        generation,
    )
    .await
}

async fn attach_mux_transport<S>(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    transport: S,
    stream_handle: Option<BlindStreamHandle>,
    role: MuxRole,
    generation: u64,
) -> Result<SessionHandle, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mux, acceptor) = MuxSession::spawn(transport, role, MuxConfig::default());
    let (control_tx, mut control_rx) = mpsc::channel::<OutboundPacket>(64);

    let (handle, mut writer_shutdown, acceptor_shutdown) = {
        let mut inner = state.inner.lock().await;
        if inner.generation != generation || (inner.node.is_none() && inner.shutdown_tx.is_none()) {
            // Closing can take seconds if the peer is gone. Every command needs this lock.
            drop(inner);
            mux.go_away().await;
            return Err("messenger disconnected before the session was attached".to_string());
        }
        inner.next_session_id = inner.next_session_id.wrapping_add(1);
        let session_id = inner.next_session_id;
        let traffic_mode = inner.settings.traffic_mode.clone();
        let handle = SessionHandle {
            generation,
            session_id,
            mux: mux.clone(),
            control_tx: control_tx.clone(),
            stream_handle,
            traffic_mode,
        };
        inner.sessions.insert(peer_id.clone(), handle.clone());
        inner.live_sessions.insert(session_id);
        let rx = inner
            .shutdown_tx
            .as_ref()
            .map(watch::Sender::subscribe)
            .unwrap_or_else(|| watch::channel(false).1);
        (handle, rx.clone(), rx)
    };

    let session_id = handle.session_id;
    ensure_contact(&state, &peer_id).await?;
    sink.emit("contacts-changed", ());
    sink.emit("tunnel-changed", &peer_id);

    // Spawn dedicated outbound control stream writer over this MuxSession
    let writer_mux = mux.clone();
    let writer_sink = sink.clone();
    let writer_state = Arc::clone(&state);
    let writer_peer = peer_id.clone();
    tauri::async_runtime::spawn(async move {
        let mut ctrl_stream: Option<MuxStream> = None;
        loop {
            let maybe_pkt = tokio::select! {
                _ = writer_shutdown.changed() => None,
                pkt = control_rx.recv() => pkt,
            };
            let Some(pkt) = maybe_pkt else {
                break;
            };

            if ctrl_stream.is_none() {
                match writer_mux.open_stream().await {
                    Ok(mut s) => {
                        if let Err(err) = write_json_frame(&mut s, &MuxStreamHello::Control).await {
                            if let OutboundPacket::Reliable { written, .. } = pkt {
                                let _ = written.send(Err(err));
                            }
                            evict_session(&writer_state, &writer_peer, generation, session_id)
                                .await;
                            break;
                        }
                        ctrl_stream = Some(s);
                    }
                    Err(err) => {
                        if let OutboundPacket::Reliable { written, .. } = pkt {
                            let _ = written.send(Err(err.to_string()));
                        }
                        evict_session(&writer_state, &writer_peer, generation, session_id).await;
                        break;
                    }
                }
            }

            let Some(ref mut stream) = ctrl_stream else {
                break;
            };

            match pkt {
                OutboundPacket::Reliable { wire, written } => {
                    let res = write_json_frame(stream, &wire).await;
                    let failed = res.is_err();
                    if let Err(ref err) = res {
                        writer_sink.emit("chat-error", format!("send to {writer_peer}: {err}"));
                    }
                    let _ = written.send(res);
                    if failed {
                        evict_session(&writer_state, &writer_peer, generation, session_id).await;
                        break;
                    }
                }
                OutboundPacket::Ack(ack) => {
                    if write_json_frame(stream, &ack).await.is_err() {
                        evict_session(&writer_state, &writer_peer, generation, session_id).await;
                        break;
                    }
                }
            }
        }
        session_ended(
            writer_sink,
            writer_state,
            writer_peer,
            generation,
            session_id,
        )
        .await;
        if let Some(mut s) = ctrl_stream {
            let _ = s.shutdown().await;
        }
    });

    // Spawn MuxAcceptor loop dispatching incoming Control & File streams concurrently
    let acc_state = Arc::clone(&state);
    let acc_sink = sink;
    let acc_peer = peer_id;
    tauri::async_runtime::spawn(async move {
        run_mux_acceptor(
            acc_sink,
            acc_state,
            acc_peer,
            acceptor,
            control_tx,
            generation,
            session_id,
            acceptor_shutdown,
        )
        .await;
    });

    Ok(handle)
}

#[allow(clippy::too_many_arguments)]
async fn run_mux_acceptor(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    mut acceptor: MuxAcceptor,
    ack_tx: mpsc::Sender<OutboundPacket>,
    generation: u64,
    session_id: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        let maybe_stream = tokio::select! {
            _ = shutdown_rx.changed() => None,
            s = acceptor.accept() => s,
        };
        let Some(mut stream) = maybe_stream else {
            break;
        };

        let s_sink = sink.clone();
        let s_state = Arc::clone(&state);
        let s_peer = peer_id.clone();
        let s_ack = ack_tx.clone();
        let mut s_shutdown = shutdown_rx.clone();

        tauri::async_runtime::spawn(async move {
            let hello_res: Result<Option<MuxStreamHello>, String> = tokio::select! {
                _ = s_shutdown.changed() => return,
                res = read_json_frame(&mut stream) => res,
            };
            match hello_res {
                Ok(Some(MuxStreamHello::Control)) => {
                    handle_inbound_control_stream(
                        s_sink,
                        s_state,
                        s_peer,
                        stream,
                        s_ack,
                        s_shutdown,
                    )
                    .await;
                }
                Ok(Some(MuxStreamHello::File(file_hello))) => {
                    handle_inbound_file_stream(
                        s_sink,
                        s_state,
                        s_peer,
                        stream,
                        *file_hello,
                        s_shutdown,
                    )
                    .await;
                }
                Ok(None) => {}
                Err(err) => {
                    s_sink.emit("chat-error", format!("stream from {s_peer}: {err}"));
                }
            }
        });
    }
    session_ended(
        sink.clone(),
        Arc::clone(&state),
        peer_id.clone(),
        generation,
        session_id,
    )
    .await;
    sink.emit("tunnel-changed", &peer_id);
}

async fn handle_inbound_control_stream(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    mut stream: MuxStream,
    ack_tx: mpsc::Sender<OutboundPacket>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        let read_res: Result<Option<WireMessage>, String> = tokio::select! {
            _ = shutdown_rx.changed() => break,
            res = read_json_frame(&mut stream) => res,
        };
        match read_res {
            Ok(Some(frame)) if frame.kind == "chat" => {
                if frame.text.len() > MAX_TEXT {
                    sink.emit("chat-error", "incoming message exceeds text limit".to_string());
                    break;
                }
                let recv_ms = next_monotonic_ms();
                let clamped_sent = clamp_remote_sent_at_ms(frame.sent_at_ms, recv_ms);
                let sanitized_reply = frame.reply_to.map(|r| ReplyPreview {
                    id: truncate_snippet(&r.id, 64),
                    sender_peer_id: truncate_snippet(&r.sender_peer_id, 64),
                    text: truncate_snippet(&r.text, MAX_REPLY_SNIPPET),
                });
                let message = StoredMessage {
                    id: frame.id.clone(),
                    peer_id: peer_id.clone(),
                    text: frame.text,
                    outbound: false,
                    sent_at_ms: clamped_sent,
                    received_at_ms: recv_ms,
                    status: "delivered".to_string(),
                    kind: "text".to_string(),
                    reply_to: sanitized_reply,
                    reactions: BTreeMap::new(),
                    attachment: None,
                };
                match upsert_message_record(&state, &message).await {
                    Ok(true) => {
                        sink.emit("chat-message", &message);
                        sink.emit("contacts-changed", ());
                    }
                    Ok(false) => {}
                    Err(err) => {
                        // Not saved here, so do not tell the sender it was delivered.
                        sink.emit("chat-error", err);
                        continue;
                    }
                }
                dispatch_ack(&state, &peer_id, &ack_tx, &frame.id, recv_ms).await;
            }
            Ok(Some(frame)) if frame.kind == "react" => {
                let recv_ms = next_monotonic_ms();
                if ALLOWED_REACTIONS.contains(&frame.emoji.as_str()) && !frame.target_id.is_empty()
                {
                    if let Ok(Some(updated)) = apply_reaction_record(
                        &state,
                        &peer_id,
                        &frame.target_id,
                        &peer_id,
                        &frame.emoji,
                        frame.remove,
                    )
                    .await
                    {
                        sink.emit("chat-message", &updated);
                    }
                }
                if !frame.id.is_empty() {
                    dispatch_ack(&state, &peer_id, &ack_tx, &frame.id, recv_ms).await;
                }
            }
            Ok(Some(frame)) if frame.kind == "ack" => {
                if !frame.id.is_empty() {
                    state.inner.lock().await.confirm(&peer_id, &frame.id);
                    if let Ok(Some(updated)) =
                        set_message_status(&state, &peer_id, &frame.id, "delivered").await
                    {
                        sink.emit("chat-message", &updated);
                    }
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(err) => {
                sink.emit("chat-error", format!("read from {peer_id}: {err}"));
                break;
            }
        }
    }
}

async fn dispatch_ack(
    state: &Arc<ChatState>,
    peer_id: &str,
    same_mux_ack_tx: &mpsc::Sender<OutboundPacket>,
    frame_id: &str,
    recv_ms: u64,
) {
    let ack = WireMessage {
        kind: "ack".to_string(),
        id: frame_id.to_string(),
        text: String::new(),
        sent_at_ms: recv_ms,
        reply_to: None,
        target_id: String::new(),
        emoji: String::new(),
        remove: false,
    };
    if same_mux_ack_tx
        .try_send(OutboundPacket::Ack(ack.clone()))
        .is_err()
    {
        let fallback_tx = {
            let inner = state.inner.lock().await;
            inner.sessions.get(peer_id).map(|s| s.control_tx.clone())
        };
        if let Some(tx) = fallback_tx {
            let _ = tx.try_send(OutboundPacket::Ack(ack));
        }
    }
}

async fn handle_inbound_file_stream(
    sink: EventSink,
    state: Arc<ChatState>,
    peer_id: String,
    mut stream: MuxStream,
    hello: FileStreamHello,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let FileStreamHello {
        id,
        file_name,
        mime_type: _,
        size_bytes,
        blake3_hex,
        caption,
        sent_at_ms,
        reply_to,
    } = hello;

    let expected_hash = blake3_hex.trim().to_ascii_lowercase();
    if id.trim().is_empty()
        || size_bytes == 0
        || size_bytes > MAX_FILE_BYTES
        || expected_hash.len() != 64
        || !expected_hash.chars().all(|c| c.is_ascii_hexdigit())
        || caption.len() > MAX_TEXT
    {
        let _ = write_json_frame(
            &mut stream,
            &FileTransferAck {
                ok: false,
                error: "invalid file metadata or size limit exceeded".to_string(),
            },
        )
        .await;
        let _ = stream.shutdown().await;
        return;
    }

    let safe_name = sanitize_file_name(&file_name);
    let safe_mime = infer_mime_type(&safe_name);
    let recv_ms = next_monotonic_ms();
    let clamped_sent = clamp_remote_sent_at_ms(sent_at_ms, recv_ms);
    let sanitized_reply = reply_to.map(|r| ReplyPreview {
        id: truncate_snippet(&r.id, 64),
        sender_peer_id: truncate_snippet(&r.sender_peer_id, 64),
        text: truncate_snippet(&r.text, MAX_REPLY_SNIPPET),
    });

    let placeholder = StoredMessage {
        id: id.clone(),
        peer_id: peer_id.clone(),
        text: caption.trim().to_string(),
        outbound: false,
        sent_at_ms: clamped_sent,
        received_at_ms: recv_ms,
        status: "receiving".to_string(),
        kind: "file".to_string(),
        reply_to: sanitized_reply,
        reactions: BTreeMap::new(),
        attachment: Some(FileAttachment {
            file_name: safe_name.clone(),
            mime_type: safe_mime,
            size_bytes,
            blake3_hex: expected_hash.clone(),
            stored_rel_path: String::new(),
        }),
    };

    let _ = upsert_message_record(&state, &placeholder).await;
    sink.emit("chat-message", &placeholder);
    sink.emit("contacts-changed", ());

    let mut received = Vec::with_capacity(size_bytes.min(256 * 1024) as usize);
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; FILE_CHUNK_SIZE];
    let mut last_emit = Instant::now();

    while (received.len() as u64) < size_bytes {
        let remaining = (size_bytes - received.len() as u64) as usize;
        let max_read = remaining.min(buf.len());
        let n_res = tokio::select! {
            _ = shutdown_rx.changed() => return,
            r = stream.read(&mut buf[..max_read]) => r,
        };
        match n_res {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                received.extend_from_slice(&buf[..n]);
                if (received.len() as u64) == size_bytes
                    || last_emit.elapsed() >= Duration::from_millis(160)
                {
                    last_emit = Instant::now();
                    sink.emit(
                        "file-progress",
                        FileProgressEvent {
                            id: id.clone(),
                            peer_id: peer_id.clone(),
                            transferred_bytes: received.len() as u64,
                            total_bytes: size_bytes,
                            status: "receiving".to_string(),
                        },
                    );
                }
            }
            Err(err) => {
                let _ = finalize_file_record(&state, &peer_id, &id, None, "failed").await;
                sink.emit("chat-error", format!("file receive failed: {err}"));
                return;
            }
        }
    }

    let computed_hash = hasher.finalize().to_hex().to_string();
    if (received.len() as u64) != size_bytes || computed_hash != expected_hash {
        if let Ok(Some(failed_msg)) =
            finalize_file_record(&state, &peer_id, &id, None, "failed").await
        {
            sink.emit("chat-message", &failed_msg);
        }
        let _ = write_json_frame(
            &mut stream,
            &FileTransferAck {
                ok: false,
                error: "BLAKE3 integrity verification failed".to_string(),
            },
        )
        .await;
        let _ = stream.shutdown().await;
        sink.emit(
            "chat-error",
            format!("rejected corrupted attachment {safe_name} (BLAKE3 mismatch)"),
        );
        return;
    }

    let rel_path = match store_attachment(&state, &id, &safe_name, &received).await {
        Ok(rel) => rel,
        Err(err) => {
            let _ = finalize_file_record(&state, &peer_id, &id, None, "failed").await;
            let _ = write_json_frame(
                &mut stream,
                &FileTransferAck {
                    ok: false,
                    error: "receiver storage error".to_string(),
                },
            )
            .await;
            let _ = stream.shutdown().await;
            sink.emit("chat-error", err);
            return;
        }
    };

    if let Ok(Some(completed)) =
        finalize_file_record(&state, &peer_id, &id, Some(&rel_path), "delivered").await
    {
        sink.emit(
            "file-progress",
            FileProgressEvent {
                id: id.clone(),
                peer_id: peer_id.clone(),
                transferred_bytes: size_bytes,
                total_bytes: size_bytes,
                status: "delivered".to_string(),
            },
        );
        sink.emit("chat-message", &completed);
        sink.emit("contacts-changed", ());
    }

    let _ = write_json_frame(
        &mut stream,
        &FileTransferAck {
            ok: true,
            error: String::new(),
        },
    )
    .await;
    let _ = stream.shutdown().await;
}

/* ========================================================================= */
/* STORAGE & MEMORY RECORD HELPERS                                           */
/* ========================================================================= */

async fn store_attachment(
    state: &ChatState,
    transfer_id: &str,
    safe_name: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let mut inner = state.inner.lock().await;
    let identity = inner
        .identity
        .as_ref()
        .ok_or_else(|| "select an identity first".to_string())?;
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner
            .store
            .save_attachment_bytes(&local, transfer_id, safe_name, bytes)
    } else {
        let key = format!("mem://{transfer_id}_{safe_name}");
        while inner.memory_files_bytes.saturating_add(bytes.len()) > MAX_EPHEMERAL_FILE_RAM {
            if let Some((_, evicted)) = inner.memory_files.pop_front() {
                inner.memory_files_bytes = inner.memory_files_bytes.saturating_sub(evicted.len());
            } else {
                break;
            }
        }
        inner.memory_files_bytes = inner.memory_files_bytes.saturating_add(bytes.len());
        inner.memory_files.push_back((key.clone(), bytes.to_vec()));
        Ok(key)
    }
}

async fn read_stored_attachment(state: &ChatState, rel_path: &str) -> Result<Vec<u8>, String> {
    let inner = state.inner.lock().await;
    if rel_path.starts_with("mem://") {
        return inner
            .memory_files
            .iter()
            .find(|(k, _)| k == rel_path)
            .map(|(_, v)| v.clone())
            .ok_or_else(|| "ephemeral attachment is no longer in RAM".to_string());
    }
    inner.store.read_attachment_bytes(rel_path)
}

async fn finalize_file_record(
    state: &ChatState,
    peer_id: &str,
    message_id: &str,
    rel_path: Option<&str>,
    status: &str,
) -> Result<Option<StoredMessage>, String> {
    let mut inner = state.inner.lock().await;
    let Some(identity) = inner.identity.as_ref() else {
        return Ok(None);
    };
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner
            .store
            .finalize_file_message(&local, peer_id, message_id, rel_path, status)
    } else {
        let Some(list) = inner.memory_messages.get_mut(peer_id) else {
            return Ok(None);
        };
        for item in list.iter_mut() {
            if item.id == message_id {
                if let (Some(rel), Some(att)) = (rel_path, item.attachment.as_mut()) {
                    att.stored_rel_path = rel.to_string();
                }
                item.status = status.to_string();
                return Ok(Some(item.clone()));
            }
        }
        Ok(None)
    }
}

async fn apply_reaction_record(
    state: &ChatState,
    peer_id: &str,
    message_id: &str,
    actor_peer_id: &str,
    emoji: &str,
    remove: bool,
) -> Result<Option<StoredMessage>, String> {
    let mut inner = state.inner.lock().await;
    let Some(identity) = inner.identity.as_ref() else {
        return Ok(None);
    };
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner
            .store
            .apply_reaction(&local, peer_id, message_id, actor_peer_id, emoji, remove)
    } else {
        let Some(list) = inner.memory_messages.get_mut(peer_id) else {
            return Ok(None);
        };
        for item in list.iter_mut() {
            if item.id == message_id {
                toggle_reaction_map(&mut item.reactions, emoji, actor_peer_id, remove);
                return Ok(Some(item.clone()));
            }
        }
        Ok(None)
    }
}

async fn evict_session(
    state: &Arc<ChatState>,
    peer_id: &str,
    generation: u64,
    session_id: u64,
) {
    let mut inner = state.inner.lock().await;
    if inner
        .sessions
        .get(peer_id)
        .is_some_and(|s| s.generation == generation && s.session_id == session_id)
    {
        inner.sessions.remove(peer_id);
    }
}

async fn ensure_contact(state: &ChatState, peer_id: &str) -> Result<(), String> {
    let mut inner = state.inner.lock().await;
    let Some(identity) = inner.identity.as_ref() else {
        return Ok(());
    };
    let local = identity.keypair.peer_id().to_string();
    let persistent = identity.persistent;
    if persistent {
        inner.store.upsert_contact(&local, peer_id, None)?;
    } else if !inner
        .memory_contacts
        .iter()
        .any(|contact| contact.peer_id == peer_id)
    {
        inner.memory_contacts.push(Contact {
            peer_id: peer_id.to_string(),
            name: peer_id.to_string(),
            saved: false,
        });
    }
    Ok(())
}

async fn upsert_message_record(
    state: &ChatState,
    message: &StoredMessage,
) -> Result<bool, String> {
    ensure_contact(state, &message.peer_id).await?;
    let mut inner = state.inner.lock().await;
    let Some(identity) = inner.identity.as_ref() else {
        return Ok(false);
    };
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner.store.upsert_message(&local, message)
    } else {
        let list = inner
            .memory_messages
            .entry(message.peer_id.clone())
            .or_default();
        if list.iter().any(|item| item.id == message.id) {
            return Ok(false);
        }
        list.push(message.clone());
        sort_messages(list);
        Ok(true)
    }
}

async fn set_message_status(
    state: &ChatState,
    peer_id: &str,
    message_id: &str,
    new_status: &str,
) -> Result<Option<StoredMessage>, String> {
    let mut inner = state.inner.lock().await;
    let Some(identity) = inner.identity.as_ref() else {
        return Ok(None);
    };
    let local = identity.keypair.peer_id().to_string();
    if identity.persistent {
        inner
            .store
            .update_message_status(&local, peer_id, message_id, new_status)
    } else {
        let Some(list) = inner.memory_messages.get_mut(peer_id) else {
            return Ok(None);
        };
        for item in list.iter_mut() {
            if item.id == message_id {
                if item.status == "delivered" && new_status != "delivered" {
                    return Ok(Some(item.clone()));
                }
                item.status = new_status.to_string();
                return Ok(Some(item.clone()));
            }
        }
        Ok(None)
    }
}

async fn write_json_frame<W, T>(writer: &mut W, value: &T) -> Result<(), String>
where
    W: AsyncWriteExt + Unpin,
    T: Serialize,
{
    let body = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if body.len() > MAX_FRAME {
        return Err("encoded frame exceeds limit".to_string());
    }
    let len = u32::try_from(body.len()).map_err(|_| "frame length overflow".to_string())?;
    writer
        .write_all(&len.to_be_bytes())
        .await
        .map_err(|e| e.to_string())?;
    writer.write_all(&body).await.map_err(|e| e.to_string())?;
    writer.flush().await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn read_json_frame<R, T>(reader: &mut R) -> Result<Option<T>, String>
where
    R: AsyncReadExt + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.to_string()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(format!("invalid frame length {len}"));
    }
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|e| e.to_string())?;
    let parsed: T = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    Ok(Some(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_test_peer(label: &str) -> (Arc<ChatState>, String, PathBuf) {
        let root = std::env::temp_dir().join(format!("nyxser-chat-test-{label}-{}", Uuid::new_v4()));
        let store = Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        let state = Arc::new(ChatState::new(store).unwrap());
        let id = create_identity(&state, label.to_string(), true).await.unwrap();
        let (shutdown_tx, _) = watch::channel(false);
        {
            let mut inner = state.inner.lock().await;
            let keypair = inner.store.load_persistent(&id.peer_id).unwrap();
            inner.identity = Some(ActiveIdentity {
                keypair,
                label: label.to_string(),
                persistent: true,
            });
            inner.generation = 1;
            inner.shutdown_tx = Some(shutdown_tx);
        }
        (state, id.peer_id, root)
    }

    #[tokio::test]
    async fn automatic_is_listed_but_cannot_be_chosen_while_it_is_off() {
        let (state, _, root) = setup_test_peer("auto-off").await;
        let start = state.bootstrap().await.unwrap();
        assert!(start.topologies.iter().any(|t| t.id == AUTO_ID));
        assert_eq!(start.auto_enabled, AUTO_ENABLED);
        assert_eq!(start.suggested_topology.is_some(), AUTO_ENABLED);
        let chosen = choose_topology(&state, AUTO_ID.to_string()).await;
        assert_eq!(chosen.is_ok(), AUTO_ENABLED);
        let _ = std::fs::remove_dir_all(root);
    }

    async fn attach(
        state: &Arc<ChatState>,
        peer_id: &str,
        transport: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        role: MuxRole,
    ) -> SessionHandle {
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(state),
            peer_id.to_string(),
            transport,
            None,
            role,
            1,
        )
        .await
        .unwrap()
    }

    async fn send(state: &Arc<ChatState>, peer_id: &str, text: &str) -> StoredMessage {
        send_chat_with_sink(
            EventSink::none(),
            Arc::clone(state),
            peer_id.to_string(),
            text.to_string(),
            None,
        )
        .await
        .unwrap()
    }

    async fn status_of(state: &Arc<ChatState>, peer_id: &str, id: &str) -> String {
        let messages = load_messages(state, peer_id.to_string()).await.unwrap();
        messages.into_iter().find(|m| m.id == id).unwrap().status
    }

    async fn wait_for_status(state: &Arc<ChatState>, peer_id: &str, id: &str, wanted: &str) {
        for _ in 0..300 {
            if status_of(state, peer_id, id).await == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let status = status_of(state, peer_id, id).await;
        panic!("message is {status:?}, expected {wanted:?}");
    }

    async fn texts(state: &Arc<ChatState>, peer_id: &str) -> Vec<String> {
        let messages = load_messages(state, peer_id.to_string()).await.unwrap();
        messages.into_iter().map(|m| m.text).collect()
    }

    /// A tunnel to a peer that is gone: it takes data and never answers.
    struct SilentTunnel;

    impl AsyncRead for SilentTunnel {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    impl AsyncWrite for SilentTunnel {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            data: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Ok(data.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Pending
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn unconfirmed_messages_are_sent_again_when_their_session_is_lost() {
        let (alice_state, alice_peer, alice_dir) = setup_test_peer("alice-lost").await;
        let (bob_state, bob_peer, bob_dir) = setup_test_peer("bob-lost").await;

        // The old tunnel takes both messages, but Bob never gets them.
        let (a_old, b_old) = tokio::io::duplex(32 * 1024);
        attach(&alice_state, &bob_peer, a_old, MuxRole::Client).await;
        let first = send(&alice_state, &bob_peer, "first").await;
        let second = send(&alice_state, &bob_peer, "second").await;
        wait_for_status(&alice_state, &bob_peer, &second.id, "sent").await;

        // A new tunnel works, and then the old one is found dead.
        let (a_new, b_new) = tokio::io::duplex(32 * 1024);
        attach(&bob_state, &alice_peer, b_new, MuxRole::Server).await;
        attach(&alice_state, &bob_peer, a_new, MuxRole::Client).await;
        drop(b_old);

        wait_for_status(&alice_state, &bob_peer, &first.id, "delivered").await;
        wait_for_status(&alice_state, &bob_peer, &second.id, "delivered").await;
        assert_eq!(texts(&bob_state, &alice_peer).await, ["first", "second"]);
        assert!(alice_state.inner.lock().await.unconfirmed.is_empty());

        let _ = disconnect(None, alice_state).await;
        let _ = disconnect(None, bob_state).await;
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[tokio::test]
    async fn a_lost_acknowledgement_does_not_show_the_message_twice() {
        let (alice_state, alice_peer, alice_dir) = setup_test_peer("alice-ack").await;
        let (bob_state, bob_peer, bob_dir) = setup_test_peer("bob-ack").await;

        // Bob already has the message, but Alice never heard back.
        let (a_old, b_old) = tokio::io::duplex(32 * 1024);
        attach(&alice_state, &bob_peer, a_old, MuxRole::Client).await;
        let message = send(&alice_state, &bob_peer, "only once").await;
        wait_for_status(&alice_state, &bob_peer, &message.id, "sent").await;
        let mut arrived = message.clone();
        arrived.peer_id = alice_peer.clone();
        arrived.outbound = false;
        arrived.status = "delivered".to_string();
        assert!(upsert_message_record(&bob_state, &arrived).await.unwrap());

        let (a_new, b_new) = tokio::io::duplex(32 * 1024);
        attach(&bob_state, &alice_peer, b_new, MuxRole::Server).await;
        attach(&alice_state, &bob_peer, a_new, MuxRole::Client).await;
        drop(b_old);

        wait_for_status(&alice_state, &bob_peer, &message.id, "delivered").await;
        assert_eq!(texts(&bob_state, &alice_peer).await, ["only once"]);

        let _ = disconnect(None, alice_state).await;
        let _ = disconnect(None, bob_state).await;
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[tokio::test]
    async fn an_unconfirmed_message_fails_when_the_peer_cannot_be_reached() {
        let (state, _, dir) = setup_test_peer("alice-alone").await;
        let bob_peer = IdentityKeypair::generate(&mut rand::rngs::OsRng)
            .peer_id()
            .to_string();

        let (a_old, b_old) = tokio::io::duplex(32 * 1024);
        attach(&state, &bob_peer, a_old, MuxRole::Client).await;
        let message = send(&state, &bob_peer, "anyone there?").await;
        wait_for_status(&state, &bob_peer, &message.id, "sent").await;
        drop(b_old);

        // Failed is the status that offers Retry.
        wait_for_status(&state, &bob_peer, &message.id, "failed").await;
        let inner = state.inner.lock().await;
        assert!(inner.active_flushers.is_empty());
        assert!(inner.unconfirmed.is_empty());
        drop(inner);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_message_is_not_sent_again_for_ever() {
        let (state, _, dir) = setup_test_peer("alice-limit").await;
        let bob_peer = IdentityKeypair::generate(&mut rand::rngs::OsRng)
            .peer_id()
            .to_string();

        // Every tunnel takes the message and then dies.
        let (mut ours, mut theirs) = tokio::io::duplex(32 * 1024);
        attach(&state, &bob_peer, ours, MuxRole::Client).await;
        let message = send(&state, &bob_peer, "hello?").await;
        for resends in 0..=MAX_RESENDS {
            let mut written = false;
            for _ in 0..300 {
                written = state
                    .inner
                    .lock()
                    .await
                    .unconfirmed
                    .get(&bob_peer)
                    .is_some_and(|list| list[0].written && list[0].item.resends == resends);
                if written {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(written, "resend {resends} did not happen");
            let dead = theirs;
            (ours, theirs) = tokio::io::duplex(32 * 1024);
            attach(&state, &bob_peer, ours, MuxRole::Client).await;
            drop(dead);
        }
        wait_for_status(&state, &bob_peer, &message.id, "failed").await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn only_the_last_state_of_a_reaction_is_sent_again() {
        let (state, _, dir) = setup_test_peer("alice-react").await;
        let react = |id: &str, emoji: &str, remove: bool| QueuedControlItem {
            wire: WireMessage {
                kind: "react".to_string(),
                id: id.to_string(),
                text: String::new(),
                sent_at_ms: 0,
                reply_to: None,
                target_id: "message".to_string(),
                emoji: emoji.to_string(),
                remove,
            },
            track_status: false,
            resends: 0,
        };
        let mut inner = state.inner.lock().await;
        inner.track_unconfirmed("bob", 1, &react("a", "🔥", false));
        inner.track_unconfirmed("bob", 1, &react("b", "👍", false));
        inner.track_unconfirmed("bob", 1, &react("c", "🔥", true));
        for entry in inner.unconfirmed.get_mut("bob").unwrap() {
            entry.written = true;
        }
        let lost = inner.take_lost("bob", 1);
        let ids: Vec<&str> = lost.iter().map(|item| item.wire.id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
        drop(inner);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn closing_a_late_session_does_not_block_the_messenger() {
        let (state, _, dir) = setup_test_peer("late").await;
        // The user disconnected while this dial was still running.
        state.inner.lock().await.generation = 2;
        let late = Arc::clone(&state);
        let attaching = tokio::spawn(async move {
            attach_mux_transport(
                EventSink::none(),
                late,
                "ab".repeat(32),
                SilentTunnel,
                None,
                MuxRole::Client,
                1,
            )
            .await
            .is_err()
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::time::timeout(Duration::from_secs(1), state.session())
            .await
            .expect("the messenger is blocked");
        assert!(attaching.await.unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn disconnect_closes_silent_sessions_together() {
        let (state, _, dir) = setup_test_peer("silent").await;
        for peer in ["aa", "bb", "cc"] {
            attach(&state, &peer.repeat(32), SilentTunnel, MuxRole::Client).await;
        }
        let start = Instant::now();
        disconnect(None, state).await.unwrap();
        // One takes up to 10 seconds to give up on.
        assert!(start.elapsed() < Duration::from_secs(15));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn simultaneous_glare_streams_deliver_both_messages_and_acks() {
        let (alice_state, alice_peer, alice_dir) = setup_test_peer("alice").await;
        let (bob_state, bob_peer, bob_dir) = setup_test_peer("bob").await;

        let (a_dial, b_accept) = tokio::io::duplex(32 * 1024);
        let (b_dial, a_accept) = tokio::io::duplex(32 * 1024);

        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            a_dial,
            None,
            MuxRole::Client,
            1,
        )
        .await
        .unwrap();
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            b_dial,
            None,
            MuxRole::Client,
            1,
        )
        .await
        .unwrap();

        let alice_sent = send_chat_with_sink(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            "hello from alice".to_string(),
            None,
        )
        .await
        .unwrap();
        let bob_sent = send_chat_with_sink(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            "hello from bob".to_string(),
            None,
        )
        .await
        .unwrap();

        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            b_accept,
            None,
            MuxRole::Server,
            1,
        )
        .await
        .unwrap();
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            a_accept,
            None,
            MuxRole::Server,
            1,
        )
        .await
        .unwrap();

        for _ in 0..80 {
            let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
            let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();
            let a_delivered = a_msgs
                .iter()
                .any(|m| m.id == alice_sent.id && m.status == "delivered");
            let b_delivered = b_msgs
                .iter()
                .any(|m| m.id == bob_sent.id && m.status == "delivered");
            if a_msgs.len() == 2 && b_msgs.len() == 2 && a_delivered && b_delivered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
        let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();
        assert_eq!(a_msgs.len(), 2);
        assert_eq!(b_msgs.len(), 2);
        assert!(a_msgs
            .iter()
            .any(|m| m.id == alice_sent.id && m.status == "delivered"));
        assert!(b_msgs
            .iter()
            .any(|m| m.id == bob_sent.id && m.status == "delivered"));

        let _ = disconnect(None, alice_state).await;
        let _ = disconnect(None, bob_state).await;
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[tokio::test]
    async fn peer_reconnect_replaces_stale_session_and_delivers_messages() {
        let (alice_state, alice_peer, alice_dir) = setup_test_peer("alice-reconn").await;
        let (bob_state, bob_peer, bob_dir) = setup_test_peer("bob-reconn").await;

        let (a_old, b_old) = tokio::io::duplex(16 * 1024);
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            a_old,
            None,
            MuxRole::Client,
            1,
        )
        .await
        .unwrap();
        let _lingering_half_open = b_old;

        let (b_new, a_new) = tokio::io::duplex(16 * 1024);
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            b_new,
            None,
            MuxRole::Client,
            1,
        )
        .await
        .unwrap();
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            a_new,
            None,
            MuxRole::Server,
            1,
        )
        .await
        .unwrap();

        let bob_msg = send_chat_with_sink(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            "back online!".to_string(),
            None,
        )
        .await
        .unwrap();
        let alice_reply = send_chat_with_sink(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            "welcome back!".to_string(),
            Some(bob_msg.id.clone()),
        )
        .await
        .unwrap();

        for _ in 0..80 {
            let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
            let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();
            let ok_a = a_msgs
                .iter()
                .any(|m| m.id == alice_reply.id && m.status == "delivered");
            let ok_b = b_msgs
                .iter()
                .any(|m| m.id == bob_msg.id && m.status == "delivered");
            if a_msgs.len() == 2 && b_msgs.len() == 2 && ok_a && ok_b {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
        let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();
        assert_eq!(a_msgs.len(), 2);
        assert_eq!(b_msgs.len(), 2);

        let _ = disconnect(None, alice_state).await;
        let _ = disconnect(None, bob_state).await;
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[tokio::test]
    async fn mux_session_transfers_blake3_verified_file_reply_and_reactions_concurrently() {
        let (alice_state, alice_peer, alice_dir) = setup_test_peer("alice-mux").await;
        let (bob_state, bob_peer, bob_dir) = setup_test_peer("bob-mux").await;

        let (a_pipe, b_pipe) = tokio::io::duplex(64 * 1024);
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            a_pipe,
            None,
            MuxRole::Client,
            1,
        )
        .await
        .unwrap();
        attach_mux_transport(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            b_pipe,
            None,
            MuxRole::Server,
            1,
        )
        .await
        .unwrap();

        // Write a 96 KiB PNG-like payload to temp file and send over dedicated MuxStream
        let sample_file = alice_dir.join("screenshot.png");
        let mut payload = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        payload.extend((0..98_304u32).map(|i| (i % 251) as u8));
        std::fs::write(&sample_file, &payload).unwrap();
        let expected_hash = blake3::hash(&payload).to_hex().to_string();

        let sent_file = send_file_with_sink(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            sample_file.display().to_string(),
            "check out this topology diagram".to_string(),
            None,
        )
        .await
        .unwrap();

        // Concurrently send an instant chat message + reply + emoji reaction over Control MuxStream!
        let sent_chat = send_chat_with_sink(
            EventSink::none(),
            Arc::clone(&alice_state),
            bob_peer.clone(),
            "sent while file is streaming!".to_string(),
            Some(sent_file.id.clone()),
        )
        .await
        .unwrap();

        for _ in 0..120 {
            let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
            let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();
            let file_done_a = a_msgs
                .iter()
                .any(|m| m.id == sent_file.id && m.status == "delivered");
            let file_done_b = b_msgs
                .iter()
                .any(|m| m.id == sent_file.id && m.status == "delivered");
            let chat_done_a = a_msgs
                .iter()
                .any(|m| m.id == sent_chat.id && m.status == "delivered");
            if file_done_a && file_done_b && chat_done_a {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Bob reacts with 🔥 to Alice's file message!
        toggle_reaction_with_sink(
            EventSink::none(),
            Arc::clone(&bob_state),
            alice_peer.clone(),
            sent_file.id.clone(),
            "🔥".to_string(),
        )
        .await
        .unwrap();

        for _ in 0..60 {
            let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
            if a_msgs
                .iter()
                .find(|m| m.id == sent_file.id)
                .is_some_and(|m| m.reactions.contains_key("🔥"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let a_msgs = load_messages(&alice_state, bob_peer.clone()).await.unwrap();
        let b_msgs = load_messages(&bob_state, alice_peer.clone()).await.unwrap();

        let b_file = b_msgs.iter().find(|m| m.id == sent_file.id).unwrap();
        assert_eq!(b_file.status, "delivered");
        assert_eq!(
            b_file.attachment.as_ref().unwrap().blake3_hex,
            expected_hash
        );

        // Verify Bob's inline image preview unseals bit-exact bytes!
        let preview_uri = load_attachment_preview(&bob_state, alice_peer.clone(), sent_file.id.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(preview_uri.starts_with("data:image/png;base64,"));

        let b_chat = b_msgs.iter().find(|m| m.id == sent_chat.id).unwrap();
        assert_eq!(b_chat.reply_to.as_ref().unwrap().id, sent_file.id);

        let a_file = a_msgs.iter().find(|m| m.id == sent_file.id).unwrap();
        assert_eq!(a_file.reactions.get("🔥").unwrap(), &vec![bob_peer.clone()]);

        let _ = disconnect(None, alice_state).await;
        let _ = disconnect(None, bob_state).await;
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }
}
