// Copyright (c) 2018-2022 The Botho Foundation

//! A node determines whether transactions are valid, and participates in voting
//! with the members of its quorum set.
use crate::{
    msg::{ExternalizePayload, Msg, Topic},
    slot::{CombineFn, ScpSlot, Slot, SlotMetrics, SlotValidityFn, ValidityFn},
    QuorumSet, ScpNode, SlotIndex, Value,
};
use bth_common::{
    logger::{log, Logger},
    HashMap, NodeID,
};
use std::{collections::BTreeSet, fmt::Display, mem, sync::Arc, time::Duration};

/// Default limit on number of externalized slots to store.
const MAX_EXTERNALIZED_SLOTS: usize = 1;

/// A node participates in federated voting.
pub struct Node<V: Value, ValidationError: Clone + Display> {
    /// Local node ID.
    pub ID: NodeID,

    /// Local node quorum set.
    pub Q: QuorumSet,

    /// The current slot that this node is attempting to reach consensus on.
    current_slot: Box<dyn ScpSlot<V>>,

    /// Maximum number of stored externalized slots.
    max_externalized_slots: usize,

    /// A queue of externalized slots, ordered by increasing slot index.
    externalized_slots: Vec<Box<dyn ScpSlot<V>>>,

    /// Application-specific validation of value, for a given slot. Each slot
    /// is created with this function bound to its own index (see
    /// [`Self::slot_validity_fn`]).
    validity_fn: SlotValidityFn<V, ValidationError>,

    /// Application-specific function for combining multiple values. Must be
    /// deterministic.
    combine_fn: CombineFn<V, ValidationError>,

    /// Logger.
    logger: Logger,

    /// Sets the 'base round timeout' and the 'base ballot timeout' when
    /// creating a slot. (Defaults to 1 second to match the SCP whitepaper
    /// specification.)
    pub scp_timebase: Duration,
}

impl<V: Value, ValidationError: Clone + Display + 'static> Node<V, ValidationError> {
    /// Propose locally and return the outgoing message and the slot's whole-set
    /// admission result. A frozen nomination may return an earlier message.
    pub fn propose_values_with_admission(
        &mut self,
        values: BTreeSet<V>,
    ) -> Result<(Option<Msg<V>>, bool), String> {
        if values.is_empty() {
            log::error!(self.logger, "propose_values called with 0 values.");
            return Ok((None, false));
        }
        let (message, all_admitted) = self.current_slot.propose_values_with_admission(&values)?;
        if let Some(Msg {
            topic: Topic::Externalize(payload),
            ..
        }) = &message
        {
            self.externalize(payload)?;
        }
        Ok((message, all_admitted))
    }

    /// Creates a new Node.
    ///
    /// # Arguments
    /// * `node_id` - This node's ID.
    /// * `quorum_set` - This node's quorum set.
    /// * `validity_fn` - Validates a value.
    /// * `combine_fn` - Combines a set of values into a composite value (i.e.
    ///   block).
    /// * `current_slot_index` - Index of the slot to begin performing consensus
    ///   on.
    /// * `logger`
    pub fn new(
        node_id: NodeID,
        quorum_set: QuorumSet,
        validity_fn: ValidityFn<V, ValidationError>,
        combine_fn: CombineFn<V, ValidationError>,
        current_slot_index: SlotIndex,
        logger: Logger,
    ) -> Self {
        let slot_agnostic: SlotValidityFn<V, ValidationError> =
            Arc::new(move |_slot_index, value| validity_fn(value));
        Self::new_slot_aware(
            node_id,
            quorum_set,
            slot_agnostic,
            combine_fn,
            current_slot_index,
            logger,
        )
    }

    /// Creates a new Node whose value validity may depend on the slot.
    ///
    /// Identical to [`Self::new`], except that `validity_fn` also receives the
    /// index of the slot the value is being validated for. The index is bound
    /// when the slot is created, so a slot's checks always name that slot,
    /// including checks made after the node has moved on to a later slot
    /// (messages for a retained externalized slot) and the post-externalize
    /// re-check in `externalize`.
    pub fn new_slot_aware(
        node_id: NodeID,
        quorum_set: QuorumSet,
        validity_fn: SlotValidityFn<V, ValidationError>,
        combine_fn: CombineFn<V, ValidationError>,
        current_slot_index: SlotIndex,
        logger: Logger,
    ) -> Self {
        let slot = Slot::new(
            node_id,
            quorum_set,
            current_slot_index,
            Self::bind_slot(&validity_fn, current_slot_index),
            combine_fn.clone(),
            logger.clone(),
        );

        Self::with_initial_slot(slot, validity_fn, combine_fn, logger)
    }

    fn with_initial_slot(
        slot: Slot<V, ValidationError>,
        validity_fn: SlotValidityFn<V, ValidationError>,
        combine_fn: CombineFn<V, ValidationError>,
        logger: Logger,
    ) -> Self {
        Self {
            ID: slot.node_id.clone(),
            Q: slot.quorum_set.clone(),
            current_slot: Box::new(slot),
            max_externalized_slots: MAX_EXTERNALIZED_SLOTS,
            externalized_slots: Vec::new(),
            validity_fn,
            combine_fn,
            logger,
            scp_timebase: Duration::from_millis(1000),
        }
    }

    /// Capture a current or retained externalized slot at a publish boundary.
    pub fn checkpoint(&self, index: SlotIndex) -> Option<crate::slot_state::SlotCheckpoint<V>> {
        if index == self.current_slot.get_index() {
            Some(self.current_slot.checkpoint())
        } else {
            self.get_externalized_slot(index)
                .map(|slot| slot.checkpoint())
        }
    }

    /// Continue from an authenticated local checkpoint and its independently
    /// verified outgoing statement. Check every cached value against the
    /// restored parent before the node can process messages or vote.
    pub fn from_checkpoint(
        expected: &Msg<V>,
        checkpoint: crate::slot_state::SlotCheckpoint<V>,
        validity: SlotValidityFn<V, ValidationError>,
        combine: CombineFn<V, ValidationError>,
        logger: Logger,
    ) -> Result<Self, String> {
        expected.validate()?;
        for value in checkpoint.validated_values() {
            validity(expected.slot_index, value).map_err(|e| e.to_string())?;
        }
        let mut slot = Slot::new(
            expected.sender_id.clone(),
            expected.quorum_set.clone(),
            expected.slot_index,
            Self::bind_slot(&validity, expected.slot_index),
            combine.clone(),
            logger.clone(),
        );
        checkpoint.install(&mut slot, expected)?;
        let mut node = Self::with_initial_slot(slot, validity, combine, logger);
        if let Topic::Externalize(payload) = &expected.topic {
            node.externalize(payload)?;
        }
        Ok(node)
    }

    /// `validity_fn` with `slot_index` bound, as one slot's [`ValidityFn`].
    fn bind_slot(
        validity_fn: &SlotValidityFn<V, ValidationError>,
        slot_index: SlotIndex,
    ) -> ValidityFn<V, ValidationError> {
        let validity_fn = validity_fn.clone();
        Arc::new(move |value| validity_fn(slot_index, value))
    }

    /// This node's validity function bound to `slot_index`.
    fn slot_validity_fn(&self, slot_index: SlotIndex) -> ValidityFn<V, ValidationError> {
        Self::bind_slot(&self.validity_fn, slot_index)
    }

    // Record the values externalized by the current slot and advance the current
    // slot.
    fn externalize(&mut self, payload: &ExternalizePayload<V>) -> Result<(), String> {
        let slot_index = self.current_slot.get_index();

        // Log an error if any invalid values were externalized.
        // This is be redundant, but may be helpful during development.
        for value in &payload.C.X {
            if let Err(e) = (self.validity_fn)(slot_index, value) {
                log::error!(
                    self.logger,
                    "Slot {} externalized invalid value: {:?}, {}",
                    slot_index,
                    value,
                    e
                );
            }
        }

        let next_slot = Box::new(Slot::new(
            self.ID.clone(),
            self.Q.clone(),
            slot_index + 1,
            self.slot_validity_fn(slot_index + 1),
            self.combine_fn.clone(),
            self.logger.clone(),
        ));

        // Advance to the next slot.
        let externalized_slot = mem::replace(&mut self.current_slot, next_slot);

        self.push_externalized_slot(externalized_slot);

        Ok(())
    }

    /// Push an externalized slot into the queue of externalized slots.
    fn push_externalized_slot(&mut self, slot: Box<dyn ScpSlot<V>>) {
        self.externalized_slots.push(slot);
        while self.externalized_slots.len() > self.max_externalized_slots {
            // Remove the first slot, which is the oldest.
            self.externalized_slots.remove(0);
        }
    }

    /// Get the externalized slot, if any.
    fn get_externalized_slot(&self, slot_index: SlotIndex) -> Option<&dyn ScpSlot<V>> {
        self.externalized_slots
            .iter()
            .find(|slot| slot.get_index() == slot_index)
            .map(|slot| slot.as_ref())
    }
}

impl<V: Value, ValidationError: Clone + Display + 'static> ScpNode<V> for Node<V, ValidationError> {
    fn node_id(&self) -> NodeID {
        self.ID.clone()
    }

    fn quorum_set(&self) -> QuorumSet {
        self.Q.clone()
    }

    /// Replace this node's quorum set, rebuilding the current slot at its
    /// existing index with the new membership/threshold. Any in-progress slot
    /// state and stored externalized slots are abandoned, so callers must only
    /// invoke this at a slot boundary.
    fn set_quorum_set(&mut self, quorum_set: QuorumSet) {
        let slot_index = self.current_slot.get_index();

        log::info!(
            self.logger,
            "Reconfiguring quorum set at slot {}: threshold={}, members={}",
            slot_index,
            quorum_set.threshold,
            quorum_set.members.len()
        );

        self.Q = quorum_set.clone();

        self.current_slot = Box::new(Slot::new(
            self.ID.clone(),
            quorum_set,
            slot_index,
            self.slot_validity_fn(slot_index),
            self.combine_fn.clone(),
            self.logger.clone(),
        ));

        self.externalized_slots.clear();
    }

    fn propose_values(&mut self, values: BTreeSet<V>) -> Result<Option<Msg<V>>, String> {
        self.propose_values_with_admission(values)
            .map(|(message, _)| message)
    }

    /// Handle an incoming message from the network.
    fn handle_message(&mut self, msg: &Msg<V>) -> Result<Option<Msg<V>>, String> {
        let outgoing_messages = self.handle_messages(vec![msg.clone()])?;
        Ok(outgoing_messages.first().cloned())
    }

    /// Handle incoming message from the network.
    fn handle_messages(&mut self, msgs: Vec<Msg<V>>) -> Result<Vec<Msg<V>>, String> {
        // Omit messages from self.
        let (msgs_from_peers, msgs_from_self): (Vec<_>, Vec<_>) =
            msgs.into_iter().partition(|msg| msg.sender_id != self.ID);

        if !msgs_from_self.is_empty() {
            log::error!(
                self.logger,
                "Received {} messages from self.",
                msgs_from_self.len()
            );
        }

        // Omit messages for future slots.
        let (msgs_to_process, future_msgs): (Vec<_>, Vec<_>) = msgs_from_peers
            .into_iter()
            .partition(|msg| msg.slot_index <= self.current_slot.get_index());

        if !future_msgs.is_empty() {
            log::error!(
                self.logger,
                "Received {} messages for future slots.",
                future_msgs.len()
            );
        }

        // Group messages by slot index.
        let mut slot_index_to_msgs: HashMap<SlotIndex, Vec<Msg<V>>> = Default::default();
        for msg in msgs_to_process {
            slot_index_to_msgs
                .entry(msg.slot_index)
                .or_insert_with(Vec::new)
                .push(msg);
        }

        // Messages emitted by this node that should be sent to the network.
        let mut outbound_msgs: Vec<_> = Vec::new();

        // Handle messages for recent externalized slots. Messages for older slots are
        // ignored.
        for slot in self.externalized_slots.iter_mut() {
            if let Some(msgs) = slot_index_to_msgs.get(&slot.get_index()) {
                if let Some(response) = slot.handle_messages(msgs)? {
                    outbound_msgs.push(response);
                }
            }
        }

        // Handle messages for current slot.
        if let Some(msgs) = slot_index_to_msgs.get(&self.current_slot.get_index()) {
            if let Some(response) = self.current_slot.handle_messages(msgs)? {
                if let Topic::Externalize(ext_payload) = &response.topic {
                    self.externalize(ext_payload)?;
                }
                outbound_msgs.push(response);
            }
        }

        Ok(outbound_msgs)
    }

    /// Maximum number of stored externalized slots.
    fn max_externalized_slots(&self) -> usize {
        self.max_externalized_slots
    }

    /// Set the maximum number of stored externalized slots. Must be non-zero.
    fn set_max_externalized_slots(&mut self, n: usize) {
        debug_assert!(n > 0);
        self.max_externalized_slots = n;
    }

    /// Get externalized values for a given slot index, if any.
    fn get_externalized_values(&self, slot_index: SlotIndex) -> Option<Vec<V>> {
        self.get_externalized_slot(slot_index).and_then(|slot| {
            let msg = slot.get_last_message_sent()?;
            if let Topic::Externalize(payload) = msg.topic {
                Some(payload.C.X)
            } else {
                // Slot exists but hasn't externalized - shouldn't happen but handle gracefully
                log::warn!(
                    self.logger,
                    "Unexpected: externalized slot {} has non-Externalize message",
                    slot_index
                );
                None
            }
        })
    }

    /// Process pending timeouts.
    fn process_timeouts(&mut self) -> Vec<Msg<V>> {
        let messages = self.current_slot.process_timeouts();
        // Timeouts drive the same ballot protocol as incoming messages. Publish
        // its decision and retain the completed slot before the application
        // considers another proposal, just as handle_messages/propose_values do.
        for message in &messages {
            if let Topic::Externalize(payload) = &message.topic {
                if let Err(error) = self.externalize(payload) {
                    log::error!(
                        self.logger,
                        "Failed to record timeout externalization: {}",
                        error
                    );
                }
                break;
            }
        }
        messages
    }

    fn get_rebroadcast_messages(&self) -> Vec<Msg<V>> {
        let current = self.current_slot.get_last_message_sent();
        let previous = self
            .current_slot
            .get_index()
            .checked_sub(1)
            .and_then(|index| self.get_externalized_slot(index))
            .and_then(|slot| slot.get_last_message_sent());
        // Previous slot's Externalize first: a peer still on that slot with
        // only nomination state may anchor forward on the current-slot
        // message and then discard the Externalize as an old slot.
        previous.into_iter().chain(current).collect()
    }

    /// Get the current slot's index.
    fn current_slot_index(&self) -> SlotIndex {
        self.current_slot.get_index()
    }

    /// Get metrics for the current slot.
    fn get_current_slot_metrics(&self) -> SlotMetrics {
        self.current_slot.get_metrics()
    }

    fn get_retained_values(&self) -> BTreeSet<V> {
        let mut values = self.current_slot.get_validated_values();
        for slot in &self.externalized_slots {
            values.extend(slot.get_validated_values());
        }
        values
    }

    /// Get the slot internal state (for debug purposes).
    fn get_slot_debug_snapshot(&mut self, slot_index: SlotIndex) -> Option<String> {
        if slot_index == self.current_slot_index() {
            Some(self.current_slot.get_debug_snapshot())
        } else {
            self.get_externalized_slot(slot_index)
                .map(|slot| slot.get_debug_snapshot())
        }
    }

    /// Set the node's current slot index, abandoning any current and
    /// externalized slots.
    fn reset_slot_index(&mut self, slot_index: SlotIndex) {
        // The slot index should only increase.
        debug_assert!(slot_index > self.current_slot_index());

        self.current_slot = Box::new(Slot::new(
            self.ID.clone(),
            self.Q.clone(),
            slot_index,
            self.slot_validity_fn(slot_index),
            self.combine_fn.clone(),
            self.logger.clone(),
        ));

        self.externalized_slots.clear();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{ballot::Ballot, msg::*, slot::MockScpSlot, test_utils::*};
    use bth_common::logger::test_with_logger;
    use maplit::btreeset;
    use std::sync::Arc;

    fn get_node(
        slot_index: SlotIndex,
        logger: Logger,
    ) -> Node<&'static str, TransactionValidationError> {
        let node_id = test_node_id(1);
        let quorum_set = QuorumSet::new_with_node_ids(1, vec![test_node_id(2)]);
        Node::<&'static str, TransactionValidationError>::new(
            node_id,
            quorum_set,
            Arc::new(trivial_validity_fn),
            Arc::new(trivial_combine_fn),
            slot_index,
            logger,
        )
    }

    #[test_with_logger]
    // A slot-aware validity function sees the index of the slot each check is
    // made for, and a slot re-created at a later index validates for that
    // index (#1920).
    fn test_slot_aware_validity_binds_slot_index(logger: Logger) {
        use std::sync::Mutex;

        let seen: Arc<Mutex<Vec<SlotIndex>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        // "late" is valid only for slot 9.
        let validity_fn: SlotValidityFn<&'static str, TransactionValidationError> =
            Arc::new(move |slot_index, value: &&'static str| {
                recorder.lock().unwrap().push(slot_index);
                if *value == "late" && slot_index != 9 {
                    Err(TransactionValidationError)
                } else {
                    Ok(())
                }
            });
        let mut node = Node::<&'static str, TransactionValidationError>::new_slot_aware(
            test_node_id(1),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(2)]),
            validity_fn,
            Arc::new(trivial_combine_fn),
            8,
            logger,
        );

        // Slot 8 rejects the value, so nothing is nominated.
        assert_eq!(node.propose_values(btreeset! {"late"}).unwrap(), None);
        assert_eq!(*seen.lock().unwrap(), vec![8]);

        // The same value is checked for slot 9, where it is valid and is
        // recorded among the slot's validated values.
        node.reset_slot_index(9);
        node.propose_values(btreeset! {"late"}).unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![8, 9]);
        assert!(node.get_retained_values().contains(&"late"));
    }

    #[test_with_logger]
    // Node::new should correctly initialize current_slot and externalized_slots.
    fn test_initialization(logger: Logger) {
        let node_id = test_node_id(1);
        let quorum_set = QuorumSet::new_with_node_ids(1, vec![test_node_id(2)]);
        let slot_index = 6;
        let node = Node::<u32, TransactionValidationError>::new(
            node_id.clone(),
            quorum_set.clone(),
            Arc::new(trivial_validity_fn),
            Arc::new(trivial_combine_fn),
            slot_index,
            logger,
        );

        assert_eq!(node.current_slot.get_index(), slot_index);
        assert_eq!(node.node_id(), node_id);
        assert_eq!(node.quorum_set(), quorum_set);

        // Initially, `externalized_slots` should be empty.
        assert!(node.externalized_slots.is_empty());
    }

    #[test_with_logger]
    // Should pass values to the appropriate slot.
    fn test_propose_values_no_outgoing_message(logger: Logger) {
        // type V = &'static str;
        let mut node = get_node(0, logger);

        // Should call `propose_values` on the current slot.
        let mut slot = MockScpSlot::new();
        slot.expect_propose_values_with_admission()
            .times(1)
            .return_const(Ok((None, true))); // No outgoing Msg.
        node.current_slot = Box::new(slot);

        // Should not call anything on an externalized slot.
        let externalized_slot = MockScpSlot::new();
        node.push_externalized_slot(Box::new(externalized_slot));

        let values = btreeset!["a", "b", "c"];
        assert_eq!(node.propose_values(values), Ok(None));
    }

    #[test_with_logger]
    // Should pass values to the appropriate slot and return the outgoing msg.
    fn test_propose_values_with_outgoing_message(logger: Logger) {
        let slot_index = 1;
        let mut node = get_node(slot_index, logger);

        // Should call `propose_values` on the current slot, which returns a Msg.
        let msg = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            slot_index,
            Topic::Nominate(NominatePayload {
                X: Default::default(),
                Y: Default::default(),
            }),
        );
        let mut slot = MockScpSlot::new();
        slot.expect_propose_values_with_admission()
            .times(1)
            .return_const(Ok((Some(msg.clone()), true))); //  Outgoing Msg, not an Externalize.
        node.current_slot = Box::new(slot);

        let values = btreeset!["a", "b", "c"];
        assert_eq!(node.propose_values(values), Ok(Some(msg)));
    }

    #[test_with_logger]
    // Should pass values to the appropriate slot, externalize the slot,  and return
    // the outgoing msg.
    fn test_propose_values_with_externalize(logger: Logger) {
        let slot_index = 4;
        let mut node = get_node(slot_index, logger);

        // Should call `propose_values` on the current slot, which returns a Msg.
        let msg = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            slot_index,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(4, &[]),
                HN: 3,
            }),
        );

        let mut slot = MockScpSlot::new();
        slot.expect_propose_values_with_admission()
            .times(1)
            .return_const(Ok((Some(msg.clone()), true))); //  Outgoing Msg, not an Externalize.
        slot.expect_get_index().return_const(slot_index);
        node.current_slot = Box::new(slot);

        let values = btreeset!["a", "b", "c"];
        assert_eq!(node.propose_values(values), Ok(Some(msg)));

        // The `slot_index` slot should now be extnalized, and current_slot should be at
        // `slot_index + 1`.
        assert_eq!(node.current_slot.get_index(), slot_index + 1);
        assert_eq!(node.externalized_slots.len(), 1);
        assert_eq!(node.externalized_slots[0].get_index(), slot_index)
    }

    #[test_with_logger]
    // Should omit messages from self.
    fn test_handle_messages_omit_from_self(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);

        // The current slot should not be called.
        let mut slot = MockScpSlot::new();
        slot.expect_get_index().return_const(slot_index);
        node.current_slot = Box::new(slot);

        // The recent externalized slot should not be called.
        let mut externalized_slot = MockScpSlot::new();
        externalized_slot
            .expect_get_index()
            .return_const(slot_index - 1);
        node.push_externalized_slot(Box::new(externalized_slot));

        let msg_from_self = Msg::new(
            node.ID.clone(),
            node.quorum_set(),
            slot_index,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(4, &[]),
                HN: 3,
            }),
        );

        match node.handle_messages(vec![msg_from_self.clone(), msg_from_self.clone()]) {
            Ok(outgoing_msgs) => assert_eq!(outgoing_msgs.len(), 0),
            Err(e) => panic!("Unexpected error {e:?}"),
        }
    }

    #[test_with_logger]
    // Should omit messages for future slots.
    fn test_handle_messages_omit_from_future(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);

        // The current slot should not be called.
        let mut slot = MockScpSlot::new();
        slot.expect_get_index().return_const(slot_index);
        node.current_slot = Box::new(slot);

        // The recent externalized slot should not be called.
        let mut externalized_slot = MockScpSlot::new();
        externalized_slot
            .expect_get_index()
            .return_const(slot_index - 1);
        node.push_externalized_slot(Box::new(externalized_slot));

        // A message from a peer for a future slot index.
        let msg_for_future_slot = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            2015, // Where we're going, we don't need roads.
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(4, &[]),
                HN: 3,
            }),
        );

        match node.handle_messages(vec![msg_for_future_slot]) {
            Ok(outgoing_msgs) => assert_eq!(outgoing_msgs.len(), 0),
            Err(e) => panic!("Unexpected error {e:?}"),
        }
    }

    #[test_with_logger]
    // Should omit messages that are too old.
    fn test_handle_messages_omit_old(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);

        // The current slot should not be called.
        let mut slot = MockScpSlot::new();
        slot.expect_get_index().return_const(slot_index);
        node.current_slot = Box::new(slot);

        // The recent externalized slot should not be called.
        let mut externalized_slot = MockScpSlot::new();
        externalized_slot
            .expect_get_index()
            .return_const(slot_index - 1);
        node.push_externalized_slot(Box::new(externalized_slot));

        // A message from an old slot.
        let msg_for_old_slot = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            1885, // Too old
            Topic::Nominate(NominatePayload {
                X: Default::default(),
                Y: Default::default(),
            }),
        );

        match node.handle_messages(vec![msg_for_old_slot]) {
            Ok(outgoing_msgs) => assert_eq!(outgoing_msgs.len(), 0),
            Err(e) => panic!("Unexpected error {e:?}"),
        }
    }

    #[test_with_logger]
    // Should pass messages to the current slot.
    fn test_handle_messages_current_slot(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);

        // The current slot should be called, and should return a message.
        let mut slot = MockScpSlot::new();
        {
            slot.expect_get_index().return_const(slot_index);

            let msg = Msg::new(
                node.ID.clone(),
                node.quorum_set(),
                slot_index,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(4, &[]),
                    HN: 3,
                }),
            );

            slot.expect_handle_messages()
                .times(1)
                .return_const(Ok(Some(msg)));
        }
        node.current_slot = Box::new(slot);

        // The recent externalized slot should not be called.
        let mut externalized_slot = MockScpSlot::new();
        externalized_slot
            .expect_get_index()
            .return_const(slot_index - 1);
        node.push_externalized_slot(Box::new(externalized_slot));

        let msg_for_current_slot = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            slot_index,
            Topic::Nominate(NominatePayload {
                X: Default::default(),
                Y: Default::default(),
            }),
        );

        match node.handle_messages(vec![msg_for_current_slot]) {
            Ok(outgoing_msgs) => assert_eq!(outgoing_msgs.len(), 1), // Should return a message.
            Err(e) => panic!("Unexpected error {e:?}"),
        }
    }

    #[test_with_logger]
    // Should pass messages to the correct externalized slot.
    fn test_handle_messages_externalized_slots(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);

        // The current slot should not be called.
        let mut slot = MockScpSlot::new();
        slot.expect_get_index().return_const(slot_index);
        node.current_slot = Box::new(slot);

        // The recently externalized slot should be called.
        let mut externalized_slot = MockScpSlot::new();
        {
            externalized_slot
                .expect_get_index()
                .return_const(slot_index - 1);

            let msg = Msg::new(
                node.ID.clone(),
                node.quorum_set(),
                slot_index - 1,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(4, &[]),
                    HN: 3,
                }),
            );

            externalized_slot
                .expect_handle_messages()
                .times(1)
                .return_const(Ok(Some(msg)));
        }
        node.push_externalized_slot(Box::new(externalized_slot));

        let msg_for_recent_slot = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
            slot_index - 1,
            Topic::Nominate(NominatePayload {
                X: Default::default(),
                Y: Default::default(),
            }),
        );

        match node.handle_messages(vec![msg_for_recent_slot]) {
            Ok(outgoing_msgs) => assert_eq!(outgoing_msgs.len(), 1), // Should return a message.
            Err(e) => panic!("Unexpected error {e:?}"),
        }
    }

    #[test_with_logger]
    // Rebroadcast re-sends the previous slot's Externalize and the current
    // slot's latest message, so a peer that lost the Externalize can finish
    // (#1544).
    fn test_get_rebroadcast_messages(logger: Logger) {
        let slot_index = 1985;
        let mut node = get_node(slot_index, logger);
        let nominate = Msg::new(
            node.ID.clone(),
            node.quorum_set(),
            slot_index,
            Topic::Nominate(NominatePayload {
                X: Default::default(),
                Y: Default::default(),
            }),
        );
        let externalize = Msg::new(
            node.ID.clone(),
            node.quorum_set(),
            slot_index - 1,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(4, &[]),
                HN: 3,
            }),
        );

        let mut slot = MockScpSlot::new();
        slot.expect_get_index().return_const(slot_index);
        slot.expect_get_last_message_sent()
            .return_const(Some(nominate.clone()));
        node.current_slot = Box::new(slot);
        assert_eq!(node.get_rebroadcast_messages(), vec![nominate.clone()]);

        let mut previous = MockScpSlot::new();
        previous.expect_get_index().return_const(slot_index - 1);
        previous
            .expect_get_last_message_sent()
            .return_const(Some(externalize.clone()));
        node.push_externalized_slot(Box::new(previous));
        assert_eq!(node.get_rebroadcast_messages(), vec![externalize, nominate]);
    }

    #[test_with_logger]
    // Should get externalized values from the correct externalized slot.
    fn test_get_externalized_values(logger: Logger) {
        let slot_index = 56;
        let mut node = get_node(slot_index, logger);
        node.set_max_externalized_slots(2);

        // push externalized slots for 51, 52, ..., 55
        for i in 51..slot_index {
            let mut externalized_slot = MockScpSlot::new();
            externalized_slot.expect_get_index().return_const(i);

            let msg = Msg::new(
                test_node_id(2),
                QuorumSet::new_with_node_ids(1, vec![test_node_id(3)]),
                i,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(4, &[]),
                    HN: 3,
                }),
            );

            externalized_slot
                .expect_get_last_message_sent()
                .return_const(Some(msg));

            node.push_externalized_slot(Box::new(externalized_slot));
        }

        // These slots are too old, and are no longer maintained.
        for i in 51..=53 {
            assert_eq!(node.get_externalized_values(i), None)
        }

        // Slots 54 and 55 should still be maintained.
        for i in 54..=55 {
            assert!(node.get_externalized_values(i).is_some());
        }
    }

    #[test_with_logger]
    fn test_process_timeouts(logger: Logger) {
        let mut node = get_node(0, logger);

        // Should call `propose_values` on the current slot.
        let mut slot = MockScpSlot::new();
        let messages: Vec<Msg<&'static str>> = vec![];
        slot.expect_process_timeouts()
            .times(1)
            .return_const(messages.clone());
        node.current_slot = Box::new(slot);

        // Should not call anything on an externalized slot, which no longer have
        // timeouts.
        let externalized_slot = MockScpSlot::new();
        node.push_externalized_slot(Box::new(externalized_slot));

        assert_eq!(node.process_timeouts(), messages);
    }

    #[test_with_logger]
    fn test_real_timeout_externalization_advances_and_retains_values(logger: Logger) {
        let mut node = get_node(7, logger.clone());
        let mut slot = Slot::new(
            node.ID.clone(),
            node.Q.clone(),
            7,
            node.slot_validity_fn(7),
            node.combine_fn.clone(),
            logger,
        );
        // A real Commit-phase slot with a quorum's matching commit evidence.
        // Its expired ballot timer drives the protocol to Externalize.
        let ballot = Ballot::new(1, &["transfer"]);
        slot.phase = crate::slot::Phase::Commit;
        slot.B = ballot.clone();
        slot.P = Some(ballot.clone());
        slot.C = Some(ballot.clone());
        slot.H = Some(ballot);
        slot.valid_values.insert("transfer");
        let peer = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![node.ID.clone()]),
            7,
            Topic::Commit(CommitPayload {
                B: Ballot::new(1, &["transfer"]),
                PN: 1,
                CN: 1,
                HN: 1,
            }),
        );
        slot.M.insert(peer.sender_id.clone(), peer);
        slot.next_ballot_at = Some(std::time::Instant::now() - Duration::from_secs(1));
        node.current_slot = Box::new(slot);

        let messages = node.process_timeouts();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0].topic, Topic::Externalize(_)));
        let checkpoint = node.checkpoint(7).unwrap();
        let message = &messages[0];
        let restored = |expected: &Msg<&'static str>, validity| {
            Node::from_checkpoint(
                expected,
                checkpoint.clone(),
                validity,
                node.combine_fn.clone(),
                node.logger.clone(),
            )
        };
        assert!(restored(message, Arc::new(|_, _| Err(TransactionValidationError))).is_err());
        let mut wrong = message.clone();
        wrong.slot_index += 1;
        assert!(restored(&wrong, node.validity_fn.clone()).is_err());
        let mut node = restored(message, node.validity_fn.clone()).unwrap();
        assert_eq!(
            node.current_slot_index(),
            8,
            "timeout must publish the new slot"
        );
        assert_eq!(node.get_externalized_values(7), Some(vec!["transfer"]));
        assert!(node.get_retained_values().contains("transfer"));
        assert!(node.process_timeouts().is_empty());
        assert_eq!(
            node.current_slot_index(),
            8,
            "decision surfaces exactly once"
        );
        node.propose_values(btreeset!["next"]).unwrap();
        let next_decision = Msg::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![node.ID.clone()]),
            8,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(1, &["next"]),
                HN: 1,
            }),
        );
        node.handle_message(&next_decision).unwrap();
        assert_eq!(node.current_slot_index(), 9);
        assert_eq!(node.get_externalized_values(8), Some(vec!["next"]));
        assert!(!node.get_retained_values().contains("transfer"));
    }

    #[test_with_logger]
    // Should reset `current_slot` to a new Slot for the given index.
    fn test_reset_slot_index(logger: Logger) {
        let slot_index = 14;
        let mut node = get_node(slot_index, logger);

        node.set_max_externalized_slots(2);
        for _i in 12..slot_index {
            let externalized_slot = MockScpSlot::new();
            node.push_externalized_slot(Box::new(externalized_slot));
        }

        assert_eq!(node.current_slot_index(), slot_index);
        assert_eq!(node.externalized_slots.len(), 2);

        let new_slot_index = 987;
        node.reset_slot_index(new_slot_index);
        assert_eq!(node.current_slot_index(), new_slot_index);
        assert_eq!(node.current_slot.get_index(), new_slot_index);

        // externalized_slots should be empty
        assert_eq!(node.externalized_slots.len(), 0);
    }

    #[test_with_logger]
    /// Steps through a sequence of messages that allow a two-node network to
    /// reach consensus.
    fn basic_two_node_consensus(logger: Logger) {
        let slot_index = 1;

        // A two-node network, where the only quorum is both nodes.
        let mut node1 = Node::<u32, TransactionValidationError>::new(
            test_node_id(1),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(2)]),
            Arc::new(trivial_validity_fn),
            Arc::new(trivial_combine_fn),
            slot_index,
            logger.clone(),
        );
        let mut node2 = Node::<u32, TransactionValidationError>::new(
            test_node_id(2),
            QuorumSet::new_with_node_ids(1, vec![test_node_id(1)]),
            Arc::new(trivial_validity_fn),
            Arc::new(trivial_combine_fn),
            slot_index,
            logger,
        );

        // Client(s) submits some values to node 2.
        let values = vec![1000, 2000];
        let msg = node2
            .propose_values(BTreeSet::from_iter(values.clone()))
            .expect("error handling msg")
            .expect("no msg?");

        // Node 2 should emit "vote nominate([1000, 2000])"
        assert_eq!(
            msg,
            Msg::new(
                node2.node_id(),
                node2.quorum_set(),
                slot_index,
                Topic::Nominate(NominatePayload {
                    X: BTreeSet::from_iter(values.clone()),
                    Y: Default::default(),
                }),
            )
        );

        // Node 1 handles Node 2's message. It may accept nominate [1000, 2000]
        let msg = node1
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node1.node_id(),
                node1.quorum_set(),
                slot_index,
                Topic::Nominate(NominatePayload {
                    X: Default::default(),
                    Y: BTreeSet::from_iter(values.clone()),
                }),
            )
        );

        // Node 2 may "confirm nominate", and issue "vote prepare(<1, [1000,2000]>)
        let msg = node2
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node2.node_id(),
                node2.quorum_set(),
                slot_index,
                Topic::NominatePrepare(
                    NominatePayload {
                        X: Default::default(),
                        Y: BTreeSet::from_iter(values.clone())
                    },
                    PreparePayload {
                        B: Ballot::new(1, &[1000, 2000]),
                        P: None,
                        PP: None,
                        CN: 0,
                        HN: 0
                    }
                ),
            )
        );

        // Node 1 issues "accept prepare(<1, [1000,2000])
        let msg = node1
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node1.node_id(),
                node1.quorum_set(),
                slot_index,
                Topic::NominatePrepare(
                    NominatePayload {
                        X: Default::default(),
                        Y: BTreeSet::from_iter(values.clone())
                    },
                    PreparePayload {
                        B: Ballot::new(1, &values),
                        P: Some(Ballot::new(1, &values)),
                        PP: None,
                        CN: 0,
                        HN: 0
                    }
                ),
            )
        );

        // Node 2 issues "vote commit"
        let msg = node2
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node2.node_id(),
                node2.quorum_set(),
                slot_index,
                Topic::Prepare(PreparePayload {
                    B: Ballot::new(1, &values),
                    P: Some(Ballot::new(1, &values)),
                    PP: None,
                    CN: 1,
                    HN: 1,
                },),
            )
        );

        // Node 1 issues "accept commit".
        let msg = node1
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node1.node_id(),
                node1.quorum_set(),
                slot_index,
                Topic::Commit(CommitPayload {
                    B: Ballot::new(1, &values),
                    PN: 1,
                    CN: 1,
                    HN: 1
                }),
            )
        );

        // Node 2 externalizes.
        let msg = node2
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        assert_eq!(
            msg,
            Msg::new(
                node2.node_id(),
                node2.quorum_set(),
                slot_index,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(1, &values),
                    HN: 1,
                }),
            )
        );

        // Node 1 externalizes.
        let msg = node1
            .handle_message(&msg)
            .expect("error handling msg")
            .expect("no msg?");

        // Both nodes have issued Externalize, which implies
        // "accept prepare(<infinity, commit.value>)".
        // That means node 1 can also state "confirm prepare(<infinity, commit.value>)",
        // so HN is now INFINITY.
        assert_eq!(
            msg,
            Msg::new(
                node1.node_id(),
                node1.quorum_set(),
                slot_index,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(1, &values),
                    HN: INFINITY,
                }),
            )
        );
    }
}
