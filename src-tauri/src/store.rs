//! Local files for topologies, identities, contacts, messages, and settings.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use nym_blind_sdk::{
    load_unsigned_topology_json, unsigned_topology_to_json, verify_manifest, EpochTopology,
    IdentityKeypair, KeyFile, PeerId, SignedTopologyManifest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::auto::{FoundRelays, AUTO_ENABLED, AUTO_ID};
use crate::vault::{self, VaultStatus};

pub const MAX_FUTURE_SKEW_MS: u64 = 60_000;

pub fn default_message_status() -> String {
    "delivered".to_string()
}

pub fn default_message_kind() -> String {
    "text".to_string()
}

pub fn default_traffic_mode() -> String {
    "interactive".to_string()
}

pub fn default_signed_topology() -> bool {
    true
}

pub fn clamp_remote_sent_at_ms(remote_sent_at_ms: u64, local_now_ms: u64) -> u64 {
    if remote_sent_at_ms == 0 {
        return local_now_ms;
    }
    remote_sent_at_ms.min(local_now_ms.saturating_add(MAX_FUTURE_SKEW_MS))
}

pub fn sanitize_file_name(raw: &str) -> String {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(120)
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn infer_mime_type(file_name: &str) -> String {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" | "md" | "rs" | "toml" | "json" | "log" | "csv" => "text/plain",
        "zip" => "application/zip",
        "tar" | "gz" | "tgz" => "application/gzip",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub fn is_previewable_image_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub nym_mode: String,
    pub gateways: usize,
    pub trust_authorities: Vec<String>,
    #[serde(default)]
    pub min_threshold: usize,
    #[serde(default = "default_traffic_mode")]
    pub traffic_mode: String,
}

impl Settings {
    pub fn effective_min_threshold(&self) -> Option<usize> {
        (self.min_threshold > 0).then_some(self.min_threshold)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            nym_mode: "nym-default".to_string(),
            gateways: 1,
            trust_authorities: Vec::new(),
            min_threshold: 0,
            traffic_mode: default_traffic_mode(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RememberState {
    pub enabled: bool,
    pub peer_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub relays: usize,
    pub imported_at_ms: u64,
    #[serde(default)]
    pub epoch_id: u64,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default = "default_signed_topology")]
    pub signed: bool,
}

#[derive(Debug, Clone)]
pub struct LoadedTopology {
    pub topology: EpochTopology,
    pub signed: bool,
    pub epoch_id: u64,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentityRecord {
    pub peer_id: String,
    pub label: String,
    pub persistent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub peer_id: String,
    pub name: String,
    #[serde(default)]
    pub saved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplyPreview {
    pub id: String,
    pub sender_peer_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileAttachment {
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub blake3_hex: String,
    #[serde(default)]
    pub stored_rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: String,
    pub peer_id: String,
    pub text: String,
    pub outbound: bool,
    pub sent_at_ms: u64,
    #[serde(default)]
    pub received_at_ms: u64,
    #[serde(default = "default_message_status")]
    pub status: String,
    #[serde(default = "default_message_kind")]
    pub kind: String,
    #[serde(default)]
    pub reply_to: Option<ReplyPreview>,
    #[serde(default)]
    pub reactions: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub attachment: Option<FileAttachment>,
}

impl StoredMessage {
    pub fn effective_unread_ms(&self) -> u64 {
        if self.received_at_ms > 0 {
            self.received_at_ms
        } else {
            self.sent_at_ms
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub peer_id: String,
    pub name: String,
    pub text: String,
    pub outbound: bool,
    pub sent_at_ms: u64,
}

pub struct Store {
    root: PathBuf,
    key: Mutex<Option<Zeroizing<[u8; 32]>>>,
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self, String> {
        let store = Self {
            root,
            key: Mutex::new(None),
        };
        store.ensure_dirs()?;
        Ok(store)
    }

    pub fn vault_status(&self) -> Result<VaultStatus, String> {
        vault::status(
            &self.root,
            self.key
                .lock()
                .map_err(|_| "vault lock poisoned".to_string())?
                .is_some(),
        )
    }

    pub fn vault_skip(&self) -> Result<VaultStatus, String> {
        vault::skip(&self.root)?;
        self.vault_status()
    }

    pub fn vault_enable(&self, master_key: &str, confirm: &str) -> Result<VaultStatus, String> {
        let key = vault::create(&self.root, master_key, confirm)?;
        *self
            .key
            .lock()
            .map_err(|_| "vault lock poisoned".to_string())? = Some(key);
        self.encrypt_existing()?;
        self.hide_names()?;
        self.vault_status()
    }

    pub fn vault_unlock(&self, master_key: &str) -> Result<VaultStatus, String> {
        let key = vault::unlock(&self.root, master_key)?;
        *self
            .key
            .lock()
            .map_err(|_| "vault lock poisoned".to_string())? = Some(key);
        if let Err(err) = self.hide_names() {
            // Stay locked instead of showing a data directory that looks empty.
            *self
                .key
                .lock()
                .map_err(|_| "vault lock poisoned".to_string())? = None;
            return Err(err);
        }
        self.vault_status()
    }

    pub fn load_stored_topology(
        &self,
        path: &str,
        settings: &Settings,
    ) -> Result<LoadedTopology, String> {
        let raw = self.read_protected_text(Path::new(path))?;
        load_topology_json(&raw, settings)
    }

    fn ensure_dirs(&self) -> Result<(), String> {
        for dir in [
            self.root.clone(),
            self.root.join("topologies"),
            self.root.join("identities"),
            self.root.join("contacts"),
            self.root.join("messages"),
            self.root.join("reads"),
            self.root.join("files"),
        ] {
            vault::ensure_private_dir(&dir)?;
        }
        Ok(())
    }

    pub fn settings(&self) -> Result<Settings, String> {
        read_json_or(&self.root.join("settings.json"), Settings::default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        write_json(&self.root.join("settings.json"), settings)
    }

    pub fn remember(&self) -> Result<RememberState, String> {
        self.read_protected_json(&self.root.join("remember.json"), RememberState::default())
    }

    pub fn save_remember(&self, remember: &RememberState) -> Result<(), String> {
        self.write_protected_json(&self.root.join("remember.json"), remember)
    }

    pub fn topologies(&self) -> Result<Vec<TopologyRecord>, String> {
        let mut records: Vec<TopologyRecord> =
            self.read_protected_json(&self.root.join("topologies").join("index.json"), Vec::new())?;
        for record in &mut records {
            if record.fingerprint.is_empty() && Path::new(&record.path).is_file() {
                if let Ok(raw) = self.read_protected_text(Path::new(&record.path)) {
                    if let Some((signed, epoch_id, fingerprint)) = inspect_topology_meta(&raw) {
                        record.signed = signed;
                        record.epoch_id = epoch_id;
                        record.fingerprint = fingerprint;
                    }
                }
            }
        }
        Ok(records)
    }

    pub fn import_topology(
        &self,
        source: &str,
        settings: &Settings,
    ) -> Result<TopologyRecord, String> {
        let source_path = PathBuf::from(source.trim());
        if !source_path.is_file() {
            return Err(format!(
                "topology file not found: {}",
                source_path.display()
            ));
        }
        let raw = fs::read(&source_path).map_err(|e| format!("cannot import topology: {e}"))?;
        let text = String::from_utf8(raw.clone())
            .map_err(|_| "topology: file is not UTF-8 JSON".to_string())?;
        let loaded = load_topology_json(&text, settings)?;
        if loaded.topology.len() < 4 {
            return Err("topology must list at least 4 relays".to_string());
        }

        let id = Uuid::new_v4().to_string();
        let dest = self.root.join("topologies").join(format!("{id}.json"));
        self.write_protected(&dest, &raw)?;
        let name = source_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("topology.json")
            .to_string();
        let record = TopologyRecord {
            id,
            name,
            path: dest.display().to_string(),
            relays: loaded.topology.len(),
            imported_at_ms: now_ms(),
            epoch_id: loaded.epoch_id,
            fingerprint: loaded.fingerprint,
            signed: loaded.signed,
        };
        let mut index = self.topologies()?;
        index.push(record.clone());
        self.write_protected_json(&self.root.join("topologies").join("index.json"), &index)?;
        Ok(record)
    }

    /// What the last look at the Nym network gave.
    pub fn found_relays(&self) -> Result<FoundRelays, String> {
        self.read_protected_json(&self.found_relays_path(), FoundRelays::default())
    }

    pub fn save_found_relays(&self, found: &FoundRelays) -> Result<(), String> {
        self.write_protected_json(&self.found_relays_path(), found)
    }

    fn found_relays_path(&self) -> PathBuf {
        self.root.join("topologies").join("found.json")
    }

    pub fn topology(&self, id: &str) -> Result<TopologyRecord, String> {
        self.topologies()?
            .into_iter()
            .find(|item| item.id == id)
            .ok_or_else(|| "topology is not imported".to_string())
    }

    /// The choice to start with: the one used last, or else the newest file.
    pub fn suggested_topology(&self) -> Result<Option<String>, String> {
        let files = self.topologies()?;
        let last: Option<String> = self.read_protected_json(&self.last_topology_path(), None)?;
        let usable = |id: &String| {
            (id == AUTO_ID && AUTO_ENABLED) || files.iter().any(|file| file.id == *id)
        };
        Ok(last
            .filter(usable)
            .or_else(|| AUTO_ENABLED.then(|| AUTO_ID.to_string()))
            .or_else(|| files.last().map(|file| file.id.clone())))
    }

    pub fn save_last_topology(&self, id: &str) -> Result<(), String> {
        self.write_protected_json(&self.last_topology_path(), &Some(id))
    }

    fn last_topology_path(&self) -> PathBuf {
        self.root.join("topologies").join("last.json")
    }

    pub fn delete_topology(&self, id: &str) -> Result<(), String> {
        let mut index = self.topologies()?;
        let Some(pos) = index.iter().position(|item| item.id == id) else {
            return Err("topology is not imported".to_string());
        };
        let removed = index.remove(pos);
        let path = Path::new(&removed.path);
        if path.starts_with(self.root.join("topologies")) && path.is_file() {
            fs::remove_file(path)
                .map_err(|e| format!("cannot remove topology file {}: {e}", path.display()))?;
        }
        self.write_protected_json(&self.root.join("topologies").join("index.json"), &index)
    }

    pub fn identities(&self) -> Result<Vec<IdentityRecord>, String> {
        let mut identities = Vec::new();
        let dir = self.root.join("identities");
        let entries = fs::read_dir(&dir).map_err(|e| format!("cannot read identities: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot read identity: {e}"))?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let raw = self.read_protected_text(&path)?;
            let value: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| format!("invalid identity file: {e}"))?;
            let peer_id = value
                .get("peer_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if peer_id.is_empty() {
                continue;
            }
            let label = value
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("identity")
                .to_string();
            identities.push(IdentityRecord {
                peer_id,
                label,
                persistent: true,
            });
        }
        identities.sort_by(|a, b| a.label.cmp(&b.label).then(a.peer_id.cmp(&b.peer_id)));
        Ok(identities)
    }

    pub fn create_persistent(&self, label: &str) -> Result<IdentityRecord, String> {
        let label = label.trim();
        if label.is_empty() {
            return Err("identity name is empty".to_string());
        }
        let (_keypair, record) = KeyFile::generate(Some(label.to_string()));
        let path = self.identity_path(&record.peer_id)?;
        let json = record
            .to_json_pretty()
            .map_err(|e| format!("cannot save identity: {e}"))?;
        self.write_protected(&path, json.as_bytes())?;
        Ok(IdentityRecord {
            peer_id: record.peer_id.clone(),
            label: label.to_string(),
            persistent: true,
        })
    }

    pub fn load_persistent(&self, peer_id: &str) -> Result<IdentityKeypair, String> {
        let path = self.identity_path(peer_id)?;
        let raw = self.read_protected_text(&path)?;
        keypair_from_json(&raw)
    }

    fn identity_path(&self, peer_id: &str) -> Result<PathBuf, String> {
        let name = self.disk_name("identities", &format!("{peer_id}.key.json"))?;
        Ok(self.root.join("identities").join(name))
    }

    /// The name of an entry on disk. `dir` and `name` are the readable ones.
    ///
    /// Readable names contain PeerIds and the names of exchanged files. With a
    /// master key, a keyed hash takes their place, so that they can be found
    /// only by someone who has the key.
    fn disk_name(&self, dir: &str, name: &str) -> Result<String, String> {
        match self.unlocked_key()? {
            Some(key) => Ok(vault::hidden_name(&key, dir, name)),
            None if self.vault_enabled()? => Err("master key required".to_string()),
            None => Ok(name.to_string()),
        }
    }

    fn conversations_dir(&self, local_peer_id: &str) -> Result<PathBuf, String> {
        let name = self.disk_name("messages", local_peer_id)?;
        Ok(self.root.join("messages").join(name))
    }

    fn conversation_path(&self, local_peer_id: &str, peer_id: &str) -> Result<PathBuf, String> {
        let name = self.disk_name(
            &format!("messages/{local_peer_id}"),
            &format!("{peer_id}.jsonl"),
        )?;
        Ok(self.conversations_dir(local_peer_id)?.join(name))
    }

    fn conversation_files(&self, local_peer_id: &str) -> Result<Vec<PathBuf>, String> {
        let dir = self.conversations_dir(local_peer_id)?;
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| format!("cannot read messages: {e}"))? {
            let path = entry
                .map_err(|e| format!("cannot read messages: {e}"))?
                .path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
        Ok(files)
    }

    pub fn contacts(&self, local_peer_id: &str) -> Result<Vec<Contact>, String> {
        let mut contacts: Vec<Contact> =
            self.read_protected_json(&self.contacts_path(local_peer_id)?, Vec::new())?;
        for contact in &mut contacts {
            normalize_contact(contact);
        }
        Ok(contacts)
    }

    pub fn save_contacts(&self, local_peer_id: &str, contacts: &[Contact]) -> Result<(), String> {
        self.write_protected_json(&self.contacts_path(local_peer_id)?, &contacts)
    }

    pub fn upsert_contact(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        name: Option<&str>,
    ) -> Result<Contact, String> {
        let mut contacts = self.contacts(local_peer_id)?;
        if let Some(existing) = contacts
            .iter_mut()
            .find(|contact| contact.peer_id == peer_id)
        {
            if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
                existing.name = name.to_string();
                existing.saved = true;
            }
            let contact = existing.clone();
            self.save_contacts(local_peer_id, &contacts)?;
            return Ok(contact);
        }
        let chosen = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(peer_id)
            .to_string();
        let contact = Contact {
            peer_id: peer_id.to_string(),
            saved: chosen != peer_id,
            name: chosen,
        };
        contacts.push(contact.clone());
        contacts.sort_by(|a, b| a.name.cmp(&b.name).then(a.peer_id.cmp(&b.peer_id)));
        self.save_contacts(local_peer_id, &contacts)?;
        Ok(contact)
    }

    pub fn save_contact(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        name: &str,
    ) -> Result<Contact, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("contact name is empty".to_string());
        }
        let mut contacts = self.contacts(local_peer_id)?;
        if let Some(existing) = contacts
            .iter_mut()
            .find(|contact| contact.peer_id == peer_id)
        {
            existing.name = name.to_string();
            existing.saved = true;
            let contact = existing.clone();
            self.save_contacts(local_peer_id, &contacts)?;
            return Ok(contact);
        }
        let contact = Contact {
            peer_id: peer_id.to_string(),
            name: name.to_string(),
            saved: true,
        };
        contacts.push(contact.clone());
        contacts.sort_by(|a, b| a.name.cmp(&b.name).then(a.peer_id.cmp(&b.peer_id)));
        self.save_contacts(local_peer_id, &contacts)?;
        Ok(contact)
    }

    pub fn remove_contact(&self, local_peer_id: &str, peer_id: &str) -> Result<(), String> {
        let mut contacts = self.contacts(local_peer_id)?;
        contacts.retain(|contact| contact.peer_id != peer_id);
        self.save_contacts(local_peer_id, &contacts)?;
        self.delete_conversation(local_peer_id, peer_id)
    }

    pub fn delete_conversation(&self, local_peer_id: &str, peer_id: &str) -> Result<(), String> {
        let path = self.conversation_path(local_peer_id, peer_id)?;
        if path.is_file() {
            let existing = self.messages(local_peer_id, peer_id).unwrap_or_default();
            for msg in existing {
                if let Some(att) = msg.attachment {
                    if !att.stored_rel_path.is_empty() {
                        if let Ok(att_path) = self.resolve_attachment_path(&att.stored_rel_path) {
                            let _ = fs::remove_file(att_path);
                        }
                    }
                }
            }
            fs::remove_file(&path).map_err(|e| format!("cannot delete conversation: {e}"))?;
        }
        let mut reads = self.reads(local_peer_id)?;
        reads.remove(peer_id);
        self.save_reads(local_peer_id, &reads)
    }

    pub fn reads(
        &self,
        local_peer_id: &str,
    ) -> Result<std::collections::HashMap<String, u64>, String> {
        self.read_protected_json(
            &self.reads_path(local_peer_id)?,
            std::collections::HashMap::new(),
        )
    }

    pub fn mark_read(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        sent_at_ms: u64,
    ) -> Result<(), String> {
        let mut reads = self.reads(local_peer_id)?;
        let current = reads.get(peer_id).copied().unwrap_or(0);
        if sent_at_ms >= current {
            reads.insert(peer_id.to_string(), sent_at_ms);
            self.save_reads(local_peer_id, &reads)?;
        }
        Ok(())
    }

    fn save_reads(
        &self,
        local_peer_id: &str,
        reads: &std::collections::HashMap<String, u64>,
    ) -> Result<(), String> {
        self.write_protected_json(&self.reads_path(local_peer_id)?, reads)
    }

    fn reads_path(&self, local_peer_id: &str) -> Result<PathBuf, String> {
        let name = self.disk_name("reads", &format!("{local_peer_id}.json"))?;
        Ok(self.root.join("reads").join(name))
    }

    #[cfg(test)]
    pub fn append_message(
        &self,
        local_peer_id: &str,
        message: &StoredMessage,
    ) -> Result<(), String> {
        self.upsert_message(local_peer_id, message).map(|_| ())
    }

    pub fn upsert_message(
        &self,
        local_peer_id: &str,
        message: &StoredMessage,
    ) -> Result<bool, String> {
        vault::ensure_private_dir(&self.conversations_dir(local_peer_id)?)?;
        let path = self.conversation_path(local_peer_id, &message.peer_id)?;
        let mut existing = if path.is_file() {
            self.messages(local_peer_id, &message.peer_id)?
        } else {
            Vec::new()
        };
        if existing.iter().any(|item| item.id == message.id) {
            return Ok(false);
        }
        existing.push(message.clone());
        sort_messages(&mut existing);
        self.save_messages_file(&path, &existing)?;
        Ok(true)
    }

    pub fn update_message_status(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        message_id: &str,
        new_status: &str,
    ) -> Result<Option<StoredMessage>, String> {
        let path = self.conversation_path(local_peer_id, peer_id)?;
        if !path.is_file() {
            return Ok(None);
        }
        let mut existing = self.messages(local_peer_id, peer_id)?;
        let mut updated = None;
        let mut changed = false;
        for item in &mut existing {
            if item.id == message_id {
                if item.status == "delivered" && new_status != "delivered" {
                    return Ok(Some(item.clone()));
                }
                if item.status != new_status {
                    item.status = new_status.to_string();
                    changed = true;
                }
                updated = Some(item.clone());
                break;
            }
        }
        if changed {
            self.save_messages_file(&path, &existing)?;
        }
        Ok(updated)
    }

    /// Marks messages that a previous run left in the middle as failed. Nothing
    /// is waiting for them any more, and a failed message can be retried.
    pub fn fail_unfinished_messages(&self, local_peer_id: &str) -> Result<(), String> {
        for path in self.conversation_files(local_peer_id)? {
            let mut messages = self.messages_in(&path)?;
            let mut changed = false;
            for item in &mut messages {
                if matches!(item.status.as_str(), "sending" | "sent" | "receiving") {
                    item.status = "failed".to_string();
                    changed = true;
                }
            }
            if changed {
                self.save_messages_file(&path, &messages)?;
            }
        }
        Ok(())
    }

    pub fn apply_reaction(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        message_id: &str,
        actor_peer_id: &str,
        emoji: &str,
        remove: bool,
    ) -> Result<Option<StoredMessage>, String> {
        let path = self.conversation_path(local_peer_id, peer_id)?;
        if !path.is_file() {
            return Ok(None);
        }
        let mut existing = self.messages(local_peer_id, peer_id)?;
        let mut updated = None;
        for item in &mut existing {
            if item.id == message_id {
                toggle_reaction_map(&mut item.reactions, emoji, actor_peer_id, remove);
                updated = Some(item.clone());
                break;
            }
        }
        if updated.is_some() {
            self.save_messages_file(&path, &existing)?;
        }
        Ok(updated)
    }

    pub fn finalize_file_message(
        &self,
        local_peer_id: &str,
        peer_id: &str,
        message_id: &str,
        rel_path: Option<&str>,
        status: &str,
    ) -> Result<Option<StoredMessage>, String> {
        let path = self.conversation_path(local_peer_id, peer_id)?;
        if !path.is_file() {
            return Ok(None);
        }
        let mut existing = self.messages(local_peer_id, peer_id)?;
        let mut updated = None;
        for item in &mut existing {
            if item.id == message_id {
                if let (Some(rel), Some(att)) = (rel_path, item.attachment.as_mut()) {
                    att.stored_rel_path = rel.to_string();
                }
                item.status = status.to_string();
                updated = Some(item.clone());
                break;
            }
        }
        if updated.is_some() {
            self.save_messages_file(&path, &existing)?;
        }
        Ok(updated)
    }

    pub fn save_attachment_bytes(
        &self,
        local_peer_id: &str,
        transfer_id: &str,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let safe_name = sanitize_file_name(file_name);
        let safe_id: String = transfer_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(64)
            .collect();
        let file_id = if safe_id.is_empty() {
            Uuid::new_v4().to_string()
        } else {
            safe_id
        };
        let rel = format!("files/{local_peer_id}/{file_id}_{safe_name}");
        let abs = self.resolve_attachment_path(&rel)?;
        if let Some(parent) = abs.parent() {
            vault::ensure_private_dir(parent)?;
        }
        self.write_protected(&abs, bytes)?;
        Ok(rel)
    }

    pub fn read_attachment_bytes(&self, rel_path: &str) -> Result<Vec<u8>, String> {
        let abs = self.resolve_attachment_path(rel_path)?;
        self.read_protected(&abs)
    }

    fn resolve_attachment_path(&self, rel_path: &str) -> Result<PathBuf, String> {
        let rel = Path::new(rel_path);
        if rel.is_absolute() {
            return Err("attachment path must be relative".to_string());
        }
        let parts: Option<Vec<&str>> = rel
            .components()
            .map(|part| match part {
                Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect();
        match parts.as_deref() {
            Some(["files", local, name]) => {
                let dir = self.disk_name("files", local)?;
                let name = self.disk_name(&format!("files/{local}"), name)?;
                Ok(self.root.join("files").join(dir).join(name))
            }
            Some(_) => Err("attachment path must reside under files/".to_string()),
            None => Err("attachment path contains disallowed traversal".to_string()),
        }
    }

    fn save_messages_file(&self, path: &Path, messages: &[StoredMessage]) -> Result<(), String> {
        let mut raw = String::new();
        for item in messages {
            let line = serde_json::to_string(item).map_err(|e| e.to_string())?;
            raw.push_str(&line);
            raw.push('\n');
        }
        self.write_protected(path, raw.as_bytes())
    }

    pub fn messages(
        &self,
        local_peer_id: &str,
        peer_id: &str,
    ) -> Result<Vec<StoredMessage>, String> {
        let path = self.conversation_path(local_peer_id, peer_id)?;
        if !path.is_file() {
            return Ok(Vec::new());
        }
        self.messages_in(&path)
    }

    fn messages_in(&self, path: &Path) -> Result<Vec<StoredMessage>, String> {
        let raw = self.read_protected_text(path)?;
        let mut messages = Vec::new();
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let message: StoredMessage =
                serde_json::from_str(line).map_err(|e| format!("invalid stored message: {e}"))?;
            messages.push(message);
        }
        sort_messages(&mut messages);
        Ok(messages)
    }

    pub fn search(&self, local_peer_id: &str, query: &str) -> Result<Vec<SearchHit>, String> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let contacts = self.contacts(local_peer_id)?;
        let mut hits = Vec::new();
        for path in self.conversation_files(local_peer_id)? {
            let messages = self.messages_in(&path)?;
            let Some(peer_id) = messages.first().map(|message| message.peer_id.clone()) else {
                continue;
            };
            let name = contacts
                .iter()
                .find(|contact| contact.peer_id == peer_id)
                .map(|contact| contact.name.clone())
                .unwrap_or_else(|| peer_id.clone());
            for message in messages {
                if message.text.to_lowercase().contains(&query)
                    || name.to_lowercase().contains(&query)
                {
                    hits.push(SearchHit {
                        peer_id: message.peer_id,
                        name: name.clone(),
                        text: message.text,
                        outbound: message.outbound,
                        sent_at_ms: message.sent_at_ms,
                    });
                }
            }
        }
        hits.sort_by_key(|a| std::cmp::Reverse(a.sent_at_ms));
        hits.truncate(100);
        Ok(hits)
    }

    fn contacts_path(&self, local_peer_id: &str) -> Result<PathBuf, String> {
        let name = self.disk_name("contacts", &format!("{local_peer_id}.json"))?;
        Ok(self.root.join("contacts").join(name))
    }

    fn unlocked_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        Ok(self
            .key
            .lock()
            .map_err(|_| "vault lock poisoned".to_string())?
            .clone())
    }

    fn vault_enabled(&self) -> Result<bool, String> {
        Ok(vault::read_vault(&self.root)?
            .map(|vault| vault.enabled)
            .unwrap_or(false))
    }

    fn read_protected_text(&self, path: &Path) -> Result<String, String> {
        let bytes = self.read_protected(path)?;
        String::from_utf8(bytes).map_err(|_| format!("invalid {}", path.display()))
    }

    fn read_protected(&self, path: &Path) -> Result<Vec<u8>, String> {
        let raw = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if vault::is_sealed(&raw) {
            let key = self
                .unlocked_key()?
                .ok_or_else(|| "master key required".to_string())?;
            return vault::open(&key, &self.aad(path), &raw);
        }
        if self.vault_enabled()? && self.unlocked_key()?.is_none() {
            return Err("master key required".to_string());
        }
        Ok(raw)
    }

    fn write_protected(&self, path: &Path, plaintext: &[u8]) -> Result<(), String> {
        let bytes = if let Some(key) = self.unlocked_key()? {
            vault::seal(&key, &self.aad(path), plaintext)?
        } else if self.vault_enabled()? {
            return Err("master key required".to_string());
        } else {
            plaintext.to_vec()
        };
        vault::atomic_write_private(path, &bytes)
    }

    fn read_protected_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &Path,
        fallback: T,
    ) -> Result<T, String> {
        if !path.is_file() {
            return Ok(fallback);
        }
        let raw = self.read_protected_text(path)?;
        serde_json::from_str(&raw).map_err(|e| format!("invalid {}: {e}", path.display()))
    }

    fn write_protected_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), String> {
        let raw = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        self.write_protected(path, raw.as_bytes())
    }

    fn aad(&self, path: &Path) -> Vec<u8> {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
            .into_bytes()
    }

    fn encrypt_existing(&self) -> Result<(), String> {
        let mut files = Vec::new();
        collect_files(&self.root.join("topologies"), &mut files)?;
        collect_files(&self.root.join("identities"), &mut files)?;
        collect_files(&self.root.join("contacts"), &mut files)?;
        collect_files(&self.root.join("messages"), &mut files)?;
        collect_files(&self.root.join("reads"), &mut files)?;
        collect_files(&self.root.join("files"), &mut files)?;
        let remember = self.root.join("remember.json");
        if remember.is_file() {
            files.push(remember);
        }
        let legacy = self.root.join("identity.key.json");
        if legacy.is_file() {
            files.push(legacy);
        }
        for path in files {
            let raw =
                fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            if vault::is_sealed(&raw) {
                continue;
            }
            self.write_protected(&path, &raw)?;
        }
        Ok(())
    }

    /// Gives files that still have a readable name a hidden one. Older versions
    /// kept readable names, even with a master key.
    fn hide_names(&self) -> Result<(), String> {
        for kind in ["identities", "contacts", "reads"] {
            self.hide_names_in(&self.root.join(kind), kind, &self.root.join(kind))?;
        }
        for kind in ["messages", "files"] {
            for (dir, local) in readable_entries(&self.root.join(kind))? {
                if !dir.is_dir() {
                    continue;
                }
                let hidden = self.root.join(kind).join(self.disk_name(kind, &local)?);
                self.hide_names_in(&dir, &format!("{kind}/{local}"), &hidden)?;
                // Stays if something in it could not be moved.
                let _ = fs::remove_dir(&dir);
            }
        }
        Ok(())
    }

    fn hide_names_in(&self, from: &Path, readable_dir: &str, to: &Path) -> Result<(), String> {
        for (old, name) in readable_entries(from)? {
            if !old.is_file() {
                continue;
            }
            if name.starts_with('.') && name.ends_with(".tmp") {
                // An interrupted write. The file it was meant for is still there.
                let _ = fs::remove_file(&old);
                continue;
            }
            let new = to.join(self.disk_name(readable_dir, &name)?);
            let content = self.read_protected(&old)?;
            if new.is_file() {
                // Left over if Nyxser was stopped right here the last time.
                if self.read_protected(&new)? != content {
                    tracing::warn!("{} exists under two names, keeping both", new.display());
                    continue;
                }
            } else {
                // Sealed again, because the name is part of what is authenticated.
                self.write_protected(&new, &content)?;
            }
            fs::remove_file(&old).map_err(|e| format!("cannot remove {}: {e}", old.display()))?;
        }
        Ok(())
    }
}

/// Entries of a directory that do not have a hidden name yet.
fn readable_entries(dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if let Ok(name) = entry.file_name().into_string() {
            if !vault::is_hidden_name(&name) {
                entries.push((entry.path(), name));
            }
        }
    }
    Ok(entries)
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, files)?;
        } else if path.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn keypair_from_json(raw: &str) -> Result<IdentityKeypair, String> {
    let parsed: KeyFile =
        serde_json::from_str(raw).map_err(|e| format!("invalid identity file: {e}"))?;
    let seed = Zeroizing::new(
        hex::decode(parsed.secret_seed.trim())
            .map_err(|_| "invalid identity secret".to_string())?,
    );
    let seed_arr: [u8; 32] = seed
        .as_slice()
        .try_into()
        .map_err(|_| "identity secret must be 32 bytes".to_string())?;
    let keypair = IdentityKeypair::from_secret_bytes(seed_arr);
    let declared = nym_blind_sdk::parse_peer_id_hex(&parsed.peer_id)
        .map_err(|e| format!("invalid identity peer id: {e}"))?;
    if keypair.peer_id() != declared {
        return Err("identity file has a mismatched peer id".to_string());
    }
    Ok(keypair)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestroyReport {
    pub topologies: usize,
    pub identities: usize,
    pub contacts: usize,
    pub conversations: usize,
}

/// Remove imported topologies, persistent identities, contacts, and messages.
/// Settings and the WebKit cache stay in place.
pub fn destroy_messenger_data(root: &Path) -> Result<DestroyReport, String> {
    let report = DestroyReport {
        topologies: count_files(
            &root.join("topologies"),
            "json",
            &["index.json", "found.json", "last.json"],
        )?,
        identities: count_files(&root.join("identities"), "json", &[])?,
        contacts: count_files(&root.join("contacts"), "json", &[])?,
        conversations: count_nested_files(&root.join("messages"), "jsonl")?,
    };

    for name in [
        "topologies",
        "identities",
        "contacts",
        "messages",
        "reads",
        "files",
    ] {
        remove_dir_if_present(&root.join(name))?;
    }
    remove_file_if_present(&root.join("remember.json"))?;
    remove_file_if_present(&root.join("identity.key.json"))?;
    remove_file_if_present(&root.join("vault.json"))?;

    let store = Store::open(root.to_path_buf())?;
    write_json(
        &store.root.join("topologies").join("index.json"),
        &Vec::<TopologyRecord>::new(),
    )?;
    Ok(report)
}

fn count_files(dir: &Path, extension: &str, skip: &[&str]) -> Result<usize, String> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut count = 0;
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str());
        if name.is_some_and(|name| skip.contains(&name)) {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) == Some(extension) {
            count += 1;
        }
    }
    Ok(count)
}

fn count_nested_files(dir: &Path, extension: &str) -> Result<usize, String> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut count = 0;
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            count += count_files(&path, extension, &[])?;
        }
    }
    Ok(count)
}

fn remove_dir_if_present(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    }
    Ok(())
}

fn remove_file_if_present(path: &Path) -> Result<(), String> {
    if path.is_file() {
        fs::remove_file(path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn topology_looks_signed(raw: &str) -> Result<bool, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("topology: {e}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "topology: JSON must be an object".to_string())?;
    Ok(object.contains_key("threshold_m")
        || object.contains_key("authority_pubkeys")
        || object.contains_key("signatures"))
}

fn unsigned_fingerprint(topology: &EpochTopology) -> Result<String, String> {
    let json =
        unsigned_topology_to_json(topology).map_err(|e| format!("topology fingerprint: {e}"))?;
    Ok(blake3::hash(json.as_bytes()).to_hex().to_string())
}

fn inspect_topology_meta(raw: &str) -> Option<(bool, u64, String)> {
    if topology_looks_signed(raw).ok()? {
        let manifest = SignedTopologyManifest::from_json(raw).ok()?;
        let fingerprint = manifest.canonical_fingerprint_hex().ok()?;
        Some((true, manifest.epoch_id, fingerprint))
    } else {
        let topology = load_unsigned_topology_json(raw).ok()?;
        let fingerprint = unsigned_fingerprint(&topology).ok()?;
        Some((false, topology.epoch_id(), fingerprint))
    }
}

pub fn load_topology_json(raw: &str, settings: &Settings) -> Result<LoadedTopology, String> {
    if topology_looks_signed(raw)? {
        let manifest =
            SignedTopologyManifest::from_json(raw).map_err(|e| format!("topology: {e}"))?;
        let authorities = parse_authorities(&settings.trust_authorities)?;
        let topology = verify_manifest(&manifest, &authorities, settings.effective_min_threshold())
            .map_err(|e| format!("topology verification failed: {e}"))?;
        let fingerprint = manifest
            .canonical_fingerprint_hex()
            .map_err(|e| format!("topology fingerprint: {e}"))?;
        Ok(LoadedTopology {
            topology,
            signed: true,
            epoch_id: manifest.epoch_id,
            fingerprint,
        })
    } else {
        let topology = load_unsigned_topology_json(raw).map_err(|e| format!("topology: {e}"))?;
        let fingerprint = unsigned_fingerprint(&topology)?;
        Ok(LoadedTopology {
            epoch_id: topology.epoch_id(),
            fingerprint,
            signed: false,
            topology,
        })
    }
}

pub fn parse_authorities(values: &[String]) -> Result<Vec<PeerId>, String> {
    let mut authorities = Vec::new();
    for raw in values {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        authorities.push(
            nym_blind_sdk::parse_peer_id_hex(trimmed)
                .map_err(|e| format!("trust authority {trimmed}: {e}"))?,
        );
    }
    Ok(authorities)
}

fn read_json_or<T: for<'de> Deserialize<'de>>(path: &Path, fallback: T) -> Result<T, String> {
    if !path.is_file() {
        return Ok(fallback);
    }
    let raw =
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid {}: {e}", path.display()))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    vault::atomic_write_private(path, raw.as_bytes())
}

pub fn sort_messages(messages: &mut [StoredMessage]) {
    messages.sort_by(|a, b| {
        a.sent_at_ms
            .cmp(&b.sent_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn toggle_reaction_map(
    reactions: &mut BTreeMap<String, Vec<String>>,
    emoji: &str,
    actor_peer_id: &str,
    remove: bool,
) {
    if remove {
        if let Some(actors) = reactions.get_mut(emoji) {
            actors.retain(|p| p != actor_peer_id);
            if actors.is_empty() {
                reactions.remove(emoji);
            }
        }
    } else {
        let actors = reactions.entry(emoji.to_string()).or_default();
        if !actors.iter().any(|p| p == actor_peer_id) {
            actors.push(actor_peer_id.to_string());
            actors.sort();
        }
    }
}

fn normalize_contact(contact: &mut Contact) {
    if contact.name.trim().is_empty() {
        contact.name = contact.peer_id.clone();
    }
    if !contact.saved && contact.name != contact.peer_id {
        contact.saved = true;
    }
}

pub fn unread_count(messages: &[StoredMessage], last_read_ms: u64) -> usize {
    messages
        .iter()
        .filter(|message| !message.outbound && message.effective_unread_ms() > last_read_ms)
        .count()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{sort_messages, StoredMessage};

    fn message(id: &str, text: &str, outbound: bool, sent_at_ms: u64) -> StoredMessage {
        StoredMessage {
            id: id.to_string(),
            peer_id: "peer".to_string(),
            text: text.to_string(),
            outbound,
            sent_at_ms,
            received_at_ms: 0,
            status: "delivered".to_string(),
            kind: "text".to_string(),
            reply_to: None,
            reactions: std::collections::BTreeMap::new(),
            attachment: None,
        }
    }

    #[test]
    fn late_follow_up_stays_under_the_earlier_send() {
        let mut messages = vec![
            message("1", "are you satoshi right ?", false, 100),
            message("2", "yeah, I am", true, 300),
            message("3", "??", false, 200),
        ];
        sort_messages(&mut messages);
        let texts: Vec<_> = messages
            .iter()
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(texts, ["are you satoshi right ?", "??", "yeah, I am"]);
    }

    #[test]
    fn unread_counts_only_later_incoming_messages() {
        let messages = vec![
            message("1", "hey", false, 100),
            message("2", "hi", true, 150),
            message("3", "??", false, 200),
        ];
        assert_eq!(super::unread_count(&messages, 100), 1);
        assert_eq!(super::unread_count(&messages, 200), 0);
    }

    #[test]
    fn destroy_removes_topologies_identities_contacts_and_messages() {
        let root = std::env::temp_dir().join(format!(
            "nyxser-destroy-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = super::Store::open(root.clone()).unwrap();
        std::fs::write(root.join("topologies").join("one.json"), "{}").unwrap();
        std::fs::write(root.join("topologies").join("index.json"), "[]").unwrap();
        std::fs::write(root.join("topologies").join("found.json"), "{}").unwrap();
        std::fs::write(root.join("topologies").join("last.json"), "null").unwrap();
        std::fs::write(root.join("identities").join("peer.key.json"), "{}").unwrap();
        std::fs::write(root.join("contacts").join("peer.json"), "[]").unwrap();
        std::fs::create_dir_all(root.join("messages").join("local")).unwrap();
        std::fs::write(
            root.join("messages").join("local").join("remote.jsonl"),
            "{}\n",
        )
        .unwrap();
        std::fs::write(root.join("reads").join("local.json"), "{}").unwrap();
        std::fs::write(root.join("remember.json"), "{}").unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        std::fs::write(root.join("keep.txt"), "keep").unwrap();

        let report = super::destroy_messenger_data(&root).unwrap();
        assert_eq!(report.topologies, 1);
        assert_eq!(report.identities, 1);
        assert_eq!(report.contacts, 1);
        assert_eq!(report.conversations, 1);
        assert!(store.topologies().unwrap().is_empty());
        assert!(!root.join("identities").join("peer.key.json").exists());
        assert!(!root.join("contacts").join("peer.json").exists());
        assert!(!root
            .join("messages")
            .join("local")
            .join("remote.jsonl")
            .exists());
        assert!(!root.join("remember.json").exists());
        assert!(root.join("settings.json").is_file());
        assert!(root.join("keep.txt").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn master_key_encrypts_contacts_and_messages_until_unlock() {
        let root = std::env::temp_dir().join(format!(
            "nyxser-vault-store-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        let local = "aa".repeat(32);
        let remote = "bb".repeat(32);
        store.save_contact(&local, &remote, "john").unwrap();
        store
            .append_message(
                &local,
                &super::StoredMessage {
                    id: "1".to_string(),
                    peer_id: remote.clone(),
                    text: "hello".to_string(),
                    outbound: true,
                    sent_at_ms: 10,
                    received_at_ms: 10,
                    status: "delivered".to_string(),
                    kind: "text".to_string(),
                    reply_to: None,
                    reactions: std::collections::BTreeMap::new(),
                    attachment: None,
                },
            )
            .unwrap();

        let locked_root = root.clone();
        let _ = std::fs::remove_file(locked_root.join("vault.json"));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_enable("master-key", "master-key").unwrap();
        let contact_raw = std::fs::read(store.contacts_path(&local).unwrap()).unwrap();
        let message_raw = std::fs::read(store.conversation_path(&local, &remote).unwrap()).unwrap();
        assert!(contact_raw.starts_with(b"NYX1"));
        assert!(message_raw.starts_with(b"NYX1"));
        assert!(!String::from_utf8_lossy(&contact_raw).contains("john"));
        assert!(!String::from_utf8_lossy(&message_raw).contains("hello"));

        let reopened = super::Store::open(root.clone()).unwrap();
        assert_eq!(reopened.vault_status().unwrap().state, "locked");
        assert!(reopened.contacts(&local).is_err());
        assert!(reopened.vault_unlock("wrong-key-value").is_err());
        reopened.vault_unlock("master-key").unwrap();
        assert_eq!(reopened.contacts(&local).unwrap()[0].name, "john");
        assert_eq!(reopened.messages(&local, &remote).unwrap()[0].text, "hello");
        let _ = std::fs::remove_dir_all(root);
    }

    /// An identity with one contact, one conversation, and one received file.
    fn fill(store: &super::Store) -> (String, String) {
        let local = store.create_persistent("me").unwrap().peer_id;
        let remote = "bb".repeat(32);
        store.save_contact(&local, &remote, "john").unwrap();
        store.mark_read(&local, &remote, 10).unwrap();
        let stored = store
            .save_attachment_bytes(&local, "0a1b-2c3d", "secret plan.pdf", b"the plan")
            .unwrap();
        store
            .append_message(
                &local,
                &super::StoredMessage {
                    id: "0a1b-2c3d".to_string(),
                    peer_id: remote.clone(),
                    text: "look at this".to_string(),
                    outbound: false,
                    sent_at_ms: 10,
                    received_at_ms: 10,
                    status: "sent".to_string(),
                    kind: "file".to_string(),
                    reply_to: None,
                    reactions: std::collections::BTreeMap::new(),
                    attachment: Some(super::FileAttachment {
                        file_name: "secret plan.pdf".to_string(),
                        mime_type: "application/pdf".to_string(),
                        size_bytes: 8,
                        blake3_hex: String::new(),
                        stored_rel_path: stored,
                    }),
                },
            )
            .unwrap();
        (local, remote)
    }

    fn assert_filled(store: &super::Store, local: &str, remote: &str) {
        assert_eq!(store.identities().unwrap()[0].peer_id, local);
        let keypair = store.load_persistent(local).unwrap();
        assert_eq!(keypair.peer_id().to_string(), local);
        assert_eq!(store.contacts(local).unwrap()[0].name, "john");
        assert_eq!(store.reads(local).unwrap()[remote], 10);
        let message = store.messages(local, remote).unwrap().remove(0);
        let file = message.attachment.unwrap().stored_rel_path;
        assert_eq!(store.read_attachment_bytes(&file).unwrap(), b"the plan");
        assert_eq!(store.search(local, "look").unwrap()[0].peer_id, remote);
        assert_eq!(store.search(local, "john").unwrap().len(), 1);
    }

    /// Every path below `root`, relative to it.
    fn paths_below(root: &std::path::Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                found.push(path.strip_prefix(root).unwrap().display().to_string());
                if path.is_dir() {
                    dirs.push(path);
                }
            }
        }
        found
    }

    fn assert_names_are_hidden(root: &std::path::Path, local: &str, remote: &str) {
        for path in paths_below(root) {
            for secret in [local, remote, "0a1b", "secret", "plan", "pdf"] {
                assert!(!path.contains(secret), "{path} tells {secret}");
            }
        }
    }

    #[test]
    fn names_on_disk_tell_nothing_with_a_master_key() {
        let root = std::env::temp_dir().join(format!("nyxser-names-{}", uuid::Uuid::new_v4()));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_enable("master-key", "master-key").unwrap();
        let (local, remote) = fill(&store);
        assert_filled(&store, &local, &remote);
        assert_names_are_hidden(&root, &local, &remote);

        let locked = super::Store::open(root.clone()).unwrap();
        for error in [
            locked.messages(&local, &remote).unwrap_err(),
            locked.search(&local, "look").unwrap_err(),
            locked.contacts(&local).unwrap_err(),
            locked.reads(&local).unwrap_err(),
            locked.load_persistent(&local).unwrap_err(),
            locked.fail_unfinished_messages(&local).unwrap_err(),
        ] {
            assert_eq!(error, "master key required");
        }
        locked.vault_unlock("master-key").unwrap();
        assert_filled(&locked, &local, &remote);

        locked.fail_unfinished_messages(&local).unwrap();
        assert_eq!(
            locked.messages(&local, &remote).unwrap()[0].status,
            "failed"
        );
        locked.remove_contact(&local, &remote).unwrap();
        assert!(locked.messages(&local, &remote).unwrap().is_empty());
        let left = paths_below(&root.join("files"));
        assert_eq!(left.len(), 1, "only the empty folder is left: {left:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn readable_names_of_older_versions_are_hidden_on_unlock() {
        let root = std::env::temp_dir().join(format!("nyxser-old-names-{}", uuid::Uuid::new_v4()));
        let store = super::Store::open(root.clone()).unwrap();
        let (local, remote) = fill(&store);
        // What older versions left behind: sealed files with readable names.
        *store.key.lock().unwrap() =
            Some(super::vault::create(&root, "master-key", "master-key").unwrap());
        store.encrypt_existing().unwrap();
        let contacts = root.join("contacts").join(format!("{local}.json"));
        let conversation = root
            .join("messages")
            .join(&local)
            .join(format!("{remote}.jsonl"));
        let interrupted = root.join("contacts").join(format!(".{local}.json.x.tmp"));
        std::fs::write(&interrupted, b"half").unwrap();
        let old_contacts = std::fs::read(&contacts).unwrap();
        assert!(old_contacts.starts_with(b"NYX1"));
        assert!(conversation.is_file());

        let store = super::Store::open(root.clone()).unwrap();
        store.vault_unlock("master-key").unwrap();
        assert_filled(&store, &local, &remote);
        assert_names_are_hidden(&root, &local, &remote);

        // Stopped after the new file was written and before the old one was removed.
        std::fs::write(&contacts, &old_contacts).unwrap();
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_unlock("master-key").unwrap();
        assert_filled(&store, &local, &remote);
        assert_names_are_hidden(&root, &local, &remote);

        // Two different versions: nothing is thrown away.
        store.save_contact(&local, &remote, "john").unwrap();
        store
            .save_contact(&local, &"cc".repeat(32), "carl")
            .unwrap();
        std::fs::write(&contacts, &old_contacts).unwrap();
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_unlock("master-key").unwrap();
        assert_eq!(store.contacts(&local).unwrap().len(), 2);
        assert!(contacts.is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn names_stay_readable_without_a_master_key() {
        let root = std::env::temp_dir().join(format!("nyxser-plain-{}", uuid::Uuid::new_v4()));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        let (local, remote) = fill(&store);
        assert_filled(&store, &local, &remote);
        assert!(root
            .join("messages")
            .join(&local)
            .join(format!("{remote}.jsonl"))
            .is_file());
        for bad in ["/etc/passwd", "files/a/../b", "files/a", "messages/a/b", ""] {
            assert!(store.read_attachment_bytes(bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unfinished_messages_of_an_earlier_run_become_failed() {
        let root = std::env::temp_dir().join(format!("nyxser-unfinished-{}", uuid::Uuid::new_v4()));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        let local = "11".repeat(32);
        let remote = "22".repeat(32);
        store.fail_unfinished_messages(&local).unwrap();

        for (n, status) in ["sending", "sent", "receiving", "delivered", "failed"]
            .into_iter()
            .enumerate()
        {
            let message = super::StoredMessage {
                id: status.to_string(),
                peer_id: remote.clone(),
                text: "hello".to_string(),
                outbound: status != "receiving",
                sent_at_ms: n as u64,
                received_at_ms: n as u64,
                status: status.to_string(),
                kind: "text".to_string(),
                reply_to: None,
                reactions: std::collections::BTreeMap::new(),
                attachment: None,
            };
            assert!(store.upsert_message(&local, &message).unwrap());
        }
        store.fail_unfinished_messages(&local).unwrap();
        let statuses: Vec<String> = store
            .messages(&local, &remote)
            .unwrap()
            .into_iter()
            .map(|m| m.status)
            .collect();
        assert_eq!(
            statuses,
            ["failed", "failed", "failed", "delivered", "failed"]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deduplicates_message_ids_clamps_spoofed_timestamps_and_updates_status() {
        let root = std::env::temp_dir().join(format!(
            "nyxser-dedup-skew-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        let local = "11".repeat(32);
        let remote = "22".repeat(32);

        // Outbound message starts in "sending", transitions to "sent" -> "delivered",
        // and cannot be downgraded once "delivered".
        let outbound = super::StoredMessage {
            id: "msg-out-1".to_string(),
            peer_id: remote.clone(),
            text: "ping".to_string(),
            outbound: true,
            sent_at_ms: 1_000,
            received_at_ms: 1_000,
            status: "sending".to_string(),
            kind: "text".to_string(),
            reply_to: None,
            reactions: std::collections::BTreeMap::new(),
            attachment: None,
        };
        assert!(store.upsert_message(&local, &outbound).unwrap());
        assert!(!store.upsert_message(&local, &outbound).unwrap());
        assert_eq!(
            store
                .update_message_status(&local, &remote, "msg-out-1", "sent")
                .unwrap()
                .unwrap()
                .status,
            "sent"
        );
        assert_eq!(
            store
                .update_message_status(&local, &remote, "msg-out-1", "delivered")
                .unwrap()
                .unwrap()
                .status,
            "delivered"
        );
        assert_eq!(
            store
                .update_message_status(&local, &remote, "msg-out-1", "failed")
                .unwrap()
                .unwrap()
                .status,
            "delivered"
        );

        // Spoofed future sent_at_ms (u64::MAX) is clamped, and lagging peer clock
        // (sent_at_ms = 500 < last_read = 1_000) still counts as unread via received_at_ms = 1_200!
        let clamped = super::clamp_remote_sent_at_ms(u64::MAX, 1_100);
        assert_eq!(clamped, 1_100 + super::MAX_FUTURE_SKEW_MS);

        let lagging_incoming = super::StoredMessage {
            id: "msg-in-lag".to_string(),
            peer_id: remote.clone(),
            text: "my clock is behind".to_string(),
            outbound: false,
            sent_at_ms: 500,
            received_at_ms: 1_200,
            status: "delivered".to_string(),
            kind: "text".to_string(),
            reply_to: None,
            reactions: std::collections::BTreeMap::new(),
            attachment: None,
        };
        assert!(store.upsert_message(&local, &lagging_incoming).unwrap());
        let msgs = store.messages(&local, &remote).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(super::unread_count(&msgs, 1_000), 1);
        assert_eq!(super::unread_count(&msgs, 1_200), 0);

        // Verify delete_topology removes both the stored manifest copy and its index entry.
        let topo_file = root.join("topologies").join("t1.json");
        std::fs::write(&topo_file, "{}").unwrap();
        let idx = vec![super::TopologyRecord {
            id: "t1".to_string(),
            name: "live_topology.json".to_string(),
            path: topo_file.display().to_string(),
            relays: 4,
            imported_at_ms: 1_000,
            epoch_id: 1,
            fingerprint: "ab".repeat(32),
            signed: true,
        }];
        store
            .write_protected_json(&root.join("topologies").join("index.json"), &idx)
            .unwrap();
        assert_eq!(store.topologies().unwrap().len(), 1);
        store.delete_topology("t1").unwrap();
        assert!(store.topologies().unwrap().is_empty());
        assert!(!topo_file.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
            let msg_path = root
                .join("messages")
                .join(&local)
                .join(format!("{remote}.jsonl"));
            let file_mode = std::fs::metadata(&msg_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let _ = std::fs::remove_dir_all(root);
    }

    fn temp_store(prefix: &str) -> (std::path::PathBuf, super::Store) {
        let root = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = super::Store::open(root.clone()).unwrap();
        store.vault_skip().unwrap();
        (root, store)
    }

    fn unsigned_json(relay_count: usize) -> String {
        let relays: Vec<String> = (0..relay_count)
            .map(|i| {
                format!(
                    r#"{{ "relay_id": "{id}", "address": "nym-unsigned-{i}.example" }}"#,
                    id = format!("{:02x}", i + 1).repeat(32)
                )
            })
            .collect();
        format!(
            r#"{{
                "epoch_id": 7,
                "epoch_seed": "{seed}",
                "relays": [{relays}]
            }}"#,
            seed = "42".repeat(32),
            relays = relays.join(",")
        )
    }

    #[test]
    fn import_accepts_unsigned_topology_with_four_relays() {
        let (root, store) = temp_store("nyxser-unsigned-import");
        let path = root.join("unsigned_topology.json");
        std::fs::write(&path, unsigned_json(4)).unwrap();
        let record = store
            .import_topology(path.to_str().unwrap(), &super::Settings::default())
            .unwrap();
        assert!(!record.signed);
        assert_eq!(record.relays, 4);
        assert_eq!(record.epoch_id, 7);
        assert_eq!(record.fingerprint.len(), 64);
        let loaded = store
            .load_stored_topology(&record.path, &super::Settings::default())
            .unwrap();
        assert!(!loaded.signed);
        assert_eq!(loaded.topology.len(), 4);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_topology_used_last_is_suggested_at_the_next_start() {
        let (root, store) = temp_store("nyxser-last-topology");
        let path = root.join("unsigned_topology.json");
        std::fs::write(&path, unsigned_json(4)).unwrap();
        let import = || {
            store
                .import_topology(path.to_str().unwrap(), &super::Settings::default())
                .unwrap()
                .id
        };
        assert_eq!(store.suggested_topology().unwrap(), None);
        let (first, second, third) = (import(), import(), import());
        // Nothing was used yet, as after an update from a version that did not remember it.
        assert_eq!(store.suggested_topology().unwrap(), Some(third.clone()));

        store.save_last_topology(&first).unwrap();
        let store = super::Store::open(root.clone()).unwrap();
        assert_eq!(store.suggested_topology().unwrap(), Some(first.clone()));

        store.delete_topology(&first).unwrap();
        assert_eq!(store.suggested_topology().unwrap(), Some(third.clone()));
        store.delete_topology(&third).unwrap();
        assert_eq!(store.suggested_topology().unwrap(), Some(second));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn import_rejects_unsigned_topology_with_three_relays() {
        let (root, store) = temp_store("nyxser-unsigned-short");
        let path = root.join("unsigned_topology.json");
        std::fs::write(&path, unsigned_json(3)).unwrap();
        let err = store
            .import_topology(path.to_str().unwrap(), &super::Settings::default())
            .unwrap_err();
        assert_eq!(err, "topology must list at least 4 relays");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn signed_fields_are_not_loaded_as_unsigned() {
        let raw = format!(
            r#"{{
                "epoch_id": 7,
                "epoch_seed": "{seed}",
                "relays": [{{ "relay_id": "{id}", "address": "nym-a.example" }}],
                "threshold_m": 1,
                "signatures": []
            }}"#,
            seed = "42".repeat(32),
            id = "11".repeat(32)
        );
        assert!(super::topology_looks_signed(&raw).unwrap());
        let err = super::load_topology_json(&raw, &super::Settings::default()).unwrap_err();
        assert!(err.starts_with("topology:") || err.starts_with("topology verification failed:"));
    }

    #[test]
    fn import_still_verifies_signed_topology() {
        use nym_blind_sdk::{create_signed_manifest, relay_descriptor, EpochSeed, IdentityKeypair};
        use rand::rngs::OsRng;

        let (root, store) = temp_store("nyxser-signed-import");
        let authority = IdentityKeypair::generate(&mut OsRng);
        let relays = (0..4)
            .map(|i| {
                relay_descriptor(
                    nym_blind_sdk::RelayId::from_bytes([i + 1; 32]),
                    format!("nym-signed-{i}.example"),
                )
            })
            .collect();
        let manifest = create_signed_manifest(
            3,
            EpochSeed::from_bytes([0x42; 32]),
            relays,
            1,
            &[authority.peer_id()],
            &[&authority],
        )
        .unwrap();
        let path = root.join("live_topology.json");
        std::fs::write(&path, manifest.to_json_pretty().unwrap()).unwrap();
        let record = store
            .import_topology(path.to_str().unwrap(), &super::Settings::default())
            .unwrap();
        assert!(record.signed);
        assert_eq!(record.relays, 4);
        assert_eq!(record.epoch_id, 3);

        let mut unsigned_draft = manifest.clone();
        unsigned_draft.signatures.clear();
        let draft_path = root.join("draft.json");
        std::fs::write(&draft_path, unsigned_draft.to_json_pretty().unwrap()).unwrap();
        let err = store
            .import_topology(draft_path.to_str().unwrap(), &super::Settings::default())
            .unwrap_err();
        assert!(err.starts_with("topology verification failed:"));
        let _ = std::fs::remove_dir_all(root);
    }
}
