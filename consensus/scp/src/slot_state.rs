// Copyright (c) 2018-2022 The Botho Foundation

//! The state held by a single slot.
//!
//! Captured for diagnostics and authenticated local crash recovery.

use crate::{
    ballot::Ballot,
    msg::*,
    slot::{Phase, Slot},
    SlotIndex, Value,
};
use bth_common::{HashSet, NodeID};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fmt::Display,
    time::{Duration, Instant},
};

/// Serializable slot state used for debugging purposes.
#[derive(Clone, Serialize, Deserialize)]
pub struct SlotState<V: Value> {
    /// Current slot number.
    slot_index: SlotIndex,

    /// Local node ID.
    node_id: NodeID,

    /// List of highest messages from each node.
    /// This is not stored as a HashMap since it simplifies serialization. The
    /// node id is part of the message so that can be derived.
    M: Vec<Msg<V>>,

    /// Set of values that have been proposed, but not yet voted for.
    W: HashSet<V>,

    /// Set of values we have voted to nominate.
    X: HashSet<V>,

    /// Set of values we have accepted as nominated.
    Y: HashSet<V>,

    /// Set of values we have confirmed as nominated.
    Z: HashSet<V>,

    /// Current ballot we are trying to pass.
    B: Ballot<V>,

    /// The highest accepted prepared ballot, if any.
    P: Option<Ballot<V>>,

    /// The highest accepted prepared ballot that is less-than-and-incompatible
    /// with P.
    PP: Option<Ballot<V>>,

    /// In Prepare: the highest ballot that this node confirms prepared, if any.
    /// In Commit: the highest ballot that this node accepts committed, if any.
    /// In Externalize: The highest ballot that this node confirms committed.
    H: Option<Ballot<V>>,

    /// In Prepare: The lowest ballot that this node votes to commit, if any.
    /// In Commit: The lowest ballot that this node accepts committed, if any.
    /// In Externalize: The lowest ballot that this node confirms committed.
    /// Invariant: if C is Some, C \lesssim H \lesssim B
    C: Option<Ballot<V>>,

    /// Current phase of the protocol.
    phase: Phase,

    /// Last message sent by us.
    last_sent_msg: Option<Msg<V>>,

    /// Max priority peers - nodes from which we listen to value nominations.
    max_priority_peers: HashSet<NodeID>,

    /// Current nomination round number.
    nominate_round: u32,

    /// List of values that have been checked to be valid for the current slot.
    /// We can cache this and save on validation calls since the ledger doesn't
    /// change during a slot.
    valid_values: BTreeSet<V>,
}
impl<V: Value, ValidationError: Display> From<&Slot<V, ValidationError>> for SlotState<V> {
    fn from(src: &Slot<V, ValidationError>) -> Self {
        Self {
            slot_index: src.slot_index,
            node_id: src.node_id.clone(),
            M: src.M.values().cloned().collect(),
            W: src.W.clone(),
            X: src.X.clone(),
            Y: src.Y.clone(),
            Z: src.Z.clone(),
            B: src.B.clone(),
            P: src.P.clone(),
            PP: src.PP.clone(),
            H: src.H.clone(),
            C: src.C.clone(),
            phase: src.phase,
            last_sent_msg: src.last_sent_msg.clone(),
            max_priority_peers: src.max_priority_peers.clone(),
            nominate_round: src.nominate_round,
            valid_values: src.valid_values.clone(),
        }
    }
}

/// Continuation state for one local SCP slot. Before deserializing this data
/// the application must authenticate its origin and bind it to the durable
/// signer, network, configuration, slot, parent and last published statement.
#[derive(Clone, Serialize, Deserialize)]
pub struct SlotCheckpoint<V: Value> {
    state: SlotState<V>,
    quorum: crate::QuorumSet,
    nomination_remaining: Option<Duration>,
    ballot_remaining: Option<Duration>,
    round_interval: Duration,
    ballot_interval: Duration,
}
impl<V: Value> SlotCheckpoint<V> {
    pub(crate) fn capture<E: Display>(slot: &Slot<V, E>) -> Self {
        let now = Instant::now();
        Self {
            state: slot.into(),
            quorum: slot.quorum_set.clone(),
            nomination_remaining: slot
                .next_nominate_round_at
                .map(|at| at.saturating_duration_since(now)),
            ballot_remaining: slot
                .next_ballot_at
                .map(|at| at.saturating_duration_since(now)),
            round_interval: slot.base_round_interval,
            ballot_interval: slot.base_ballot_interval,
        }
    }

    /// Values which must be independently validated against the restored
    /// parent.
    pub fn validated_values(&self) -> &BTreeSet<V> {
        &self.state.valid_values
    }

    pub(crate) fn install<E: Display>(
        self,
        slot: &mut Slot<V, E>,
        expected: &Msg<V>,
    ) -> Result<(), String> {
        let state = self.state;
        if state.node_id != slot.node_id
            || self.quorum != slot.quorum_set
            || state.slot_index != slot.slot_index
            || state.last_sent_msg.as_ref() != Some(expected)
            || state.nominate_round == 0
            || (state.phase == Phase::Externalize)
                != matches!(expected.topic, Topic::Externalize(_))
        {
            return Err("checkpoint differs from local slot or signed statement".into());
        }
        let now = Instant::now();
        let resume_timer = |delay: Option<Duration>| {
            delay
                .map(|d| {
                    now.checked_add(d)
                        .ok_or_else(|| "checkpoint timer exceeds clock range".to_owned())
                })
                .transpose()
        };
        slot.next_nominate_round_at = resume_timer(self.nomination_remaining)?;
        slot.next_ballot_at = resume_timer(self.ballot_remaining)?;
        slot.base_round_interval = self.round_interval;
        slot.base_ballot_interval = self.ballot_interval;
        for msg in state.M {
            if msg.slot_index != slot.slot_index
                || slot.M.insert(msg.sender_id.clone(), msg).is_some()
            {
                return Err("incorrect or duplicate peer in local checkpoint".into());
            }
        }
        slot.W = state.W;
        slot.X = state.X;
        slot.Y = state.Y;
        slot.Z = state.Z;
        slot.B = state.B;
        slot.P = state.P;
        slot.PP = state.PP;
        // Older builds could save a commit vote at counter zero, which peers
        // read as no vote. Clear it so that the Prepare phase recomputes one.
        slot.C = state
            .C
            .filter(|c| c.N > 0 || !matches!(state.phase, Phase::NominatePrepare | Phase::Prepare));
        slot.H = state.H;
        slot.phase = state.phase;
        slot.last_sent_msg = state.last_sent_msg;
        slot.max_priority_peers = state.max_priority_peers;
        slot.nominate_round = state.nominate_round;
        slot.valid_values = state.valid_values;
        Ok(())
    }
}
