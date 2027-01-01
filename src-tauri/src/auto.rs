//! Relays found on the Nym network, without a topology file.
//!
//! Operators announce a relay for a coming epoch, so the list for the current one does not
//! change any more. It is read once per epoch (a few megabytes) and remembered. A connection
//! that stays open looks again after the change, and moves to the new relays.

use std::time::Duration;

use nym_blind_sdk::{
    discover_unsigned_topology_report_with, next_check, resolve_epochs, unsigned_topology_to_json,
    DiscoveryConfig, DiscoveryHttp, ResolvedEpochPair,
};
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::store::TopologyRecord;

/// Whether "Automatic" can be chosen. It stays off until Nym nodes run blind relays.
pub const AUTO_ENABLED: bool = false;

/// Id of the choice "Automatic" among the topologies.
pub const AUTO_ID: &str = "auto";
const AUTO_NAME: &str = "Automatic";

/// When the network had too few relays, look again after this time.
const LOOK_AGAIN_MS: u64 = 24 * 60 * 60 * 1000;
/// Without an answer, a remembered list may be used for about one epoch.
const KEEP_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const EPOCH_TIMEOUT: Duration = Duration::from_secs(25);
const LIST_TIMEOUT: Duration = Duration::from_secs(90);
/// An open connection asks again after this time when nobody answered.
pub const WITHOUT_ANSWER: Duration = Duration::from_secs(300);
/// A Nyx block takes a little less, so the old epoch is not dropped too early.
const SECONDS_PER_BLOCK: u64 = 6;

/// What the last look at the network gave.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FoundRelays {
    pub epoch_id: u64,
    pub epoch_seed: String,
    pub checked_at_ms: u64,
    pub relays: usize,
    /// Topology of this epoch. `None` if there were too few relays.
    pub primary: Option<String>,
    /// Topology of the previous epoch, for the time after the change.
    pub grace: Option<String>,
}

impl FoundRelays {
    /// The choice "Automatic", with what is known so far.
    pub fn record(&self) -> TopologyRecord {
        let usable = self.primary.is_some();
        TopologyRecord {
            id: AUTO_ID.to_string(),
            name: AUTO_NAME.to_string(),
            path: String::new(),
            relays: if usable { self.relays } else { 0 },
            imported_at_ms: self.checked_at_ms,
            epoch_id: if usable { self.epoch_id } else { 0 },
            fingerprint: String::new(),
            signed: false,
        }
    }
}

/// An answer that can be used now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub found: FoundRelays,
    /// Unix time until which the previous epoch is also accepted.
    pub grace_until: Option<u64>,
    /// When an open connection should look again.
    pub next_look: Duration,
}

/// The previous epoch still counts for a while, so there is no hurry after a change. Peers
/// take a small part of that time at random, and do not all ask the servers at once.
fn next_look(config: &DiscoveryConfig, soonest: Duration) -> Duration {
    let some_time = Duration::from_secs(config.grace_blocks * SECONDS_PER_BLOCK / 100 + 1);
    soonest.max(some_time) + some_time.mul_f64(rand::thread_rng().gen())
}

/// Find the relays of the current epoch. `saved` is the result of the last call.
pub async fn find(
    config: &DiscoveryConfig,
    http: &dyn DiscoveryHttp,
    saved: FoundRelays,
    now_ms: u64,
) -> Result<Answer, String> {
    match look(config, http, &saved, now_ms).await {
        Ok(answer) => Ok(answer),
        Err(err) if saved.primary.is_some() && now_ms < saved.checked_at_ms + KEEP_MS => {
            tracing::warn!("using the relays found earlier: {err}");
            Ok(Answer {
                found: saved,
                grace_until: None,
                next_look: next_look(config, WITHOUT_ANSWER),
            })
        }
        Err(err) => Err(err),
    }
}

async fn look(
    config: &DiscoveryConfig,
    http: &dyn DiscoveryHttp,
    saved: &FoundRelays,
    now_ms: u64,
) -> Result<Answer, String> {
    let slow = |_| "the Nym network did not answer in time".to_string();
    let epochs = tokio::time::timeout(EPOCH_TIMEOUT, resolve_epochs(config, http))
        .await
        .map_err(slow)?
        .map_err(|e| e.to_string())?;
    let found = if still_valid(saved, &epochs, now_ms) {
        saved.clone()
    } else {
        let report = tokio::time::timeout(
            LIST_TIMEOUT,
            discover_unsigned_topology_report_with(config, http),
        )
        .await
        .map_err(slow)?
        .map_err(|e| e.to_string())?;
        let json = |topology| unsigned_topology_to_json(topology).map_err(|e| e.to_string());
        let (primary, grace) = match &report.discovered {
            Some(topologies) => (
                Some(json(&topologies.primary)?),
                topologies.grace.as_ref().map(json).transpose()?,
            ),
            None => (None, None),
        };
        FoundRelays {
            epoch_id: report.metadata.epoch_id,
            epoch_seed: hex::encode(report.metadata.epoch_seed.as_bytes()),
            checked_at_ms: now_ms,
            relays: report.metadata.usable_relays,
            primary,
            grace,
        }
    };
    let passed = epochs.primary.latest_height - epochs.primary.boundary_height;
    let grace_until = (epochs.grace.is_some() && found.grace.is_some())
        .then(|| now_ms / 1000 + config.grace_blocks.saturating_sub(passed) * SECONDS_PER_BLOCK);
    Ok(Answer {
        found,
        grace_until,
        next_look: next_look(config, next_check(&epochs, &config.epoch_rules())),
    })
}

fn still_valid(saved: &FoundRelays, epochs: &ResolvedEpochPair, now_ms: u64) -> bool {
    let same_epoch = saved.epoch_id == epochs.primary.epoch_id
        && saved.epoch_seed == hex::encode(epochs.primary.epoch_seed.as_bytes());
    same_epoch && (saved.primary.is_some() || now_ms < saved.checked_at_ms + LOOK_AGAIN_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_blind_sdk::MapDiscoveryHttp;

    const HOUR_MS: u64 = 60 * 60 * 1000;

    fn config() -> DiscoveryConfig {
        DiscoveryConfig {
            nyx_rpc_urls: vec!["http://rpc.test".to_string()],
            node_status_urls: vec!["http://nodes.test".to_string()],
            epoch_blocks: 100,
            grace_blocks: 10,
            ..DiscoveryConfig::default()
        }
    }

    /// The chain at `height`, and a list of Nym nodes that nobody has announced a relay on.
    fn network(height: u64, with_nodes: bool) -> MapDiscoveryHttp {
        let mut http = MapDiscoveryHttp::new();
        http.insert(
            "http://rpc.test/status",
            format!(r#"{{"result":{{"sync_info":{{"latest_block_height":"{height}"}}}}}}"#),
        );
        for (block, hash) in [(100, "BB"), (200, "AA"), (300, "CC")] {
            http.insert(
                format!("http://rpc.test/block?height={block}"),
                format!(
                    r#"{{"result":{{"block_id":{{"hash":"{}"}}}}}}"#,
                    hash.repeat(32)
                ),
            );
        }
        if with_nodes {
            http.insert(
                "http://nodes.test/explorer/v3/nym-nodes?page=0&size=200",
                r#"{"total":1,"items":[{"node_id":7,"description":{"details":"Hello"}}]}"#,
            );
        }
        http
    }

    async fn empty_network_seen_at(now_ms: u64) -> FoundRelays {
        find(
            &config(),
            &network(250, true),
            FoundRelays::default(),
            now_ms,
        )
        .await
        .unwrap()
        .found
    }

    fn with_relays(mut found: FoundRelays) -> FoundRelays {
        found.relays = 5;
        found.primary = Some("this epoch".to_string());
        found.grace = Some("the one before".to_string());
        found
    }

    #[tokio::test]
    async fn too_few_relays_are_remembered_for_a_day() {
        let found = empty_network_seen_at(HOUR_MS).await;
        assert_eq!((found.epoch_id, found.relays), (2, 0));
        assert!(found.primary.is_none());
        assert_eq!(found.record().relays, 0);

        // Without the list of nodes, an answer proves that it was not read again.
        let silent = network(260, false);
        let later = find(&config(), &silent, found.clone(), 20 * HOUR_MS).await;
        assert_eq!(later.unwrap().found, found);
        assert!(find(&config(), &silent, found, 30 * HOUR_MS).await.is_err());
    }

    #[tokio::test]
    async fn found_relays_serve_the_whole_epoch_and_the_next_one_is_read_anew() {
        let found = with_relays(empty_network_seen_at(HOUR_MS).await);
        let late = find(
            &config(),
            &network(299, false),
            found.clone(),
            150 * HOUR_MS,
        )
        .await
        .unwrap();
        assert_eq!(late.found, found);
        assert_eq!(late.grace_until, None);

        let next = find(&config(), &network(301, true), found, 160 * HOUR_MS)
            .await
            .unwrap();
        assert_eq!((next.found.epoch_id, next.found.relays), (3, 0));
    }

    #[tokio::test]
    async fn the_previous_epoch_is_accepted_only_during_the_change() {
        let found = with_relays(empty_network_seen_at(HOUR_MS).await);
        let early = find(&config(), &network(204, false), found, 2 * HOUR_MS)
            .await
            .unwrap();
        assert_eq!(early.grace_until, Some(2 * 3600 + 6 * SECONDS_PER_BLOCK));
    }

    #[test]
    fn peers_look_again_at_different_times_well_within_the_change() {
        let config = DiscoveryConfig::default();
        let looks: Vec<u64> = (0..50)
            .map(|_| next_look(&config, Duration::from_secs(10)).as_secs())
            .collect();
        let change = config.grace_blocks * SECONDS_PER_BLOCK;
        assert!(looks.iter().all(|&s| s >= 600 && s < change / 10));
        assert!(looks.iter().any(|&s| s != looks[0]));
    }

    #[tokio::test]
    async fn without_an_answer_the_relays_found_earlier_are_used_for_a_week() {
        let found = with_relays(empty_network_seen_at(HOUR_MS).await);
        let down = MapDiscoveryHttp::new();
        let kept = find(&config(), &down, found.clone(), 100 * HOUR_MS).await;
        assert_eq!(kept.unwrap().found, found);
        assert!(find(&config(), &down, found, 200 * HOUR_MS).await.is_err());
        assert!(find(&config(), &down, FoundRelays::default(), 0)
            .await
            .is_err());
    }
}
