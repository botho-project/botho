use super::*;
use crate::consensus::ConsensusValue;
use bth_consensus_scp::{
    slot::{CombineFn, SlotValidityFn},
    slot_state::SlotCheckpoint,
    Msg, Node, ScpNode,
};
use parking_lot::RwLock;
use std::sync::Arc;

pub(super) struct Round {
    pub height: u64,
    pub parent: Hash,
    node: Node<Hash, String>,
    resume: Option<(SlotCheckpoint<Hash>, Msg<Hash>)>,
    pub restored: bool,
    admitted: Arc<RwLock<BTreeMap<Hash, ConsensusValue>>>,
    pub latest: Option<Statement>,
    passive: bool,
    /// The most recent authenticated statement received directly from each
    /// member.
    pub statements: BTreeMap<Hash, Statement>,
    pub cert: Option<VerifiedCertificate>,
    pub own_file: Option<Hash>,
}
impl Round {
    pub fn new(
        c: &Committee,
        id: Hash,
        journal: &Journal,
        ledger: &ConfidentialLedger,
    ) -> Result<Self> {
        ledger.refresh_native()?;
        let state = ledger.state()?;
        let height = state.height.checked_add(1).context("slot overflow")?;
        let parent = state.tip_hash;
        let admitted = Arc::new(RwLock::new(BTreeMap::new()));
        for hash in ledger.pending_ids()? {
            let b = CandidateBlock::decode(&ledger.pending_body(hash)?)?;
            ensure!(
                b.native.hash() == hash
                    && b.native.height() == height
                    && b.native.header.prev_block_hash == parent,
                "stored proposal differs from its index or parent"
            );
            ledger
                .validate_candidate(&b)
                .context("revalidating stored proposal")?;
            let mint = &b.native.minting_tx;
            admitted.write().insert(
                hash,
                ConsensusValue::from_minting_tx(mint.hash(), mint.pow_priority()),
            );
        }
        let node = Self::make_node(c, id, height, &admitted, None)?;
        let latest = journal.recover(c, height, parent, id, ledger)?;
        let statements = latest.iter().map(|s| (id, s.clone())).collect();
        let resume = latest
            .as_ref()
            .and_then(|s| journal.slot().map(|slot| (s, slot)))
            .map(|(s, slot)| Ok::<_, anyhow::Error>((slot, s.verify(c, height, parent)?)))
            .transpose()?;
        let mut round = Self {
            height,
            parent,
            node,
            resume,
            restored: false,
            admitted,
            passive: latest.is_some(),
            latest,
            statements,
            cert: None,
            own_file: None,
        };
        round.try_resume(c, id)?;
        Ok(round)
    }
    fn make_node(
        c: &Committee,
        id: Hash,
        height: u64,
        admitted: &Arc<RwLock<BTreeMap<Hash, ConsensusValue>>>,
        recovered: Option<(SlotCheckpoint<Hash>, Msg<Hash>)>,
    ) -> Result<Node<Hash, String>> {
        let ranks = Arc::clone(admitted);
        let lookup = Arc::clone(admitted);
        let validity: SlotValidityFn<Hash, String> = Arc::new(move |h, value| {
            if h == height && lookup.read().contains_key(value) {
                Ok(())
            } else {
                Err("unverified candidate block".to_owned())
            }
        });
        let combine: CombineFn<Hash, String> = Arc::new(move |values| {
            let ranks = ranks.read();
            let mut best = None;
            for hash in values {
                let mint = ranks
                    .get(hash)
                    .ok_or_else(|| "unverified candidate block".to_owned())?;
                let candidate = (mint.mint_order(), *hash);
                if best.is_none_or(|current| candidate < current) {
                    best = Some(candidate);
                }
            }
            best.map(|(_, hash)| vec![hash])
                .ok_or_else(|| "empty block candidate set".into())
        });
        let logger = bth_consensus_scp::create_null_logger();
        match recovered {
            Some((state, statement)) => {
                Node::from_checkpoint(&statement, state, validity, combine, logger)
                    .map_err(|e| anyhow!(e))
            }
            None => Ok(Node::new_slot_aware(
                c.members[&id].id.clone(),
                c.quorum.clone(),
                validity,
                combine,
                height,
                logger,
            )),
        }
    }
    fn try_resume(&mut self, c: &Committee, id: Hash) -> Result<()> {
        let Some((state, _)) = &self.resume else {
            return Ok(());
        };
        if !state.validated_values().is_subset(&self.ids()) {
            return Ok(());
        }
        self.node = Self::make_node(c, id, self.height, &self.admitted, self.resume.take())?;
        self.passive = false;
        self.restored = true;
        Ok(())
    }
    pub fn ids(&self) -> BTreeSet<Hash> {
        self.admitted.read().keys().copied().collect()
    }
    /// Whether this slot has reached its candidate limit. Peers' proposals
    /// count towards it, and it resets only when the slot finalizes.
    pub fn is_full(&self) -> bool {
        self.admitted.read().len() >= MAX_MEMBERS
    }
    #[cfg(test)]
    pub fn fill_candidates(&mut self) {
        let mut admitted = self.admitted.write();
        for n in 0..MAX_MEMBERS {
            let hash = [n as u8 + 1; 32];
            admitted.insert(hash, ConsensusValue::from_minting_tx(hash, 0));
        }
    }
    pub fn admit(
        &mut self,
        l: &ConfidentialLedger,
        bytes: &[u8],
        pin: Option<Hash>,
    ) -> Result<Hash> {
        let b = CandidateBlock::decode(bytes)?;
        let h = b.native.hash();
        ensure!(
            b.native.height() == self.height
                && b.native.header.prev_block_hash == self.parent
                && pin.is_none_or(|v| v == h),
            "proposal differs from current slot or parent"
        );
        if self.ids().contains(&h) {
            return Ok(h);
        }
        ensure!(!self.is_full(), "candidate cache full");
        l.save_proposal(&b)?;
        println!(
            "{}",
            serde_json::json!({"admitted":self.height,"block":hex::encode(h)})
        );
        let mint = &b.native.minting_tx;
        self.admitted.write().insert(
            h,
            ConsensusValue::from_minting_tx(mint.hash(), mint.pow_priority()),
        );
        Ok(h)
    }
    pub fn local_proposal(&mut self, l: &ConfidentialLedger, dir: &Path) -> Result<()> {
        let path = dir.join(format!("{}.ctblock", self.height));
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        std::io::Read::take(file, CandidateBlock::MAX_WIRE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let digest: Hash = sha2::Sha256::digest(&bytes).into();
        if self.own_file == Some(digest) {
            return Ok(());
        }
        self.own_file = Some(digest);
        self.admit(l, &bytes, None)?;
        Ok(())
    }
    fn emit(
        &mut self,
        msg: bth_consensus_scp::Msg<Hash>,
        c: &Committee,
        k: &identity::Keypair,
        j: &mut Journal,
    ) -> Result<()> {
        if msg.slot_index != self.height || self.passive {
            return Ok(());
        }
        if let Some(hash) = externalized(&msg) {
            ensure!(
                self.node.get_externalized_values(self.height) == Some(vec![hash]),
                "SCP decision differs from outgoing externalization"
            );
        }
        let statement = Statement::sign(k, c, self.parent, &msg)?;
        statement
            .verify(c, self.height, self.parent)
            .with_context(|| {
                format!(
                    "verifying local SCP statement {msg} for parent {}",
                    hex::encode(self.parent)
                )
            })?;
        if self.latest.as_ref() == Some(&statement) {
            return Ok(());
        }
        let checkpoint = self
            .node
            .checkpoint(self.height)
            .context("missing SCP state for outgoing statement")?;
        j.record(
            c,
            self.height,
            self.parent,
            statement.clone(),
            checkpoint,
            k,
        )?;
        self.statements.insert(statement.key, statement.clone());
        self.latest = Some(statement);
        Ok(())
    }
    pub fn drive(&mut self, c: &Committee, k: &identity::Keypair, j: &mut Journal) -> Result<()> {
        if self.resume.is_some() {
            self.try_resume(c, k.public().try_into_ed25519()?.to_bytes())?;
        }
        if self.passive || self.node.current_slot_index() != self.height {
            return Ok(());
        }
        let ids = self.ids();
        if !ids.is_empty() {
            if let Some(msg) = self.node.propose_values(ids).map_err(|e| anyhow!(e))? {
                self.emit(msg, c, k, j)?;
            }
        }
        for msg in self.node.process_timeouts() {
            self.emit(msg, c, k, j)?;
        }
        Ok(())
    }
    pub fn learn(
        &mut self,
        s: Statement,
        c: &Committee,
        k: &identity::Keypair,
        j: &mut Journal,
    ) -> Result<()> {
        let msg = s.verify(c, self.height, self.parent)?;
        if !msg.values().is_subset(&self.ids()) {
            return Ok(());
        }
        if self.statements.get(&s.key) == Some(&s) {
            return Ok(());
        }
        // Never replace a verified externalization with an older nomination.
        if let Some(old) = self.statements.get(&s.key) {
            if externalized(&old.verify(c, self.height, self.parent)?).is_some() {
                return Ok(());
            }
        }
        self.statements.insert(s.key, s);
        if !self.passive && self.node.current_slot_index() == self.height {
            match self.node.handle_message(&msg) {
                Ok(Some(outgoing)) => self.emit(outgoing, c, k, j)?,
                Ok(None) => {}
                Err(error) => tracing::debug!(%error,"SCP discarded a peer statement"),
            }
        }
        Ok(())
    }
    pub fn accept_certificate(&mut self, cert: VerifiedCertificate) -> Result<()> {
        ensure!(
            self.cert
                .as_ref()
                .is_none_or(|prior| prior.block() == cert.block()),
            "conflicting valid quorum certificates"
        );
        if let Some(decision) = self.node.get_externalized_values(self.height) {
            ensure!(
                decision == vec![cert.block()],
                "certificate conflicts with local SCP decision"
            );
        }
        self.cert = Some(cert);
        Ok(())
    }
    pub fn commit(&mut self, c: &Committee, l: &ConfidentialLedger) -> Result<bool> {
        if self.cert.is_none() {
            let mut votes: BTreeMap<Hash, Vec<Statement>> = BTreeMap::new();
            for s in self.statements.values() {
                if let Some(hash) = externalized(&s.verify(c, self.height, self.parent)?) {
                    votes.entry(hash).or_default().push(s.clone());
                }
            }
            if let Some((block, statements)) =
                votes.into_iter().find(|(_, v)| v.len() >= c.threshold)
            {
                let bytes = bincode::serialize(&Certificate {
                    committee: c.digest,
                    height: self.height,
                    parent: self.parent,
                    block,
                    statements,
                })?;
                self.accept_certificate(c.verify_certificate(&bytes, self.height, self.parent)?)?;
            }
        }
        let Some(cert) = &self.cert else {
            return Ok(false);
        };
        if !self.ids().contains(&cert.block()) {
            return Ok(false);
        }
        let block = CandidateBlock::decode(&l.pending_body(cert.block())?)?;
        l.apply_certified(&block, cert)?;
        println!(
            "{}",
            serde_json::json!({"finalized":self.height,"block":hex::encode(cert.block()),"signers":cert.signers(),"resumed_as_observer":self.passive,"resumed_scp_state":self.restored})
        );
        Ok(true)
    }
}
