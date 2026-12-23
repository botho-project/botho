// Copyright (c) 2024 Botho Foundation

//! Bounded per-peer sync history retained across disconnects (#2132, #2136).
//!
//! Keeping negative sync progress and adaptive batch limits keyed by [`PeerId`]
//! across disconnect/reconnect prevents peers from resetting counters or height
//! credibility by dropping and re-establishing connections, while bounding the
//! table size prevents unbounded memory growth under Sybil churn.

use libp2p::PeerId;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use super::BLOCKS_PER_REQUEST;
use crate::network::reputation::BAN_BASE_DURATION;

/// Maximum number of distinct peers whose sync history is retained across
/// disconnects.
pub const MAX_REMEMBERED_SYNC_PEERS: usize = 1024;

/// How long a disproved advertised height ceiling stays in effect for a peer
/// (#2136), including across disconnects.
pub const DISCREDITED_HEIGHT_TTL: Duration = BAN_BASE_DURATION;

/// Consecutive `ResponseTooLarge` step-downs from one peer without an
/// intervening validated, committed block batch before charging reputation and
/// rotating to an alternative peer if one is available (#2132).
pub const OVERSIZED_PENALTY_THRESHOLD: u32 = 3;

/// Per-peer sync state retained across disconnects (#2132, #2136).
#[derive(Debug, Clone)]
pub(super) struct PeerSyncMemory {
    /// Consecutive block replies from this peer that failed to substantiate a
    /// claimed height above our tip (empty batches, or tiny under-count
    /// trickles with `has_more == true` below the peer's claimed height)
    /// (#2136).
    pub shortfall_replies: u32,
    /// Discredited height ceiling `(max_credible_height, expires_at)` set when
    /// the peer's own reported height was disproved (#2136).
    pub height_ceiling: Option<(u64, Instant)>,
    /// Lowest height at which this peer answered empty to a speculative
    /// gossip-hint probe (#2136). Cleared once `local_height` reaches it or the
    /// peer itself reports at least that height via `GetStatus`.
    pub gossip_empty_height: Option<u64>,
    /// Adaptive `GetBlocks` count ceiling (#2075, #2132). Halves on
    /// `ResponseTooLarge` and grows gradually on validated committed batches.
    pub batch_limit: u32,
    /// Consecutive `ResponseTooLarge` step-downs without an intervening
    /// validated, committed block batch (#2132).
    pub uncompensated_oversized: u32,
}

impl Default for PeerSyncMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl PeerSyncMemory {
    pub fn new() -> Self {
        Self {
            shortfall_replies: 0,
            height_ceiling: None,
            gossip_empty_height: None,
            batch_limit: BLOCKS_PER_REQUEST,
            uncompensated_oversized: 0,
        }
    }

    /// Return the active discredited height ceiling at `now`, clearing it if it
    /// has expired.
    pub fn active_height_ceiling(&mut self, now: Instant) -> Option<u64> {
        match self.height_ceiling {
            Some((ceiling, until)) if now < until => Some(ceiling),
            Some(_) => {
                self.height_ceiling = None;
                None
            }
            None => None,
        }
    }

    /// Non-mutating check for an active discredited height ceiling at `now`.
    pub fn peek_height_ceiling(&self, now: Instant) -> Option<u64> {
        self.height_ceiling
            .and_then(|(ceiling, until)| (now < until).then_some(ceiling))
    }

    /// Gently grow the adaptive batch ceiling after a validated, committed
    /// block batch (#2132): `+1` in the dense regime (`1..=7`) and `+25%`
    /// thereafter, capped at [`BLOCKS_PER_REQUEST`].
    pub fn grow_batch_limit(&mut self) {
        if self.batch_limit < BLOCKS_PER_REQUEST {
            let step = (self.batch_limit / 4).max(1);
            self.batch_limit = self
                .batch_limit
                .saturating_add(step)
                .min(BLOCKS_PER_REQUEST);
        }
    }
}

/// Bounded LRU map of [`PeerSyncMemory`] entries keyed by [`PeerId`].
#[derive(Debug)]
pub(super) struct PeerMemoryCache {
    entries: HashMap<PeerId, (u64, PeerSyncMemory)>,
    capacity: usize,
    seq: u64,
}

impl Default for PeerMemoryCache {
    fn default() -> Self {
        Self::with_capacity(MAX_REMEMBERED_SYNC_PEERS)
    }
}

impl PeerMemoryCache {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            seq: 0,
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    pub fn get(&self, peer: &PeerId) -> Option<&PeerSyncMemory> {
        self.entries.get(peer).map(|(_, mem)| mem)
    }

    pub fn get_mut(&mut self, peer: &PeerId) -> Option<&mut PeerSyncMemory> {
        let seq = self.next_seq();
        let entry = self.entries.get_mut(peer)?;
        entry.0 = seq;
        Some(&mut entry.1)
    }

    /// Return the mutable entry for `peer`, inserting a default entry if
    /// absent. When at capacity, evicts the least-recently-touched disconnected
    /// peer (or the overall LRU peer if every remembered peer is connected).
    pub fn get_or_insert(
        &mut self,
        peer: PeerId,
        connected: &HashSet<PeerId>,
    ) -> &mut PeerSyncMemory {
        let seq = self.next_seq();
        if self.entries.contains_key(&peer) {
            let entry = self.entries.get_mut(&peer).expect("checked contains_key");
            entry.0 = seq;
            return &mut entry.1;
        }

        if self.entries.len() >= self.capacity {
            let victim = self
                .entries
                .iter()
                .filter(|(p, _)| !connected.contains(p))
                .min_by_key(|(_, (s, _))| *s)
                .or_else(|| self.entries.iter().min_by_key(|(_, (s, _))| *s))
                .map(|(p, _)| *p);
            if let Some(victim) = victim {
                self.entries.remove(&victim);
            }
        }

        &mut self
            .entries
            .entry(peer)
            .or_insert_with(|| (seq, PeerSyncMemory::new()))
            .1
    }

    pub fn remove(&mut self, peer: &PeerId) {
        self.entries.remove(peer);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_disconnected_peer_when_full() {
        let mut cache = PeerMemoryCache::with_capacity(2);
        let p1 = PeerId::random();
        let p2 = PeerId::random();
        let p3 = PeerId::random();
        let connected = HashSet::from([p1]);

        cache.get_or_insert(p1, &connected).shortfall_replies = 1;
        cache.get_or_insert(p2, &connected).shortfall_replies = 2;
        assert_eq!(cache.len(), 2);

        // p1 is older, but still connected; p2 is disconnected, so p2 is evicted.
        cache.get_or_insert(p3, &connected).shortfall_replies = 3;
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&p1).is_some());
        assert!(cache.get(&p2).is_none());
        assert!(cache.get(&p3).is_some());
    }
}
