use super::*;
use crate::consensus::ConsensusValue;
use bth_consensus_scp::{
    slot::{CombineFn, SlotValidityFn},
    slot_state::SlotCheckpoint,
    Msg, Node, ScpNode,
};
use parking_lot::RwLock;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CandidateSource {
    Local,
    Stored,
    Peer(Hash),
}

pub(super) struct Round {
    pub height: u64,
    pub parent: Hash,
    node: Node<Hash, String>,
    resume: Option<(SlotCheckpoint<Hash>, Msg<Hash>)>,
    pub restored: bool,
    admitted: Arc<RwLock<BTreeMap<Hash, ConsensusValue>>>,
    sources: BTreeMap<Hash, CandidateSource>,
    local_proposals: BTreeSet<Hash>,
    proposed: BTreeSet<Hash>,
    latest_values: BTreeSet<Hash>,
    pub latest: Option<Statement>,
    passive: bool,
    /// The most recent authenticated statement received directly from each
    /// member.
    pub statements: BTreeMap<Hash, Statement>,
    statement_values: BTreeMap<Hash, BTreeSet<Hash>>,
    delivered: BTreeMap<Hash, Statement>,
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
        let mut sources = BTreeMap::new();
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
            sources.insert(hash, CandidateSource::Stored);
        }
        let node = Self::make_node(c, id, height, &admitted, None)?;
        let latest = journal.recover(c, height, parent, id, ledger)?;
        let latest_msg = latest
            .as_ref()
            .map(|s| s.verify(c, height, parent))
            .transpose()?;
        let latest_values = latest_msg.as_ref().map(Msg::values).unwrap_or_default();
        let statements = latest.iter().map(|s| (id, s.clone())).collect();
        let statement_values = latest
            .as_ref()
            .map(|_| BTreeMap::from([(id, latest_values.clone())]))
            .unwrap_or_default();
        let resume = journal.slot().zip(latest_msg);
        let mut round = Self {
            height,
            parent,
            node,
            resume,
            restored: false,
            admitted,
            sources,
            local_proposals: BTreeSet::new(),
            proposed: BTreeSet::new(),
            latest_values,
            passive: latest.is_some(),
            latest,
            statements,
            statement_values,
            delivered: BTreeMap::new(),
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
    /// Maximum uncertified candidates any single committee member may occupy at
    /// once. Even in a two-member committee one peer can use at most half the
    /// cache, and in a 32-member committee each member gets one slot.
    pub fn per_member_limit(c: &Committee) -> usize {
        (MAX_MEMBERS / c.members.len().max(2)).max(1)
    }
    pub fn is_certified(&self, hash: Hash) -> bool {
        self.cert.as_ref().is_some_and(|cert| cert.block() == hash)
    }
    pub fn statement_values_for(&self, member: &Hash) -> BTreeSet<Hash> {
        self.statement_values
            .get(member)
            .cloned()
            .unwrap_or_default()
    }
    pub fn all_statement_values(&self) -> BTreeSet<Hash> {
        let mut all = BTreeSet::new();
        for vals in self.statement_values.values() {
            all.extend(vals.iter().copied());
        }
        if let Some((cp, _)) = &self.resume {
            all.extend(cp.validated_values().iter().copied());
        }
        all
    }
    /// Values referenced by this validator's own SCP state, saved checkpoint,
    /// latest published statement, or local proposals. Eviction never removes
    /// any of these prior to slot settlement (`self.cert.is_some()`).
    pub fn protected_values(&self) -> BTreeSet<Hash> {
        let mut protected = self.node.get_retained_values();
        if let Some(cp) = self.node.checkpoint(self.height) {
            protected.extend(cp.validated_values().iter().copied());
        }
        if let Some(ext) = self.node.get_externalized_values(self.height) {
            protected.extend(ext);
        }
        if let Some((cp, msg)) = &self.resume {
            protected.extend(cp.validated_values().iter().copied());
            protected.extend(msg.values());
        }
        protected.extend(self.latest_values.iter().copied());
        protected.extend(self.local_proposals.iter().copied());
        protected.extend(self.proposed.iter().copied());
        protected
    }
    fn member_candidate_count(&self, member: Hash) -> usize {
        self.sources
            .values()
            .filter(|s| **s == CandidateSource::Peer(member))
            .count()
    }
    fn any_peer_votes_for(&self, hash: &Hash) -> bool {
        self.statement_values
            .values()
            .any(|vals| vals.contains(hash))
            || self
                .resume
                .as_ref()
                .is_some_and(|(cp, _)| cp.validated_values().contains(hash))
    }
    fn best_candidate(&self) -> Option<Hash> {
        let ranks = self.admitted.read();
        ranks
            .iter()
            .min_by_key(|(hash, mint)| (mint.mint_order(), **hash))
            .map(|(hash, _)| *hash)
    }
    fn choose_unprotected_victim(
        &self,
        protected: &BTreeSet<Hash>,
        incoming: Hash,
    ) -> Option<Hash> {
        let mut peer_counts: BTreeMap<Hash, usize> = BTreeMap::new();
        for src in self.sources.values() {
            if let CandidateSource::Peer(m) = src {
                *peer_counts.entry(*m).or_default() += 1;
            }
        }
        self.admitted
            .read()
            .keys()
            .copied()
            .filter(|cand| *cand != incoming && !protected.contains(cand))
            .min_by_key(|cand| {
                let is_voted = self.any_peer_votes_for(cand);
                let (src_rank, inv_count) = match self.sources.get(cand) {
                    Some(CandidateSource::Stored) | None => (0u8, 0usize),
                    Some(CandidateSource::Peer(m)) => {
                        (1u8, usize::MAX - peer_counts.get(m).copied().unwrap_or(0))
                    }
                    Some(CandidateSource::Local) => (2u8, usize::MAX),
                };
                (is_voted, src_rank, inv_count, *cand)
            })
    }
    fn plan_admission(&self, peer: Option<(&Committee, Hash)>, h: Hash) -> Result<Option<Hash>> {
        if let Some((c, member)) = peer {
            ensure!(c.members.contains_key(&member), "unknown committee member");
        }
        if self.is_certified(h) {
            if !self.is_full() {
                return Ok(None);
            }
            let protected = self.protected_values();
            let victim = self
                .choose_unprotected_victim(&protected, h)
                .or_else(|| {
                    // A verified certificate has settled the slot, so evicting
                    // a previously referenced candidate is safe and necessary.
                    self.admitted
                        .read()
                        .keys()
                        .copied()
                        .filter(|cand| *cand != h)
                        .min_by_key(|cand| (self.local_proposals.contains(cand), *cand))
                })
                .context("candidate cache full")?;
            return Ok(Some(victim));
        }
        ensure!(self.cert.is_none(), "slot already settled by certificate");
        let protected = self.protected_values();
        if let Some((c, member)) = peer {
            let limit = Self::per_member_limit(c);
            let count = self.member_candidate_count(member);
            let sender_votes = self.statement_values.get(&member);
            let voted_by_sender = sender_votes.is_some_and(|v| v.contains(&h));
            if count >= limit {
                ensure!(voted_by_sender, "member candidate limit reached");
                let victim = self
                    .admitted
                    .read()
                    .keys()
                    .copied()
                    .find(|cand| {
                        *cand != h
                            && self.sources.get(cand) == Some(&CandidateSource::Peer(member))
                            && !protected.contains(cand)
                            && !sender_votes.is_some_and(|v| v.contains(cand))
                    })
                    .context("member candidate limit reached")?;
                return Ok(Some(victim));
            }
            if !self.is_full() {
                return Ok(None);
            }
            ensure!(
                voted_by_sender || self.any_peer_votes_for(&h),
                "candidate cache full"
            );
            let victim = self
                .choose_unprotected_victim(&protected, h)
                .context("candidate cache full")?;
            return Ok(Some(victim));
        }
        ensure!(!self.is_full(), "candidate cache full");
        Ok(None)
    }
    pub fn can_admit_peer(&self, c: &Committee, member: Hash, h: Hash) -> bool {
        !self.ids().contains(&h) && self.plan_admission(Some((c, member)), h).is_ok()
    }
    #[cfg(test)]
    pub fn fill_candidates(&mut self) {
        let mut admitted = self.admitted.write();
        for n in 0..MAX_MEMBERS {
            let hash = [n as u8 + 1; 32];
            admitted.insert(hash, ConsensusValue::from_minting_tx(hash, 0));
            self.sources.insert(hash, CandidateSource::Stored);
        }
    }
    #[cfg(test)]
    pub fn admit(
        &mut self,
        l: &ConfidentialLedger,
        bytes: &[u8],
        pin: Option<Hash>,
    ) -> Result<Hash> {
        self.admit_inner(l, bytes, pin, None, CandidateSource::Stored)
    }
    pub fn admit_local(&mut self, l: &ConfidentialLedger, bytes: &[u8]) -> Result<Hash> {
        self.admit_inner(l, bytes, None, None, CandidateSource::Local)
    }
    pub fn admit_peer(
        &mut self,
        l: &ConfidentialLedger,
        c: &Committee,
        member: Hash,
        bytes: &[u8],
        pin: Option<Hash>,
    ) -> Result<Hash> {
        self.admit_inner(
            l,
            bytes,
            pin,
            Some((c, member)),
            CandidateSource::Peer(member),
        )
    }
    fn admit_inner(
        &mut self,
        l: &ConfidentialLedger,
        bytes: &[u8],
        pin: Option<Hash>,
        peer: Option<(&Committee, Hash)>,
        source: CandidateSource,
    ) -> Result<Hash> {
        if let Some((c, member)) = peer {
            ensure!(c.members.contains_key(&member), "unknown committee member");
        }
        let b = CandidateBlock::decode(bytes)?;
        let h = b.native.hash();
        ensure!(
            b.native.height() == self.height
                && b.native.header.prev_block_hash == self.parent
                && pin.is_none_or(|v| v == h),
            "proposal differs from current slot or parent"
        );
        if self.ids().contains(&h) {
            if source == CandidateSource::Local {
                self.local_proposals.insert(h);
                self.sources.insert(h, CandidateSource::Local);
            }
            return Ok(h);
        }
        let planned_victim = self.plan_admission(peer, h)?;
        let cert = self.is_certified(h).then_some(self.cert.as_ref()).flatten();
        let (_, db_evicted) = l.save_proposal(&b, planned_victim, cert)?;
        {
            let mut admitted = self.admitted.write();
            for victim in [planned_victim, db_evicted].into_iter().flatten() {
                admitted.remove(&victim);
                self.sources.remove(&victim);
                self.local_proposals.remove(&victim);
            }
            let mint = &b.native.minting_tx;
            admitted.insert(
                h,
                ConsensusValue::from_minting_tx(mint.hash(), mint.pow_priority()),
            );
        }
        self.sources.insert(h, source);
        if source == CandidateSource::Local {
            self.local_proposals.insert(h);
        }
        println!(
            "{}",
            serde_json::json!({"admitted":self.height,"block":hex::encode(h)})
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
        self.admit_local(l, &bytes)?;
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
        let is_ext = externalized(&msg).is_some();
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
        let values = msg.values();
        self.statement_values.insert(statement.key, values.clone());
        self.latest_values = values;
        self.statements.insert(statement.key, statement.clone());
        self.latest = Some(statement);
        if is_ext {
            self.try_assemble_certificate(c)?;
        }
        Ok(())
    }
    pub fn drive(&mut self, c: &Committee, k: &identity::Keypair, j: &mut Journal) -> Result<()> {
        let id = k.public().try_into_ed25519()?.to_bytes();
        if self.resume.is_some() {
            self.try_resume(c, id)?;
        }
        if self.cert.is_some() || self.passive || self.node.current_slot_index() != self.height {
            return Ok(());
        }
        let ready = self.ids();
        let pending: Vec<Statement> = self
            .statements
            .iter()
            .filter(|(member, s)| **member != id && self.delivered.get(*member) != Some(*s))
            .map(|(_, s)| s.clone())
            .collect();
        for s in pending {
            if self.cert.is_some() || self.node.current_slot_index() != self.height {
                break;
            }
            let msg = s.verify(c, self.height, self.parent)?;
            if msg.values().is_subset(&ready) {
                self.delivered.insert(s.key, s);
                match self.node.handle_message(&msg) {
                    Ok(Some(outgoing)) => self.emit(outgoing, c, k, j)?,
                    Ok(None) => {}
                    Err(error) => tracing::debug!(%error, "SCP discarded a peer statement"),
                }
            }
        }
        if self.cert.is_some() || self.node.current_slot_index() != self.height {
            return Ok(());
        }
        let mut to_propose: BTreeSet<Hash> = self
            .local_proposals
            .iter()
            .copied()
            .filter(|h| ready.contains(h) && !self.proposed.contains(h))
            .collect();
        if self.proposed.is_empty() && to_propose.is_empty() && self.latest.is_none() {
            if let Some(best) = self.best_candidate() {
                to_propose.insert(best);
            }
        }
        if !to_propose.is_empty() {
            let msg = self
                .node
                .propose_values(to_propose.clone())
                .map_err(|e| anyhow!(e))?;
            self.proposed.extend(to_propose);
            if let Some(msg) = msg {
                self.emit(msg, c, k, j)?;
            }
        }
        if self.cert.is_none() && self.node.current_slot_index() == self.height {
            for msg in self.node.process_timeouts() {
                self.emit(msg, c, k, j)?;
            }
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
        if let Some(old) = self.statements.get(&s.key) {
            if old != &s {
                let old_msg = old.verify(c, self.height, self.parent)?;
                // Never replace a verified externalization or regress to an older statement.
                if externalized(&old_msg).is_some() || msg.topic <= old_msg.topic {
                    return Ok(());
                }
            }
        }
        self.statement_values.insert(s.key, msg.values());
        self.statements.insert(s.key, s.clone());
        if externalized(&msg).is_some() {
            self.try_assemble_certificate(c)?;
        }
        if self.cert.is_none()
            && !self.passive
            && self.node.current_slot_index() == self.height
            && msg.values().is_subset(&self.ids())
            && self.delivered.get(&s.key) != Some(&s)
        {
            self.delivered.insert(s.key, s);
            match self.node.handle_message(&msg) {
                Ok(Some(outgoing)) => self.emit(outgoing, c, k, j)?,
                Ok(None) => {}
                Err(error) => tracing::debug!(%error, "SCP discarded a peer statement"),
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
    fn try_assemble_certificate(&mut self, c: &Committee) -> Result<()> {
        if self.cert.is_some() {
            return Ok(());
        }
        let mut votes: BTreeMap<Hash, Vec<Statement>> = BTreeMap::new();
        for s in self.statements.values() {
            if let Some(hash) = externalized(&s.verify(c, self.height, self.parent)?) {
                votes.entry(hash).or_default().push(s.clone());
            }
        }
        if let Some((block, statements)) = votes.into_iter().find(|(_, v)| v.len() >= c.threshold) {
            let bytes = bincode::serialize(&Certificate {
                committee: c.digest,
                height: self.height,
                parent: self.parent,
                block,
                statements,
            })?;
            self.accept_certificate(c.verify_certificate(&bytes, self.height, self.parent)?)?;
        }
        Ok(())
    }
    pub fn commit(&mut self, c: &Committee, l: &ConfidentialLedger) -> Result<bool> {
        self.try_assemble_certificate(c)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        block::{calculate_block_reward, MintingTx},
        ledger::mempool_tag_gate_tests as native,
        wallet::Wallet,
    };
    use bth_consensus_scp::{
        ballot::Ballot,
        msg::{ExternalizePayload, NominatePayload},
        Topic,
    };

    fn key_id(key: &identity::Keypair) -> Hash {
        key.public().try_into_ed25519().unwrap().to_bytes()
    }

    struct ValidatorHarness {
        key: identity::Keypair,
        id: Hash,
        key_path: PathBuf,
        ledger: ConfidentialLedger,
    }

    struct TestCommittee {
        _dir: tempfile::TempDir,
        committee: Committee,
        wallet: Wallet,
        validators: Vec<ValidatorHarness>,
    }

    impl TestCommittee {
        fn new(count: usize, threshold: u32) -> Self {
            let network = Network::Testnet;
            let (dir, original, wallet, _) = native::chain(0);
            let tip = original.get_chain_state().unwrap().tip_hash;
            drop(original);

            let keys: Vec<identity::Keypair> = (0..count)
                .map(|_| identity::Keypair::generate_ed25519())
                .collect();
            let members: Vec<String> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    format!(
                        "/ip4/127.0.0.1/tcp/{}/p2p/{}",
                        9100 + i,
                        k.public().to_peer_id()
                    )
                })
                .collect();
            let cfg_path = dir.path().join("committee.json");
            fs::write(
                &cfg_path,
                serde_json::json!({
                    "anchor_height": 0,
                    "anchor_hash": hex::encode(tip),
                    "threshold": threshold,
                    "members": members,
                })
                .to_string(),
            )
            .unwrap();
            let committee = Committee::load(&cfg_path, network).unwrap();

            let mut validators = Vec::with_capacity(count);
            for (i, key) in keys.into_iter().enumerate() {
                let ledger = ConfidentialLedger::fork(
                    dir.path(),
                    &dir.path().join(format!("ct-{i}")),
                    network,
                    tip,
                )
                .unwrap();
                let key_path = dir.path().join(format!("key-{i}"));
                let mut journal = Journal::open(&key_path, &key, &ledger).unwrap();
                journal.finish_recovery(&committee).unwrap();
                let id = key_id(&key);
                validators.push(ValidatorHarness {
                    key,
                    id,
                    key_path,
                    ledger,
                });
            }

            Self {
                _dir: dir,
                committee,
                wallet,
                validators,
            }
        }

        fn open_round(&self, idx: usize) -> (Journal<'_>, Round) {
            let v = &self.validators[idx];
            let journal = Journal::open(&v.key_path, &v.key, &v.ledger).unwrap();
            let round = Round::new(&self.committee, v.id, &journal, &v.ledger).unwrap();
            (journal, round)
        }

        fn mint(&self, idx: usize, salt: u64) -> CandidateBlock {
            let ledger = &self.validators[idx].ledger;
            let state = ledger.state().unwrap();
            let height = state.height + 1;
            let mut minting_tx = MintingTx::new(
                height,
                calculate_block_reward(height, state.total_mined),
                &self.wallet.default_address(),
                state.tip_hash,
                state.difficulty,
                state.next_min_timestamp() + salt,
            );
            while !minting_tx.verify_pow() {
                minting_tx.nonce += 1;
            }
            ledger.mined_candidate(minting_tx).unwrap()
        }

        fn sign_nominate(
            &self,
            signer_idx: usize,
            height: u64,
            parent: Hash,
            hashes: &[Hash],
        ) -> Statement {
            let v = &self.validators[signer_idx];
            let msg = Msg::new(
                self.committee.members[&v.id].id.clone(),
                self.committee.quorum.clone(),
                height,
                Topic::Nominate(NominatePayload {
                    X: hashes.iter().copied().collect(),
                    Y: BTreeSet::new(),
                }),
            );
            Statement::sign(&v.key, &self.committee, parent, &msg).unwrap()
        }

        fn sign_externalize(
            &self,
            signer_idx: usize,
            height: u64,
            parent: Hash,
            block: Hash,
        ) -> Statement {
            let v = &self.validators[signer_idx];
            let msg = Msg::new(
                self.committee.members[&v.id].id.clone(),
                self.committee.quorum.clone(),
                height,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(1, &[block]),
                    HN: 1,
                }),
            );
            Statement::sign(&v.key, &self.committee, parent, &msg).unwrap()
        }

        fn make_certificate(
            &self,
            signers: &[usize],
            height: u64,
            parent: Hash,
            block: Hash,
        ) -> VerifiedCertificate {
            let statements = signers
                .iter()
                .map(|&idx| self.sign_externalize(idx, height, parent, block))
                .collect();
            let raw = bincode::serialize(&Certificate {
                committee: self.committee.digest,
                height,
                parent,
                block,
                statements,
            })
            .unwrap();
            self.committee
                .verify_certificate(&raw, height, parent)
                .unwrap()
        }
    }

    #[test]
    fn certified_block_finalizes_full_cache_live_and_after_restart() {
        let tc = TestCommittee::new(4, 3);

        // --- Part 1: Live validator with a full 32-candidate cache learns
        // threshold Externalize votes for an unseen block and finalizes it. ---
        let (mut j0, mut r0) = tc.open_round(0);
        let limit = Round::per_member_limit(&tc.committee);
        assert_eq!(limit, 8);
        let mut salt = 0u64;
        for member_idx in 0..4 {
            let member = tc.validators[member_idx].id;
            for _ in 0..limit {
                let b = tc.mint(0, salt);
                salt += 1;
                r0.admit_peer(
                    &tc.validators[0].ledger,
                    &tc.committee,
                    member,
                    &b.encode().unwrap(),
                    Some(b.native.hash()),
                )
                .unwrap();
            }
        }
        assert!(r0.is_full());
        assert_eq!(r0.ids().len(), MAX_MEMBERS);
        assert_eq!(
            tc.validators[0].ledger.pending_ids().unwrap().len(),
            MAX_MEMBERS
        );
        r0.drive(&tc.committee, &tc.validators[0].key, &mut j0)
            .unwrap();

        let certified_live = tc.mint(0, 500);
        let cert_live_hash = certified_live.native.hash();
        assert!(!r0.ids().contains(&cert_live_hash));

        // Three peers emit Externalize(cert_live_hash) while validator 0 still
        // does not hold `cert_live_hash`. `Round::learn` must retain those votes
        // and assemble `r0.cert` immediately.
        for peer_idx in 1..4 {
            let ext = tc.sign_externalize(peer_idx, r0.height, r0.parent, cert_live_hash);
            r0.learn(ext, &tc.committee, &tc.validators[0].key, &mut j0)
                .unwrap();
        }
        assert_eq!(
            r0.cert.as_ref().map(VerifiedCertificate::block),
            Some(cert_live_hash)
        );
        assert!(!r0.commit(&tc.committee, &tc.validators[0].ledger).unwrap());

        // Even though Peer 1 is already at its per-member limit and the cache
        // is at 32, admitting the certified block succeeds and evicts 1 entry.
        let peer1 = tc.validators[1].id;
        assert!(r0.can_admit_peer(&tc.committee, peer1, cert_live_hash));
        r0.admit_peer(
            &tc.validators[0].ledger,
            &tc.committee,
            peer1,
            &certified_live.encode().unwrap(),
            Some(cert_live_hash),
        )
        .unwrap();
        assert_eq!(r0.ids().len(), MAX_MEMBERS);
        assert_eq!(
            tc.validators[0].ledger.pending_ids().unwrap().len(),
            MAX_MEMBERS
        );
        assert_eq!(
            r0.ids(),
            tc.validators[0]
                .ledger
                .pending_ids()
                .unwrap()
                .into_iter()
                .collect()
        );
        assert!(r0.commit(&tc.committee, &tc.validators[0].ledger).unwrap());
        assert_eq!(
            tc.validators[0].ledger.state().unwrap().tip_hash,
            cert_live_hash
        );
        assert!(tc.validators[0].ledger.pending_ids().unwrap().is_empty());

        // --- Part 2: Validator restarts with 32 stored pending proposals in
        // LMDB (`Round::new`), then receives a certified block outside the 32. ---
        {
            let (mut j1, mut r1) = tc.open_round(1);
            for i in 0..MAX_MEMBERS as u64 {
                let b = tc.mint(1, 1000 + i);
                r1.admit(&tc.validators[1].ledger, &b.encode().unwrap(), None)
                    .unwrap();
            }
            assert!(r1.is_full());
            r1.drive(&tc.committee, &tc.validators[1].key, &mut j1)
                .unwrap();
        }

        // Restart validator 1 from durable LMDB + journal state.
        let (_, mut r1_restarted) = tc.open_round(1);
        assert!(r1_restarted.is_full());
        assert_eq!(
            tc.validators[1].ledger.pending_ids().unwrap().len(),
            MAX_MEMBERS
        );

        let certified_restart = tc.mint(1, 2000);
        let cert_restart_hash = certified_restart.native.hash();
        assert!(!r1_restarted.ids().contains(&cert_restart_hash));
        let cert = tc.make_certificate(
            &[0, 2, 3],
            r1_restarted.height,
            r1_restarted.parent,
            cert_restart_hash,
        );
        let cert_raw = cert.bytes().to_vec();

        // Before the certificate is known, `Round::admit` still rejects at 32.
        assert!(r1_restarted
            .admit(
                &tc.validators[1].ledger,
                &certified_restart.encode().unwrap(),
                Some(cert_restart_hash),
            )
            .is_err());

        r1_restarted.accept_certificate(cert).unwrap();
        r1_restarted
            .admit(
                &tc.validators[1].ledger,
                &certified_restart.encode().unwrap(),
                Some(cert_restart_hash),
            )
            .unwrap();
        assert_eq!(
            tc.validators[1].ledger.pending_ids().unwrap().len(),
            MAX_MEMBERS
        );
        drop(r1_restarted);

        // Restart once more after eviction and before commit to verify
        // `Round::new` cleanly reloads the updated 32 pending proposals.
        let (_, mut r1_after_evict) = tc.open_round(1);
        assert!(r1_after_evict.ids().contains(&cert_restart_hash));
        let cert_reloaded = tc
            .committee
            .verify_certificate(&cert_raw, r1_after_evict.height, r1_after_evict.parent)
            .unwrap();
        r1_after_evict.accept_certificate(cert_reloaded).unwrap();
        assert!(r1_after_evict
            .commit(&tc.committee, &tc.validators[1].ledger)
            .unwrap());
        assert_eq!(
            tc.validators[1].ledger.state().unwrap().tip_hash,
            cert_restart_hash
        );
    }

    #[test]
    fn eviction_protects_own_scp_state_and_saved_checkpoint_until_settled() {
        let tc = TestCommittee::new(4, 3);

        // --- Part 1: Active SCP state + local proposal are never evicted
        // prior to slot settlement. ---
        let (mut j0, mut r0) = tc.open_round(0);
        let local = tc.mint(0, 1);
        let local_hash = r0
            .admit_local(&tc.validators[0].ledger, &local.encode().unwrap())
            .unwrap();
        for i in 1..MAX_MEMBERS as u64 {
            let b = tc.mint(0, 10 + i);
            r0.admit(&tc.validators[0].ledger, &b.encode().unwrap(), None)
                .unwrap();
        }
        assert!(r0.is_full());
        r0.drive(&tc.committee, &tc.validators[0].key, &mut j0)
            .unwrap();
        let protected = r0.protected_values();
        assert!(protected.contains(&local_hash));

        // Peers vote for 24 new blocks outside the cache (8 each from peers 1..4).
        let mut salt = 200u64;
        for peer_idx in 1..4 {
            let peer_id = tc.validators[peer_idx].id;
            let mut voted_blocks = Vec::new();
            let mut hashes = Vec::new();
            for _ in 0..8 {
                let b = tc.mint(0, salt);
                salt += 1;
                hashes.push(b.native.hash());
                voted_blocks.push(b);
            }
            let stmt = tc.sign_nominate(peer_idx, r0.height, r0.parent, &hashes);
            r0.learn(stmt, &tc.committee, &tc.validators[0].key, &mut j0)
                .unwrap();
            for b in voted_blocks {
                r0.admit_peer(
                    &tc.validators[0].ledger,
                    &tc.committee,
                    peer_id,
                    &b.encode().unwrap(),
                    Some(b.native.hash()),
                )
                .unwrap();
                for p in &protected {
                    assert!(r0.ids().contains(p));
                }
            }
        }
        for p in &protected {
            assert!(tc.validators[0].ledger.pending_ids().unwrap().contains(p));
        }

        // --- Part 2: Saved checkpoint across restart (including pending
        // `self.resume`) protects referenced values from eviction. ---
        // Force validator 1 to record a durable checkpoint by feeding it all
        // leaders' nominations or emitting its own nomination.
        {
            let (mut j1, mut r1) = tc.open_round(1);
            let b_ckpt = tc.mint(1, 900);
            let h_ckpt = r1
                .admit_local(&tc.validators[1].ledger, &b_ckpt.encode().unwrap())
                .unwrap();
            // Have all other peers nominate `h_ckpt` so validator 1 accepts it
            // and writes a durable signed checkpoint to its journal + ledger.
            for peer_idx in [0, 2, 3] {
                let stmt = tc.sign_nominate(peer_idx, r1.height, r1.parent, &[h_ckpt]);
                r1.learn(stmt, &tc.committee, &tc.validators[1].key, &mut j1)
                    .unwrap();
            }
            r1.drive(&tc.committee, &tc.validators[1].key, &mut j1)
                .unwrap();
            assert!(r1.latest.is_some(), "expected durable local checkpoint");

            // Fill remaining 31 slots in LMDB.
            for i in 0..31u64 {
                let filler = tc.mint(1, 1000 + i);
                r1.admit(&tc.validators[1].ledger, &filler.encode().unwrap(), None)
                    .unwrap();
            }
            assert!(r1.is_full());
        }

        let (mut j1, mut r1) = tc.open_round(1);
        assert!(r1.restored);
        assert!(r1.is_full());
        let saved_protected = r1.protected_values();
        assert!(!saved_protected.is_empty());

        // Evict 24 times via peer votes after restart; checkpointed values stay.
        let mut salt = 2000u64;
        for peer_idx in [0, 2, 3] {
            let peer_id = tc.validators[peer_idx].id;
            let mut voted = Vec::new();
            for _ in 0..8 {
                let b = tc.mint(1, salt);
                salt += 1;
                let h = b.native.hash();
                voted.push(h);
                let stmt = tc.sign_nominate(peer_idx, r1.height, r1.parent, &voted);
                r1.learn(stmt, &tc.committee, &tc.validators[1].key, &mut j1)
                    .unwrap();
                r1.admit_peer(
                    &tc.validators[1].ledger,
                    &tc.committee,
                    peer_id,
                    &b.encode().unwrap(),
                    Some(h),
                )
                .unwrap();
            }
        }
        for p in &saved_protected {
            assert!(r1.ids().contains(p));
            assert!(tc.validators[1].ledger.pending_ids().unwrap().contains(p));
        }

        // --- Part 2b: Pending `self.resume` (when one checkpointed value is
        // initially missing from the 32 stored proposals) still protects the
        // present checkpointed value and evicts an unprotected filler to admit
        // the missing checkpointed value and complete resumption. ---
        let (b_present, b_missing) = (tc.mint(3, 2500), tc.mint(3, 2501));
        let (h_present, h_missing) = (b_present.native.hash(), b_missing.native.hash());
        {
            let (mut j3, mut r3) = tc.open_round(3);
            r3.admit_local(&tc.validators[3].ledger, &b_present.encode().unwrap())
                .unwrap();
            r3.admit_local(&tc.validators[3].ledger, &b_missing.encode().unwrap())
                .unwrap();
            for peer_idx in 0..3 {
                let stmt =
                    tc.sign_nominate(peer_idx, r3.height, r3.parent, &[h_present, h_missing]);
                r3.learn(stmt, &tc.committee, &tc.validators[3].key, &mut j3)
                    .unwrap();
            }
            r3.drive(&tc.committee, &tc.validators[3].key, &mut j3)
                .unwrap();
            assert!(r3.latest.is_some());
        }
        // Recover validator 3's durable checkpoint against a fresh fork of the
        // anchor ledger whose 32 stored proposals include `h_present` + 31
        // fillers, but omit `h_missing`.
        let raw_ckpt = tc.validators[3]
            .ledger
            .signer_checkpoint(&tc.validators[3].id)
            .unwrap()
            .unwrap();
        let partial_ledger = ConfidentialLedger::fork(
            tc._dir.path(),
            &tc._dir.path().join("ct-3-partial"),
            Network::Testnet,
            tc.committee.anchor,
        )
        .unwrap();
        partial_ledger
            .enroll(
                tc.committee.digest,
                0,
                tc.committee.anchor,
                Some((&tc.validators[3].id, None, &raw_ckpt)),
            )
            .unwrap();
        let mut j3_partial = Journal::open(
            &tc.validators[3].key_path,
            &tc.validators[3].key,
            &partial_ledger,
        )
        .unwrap();
        j3_partial.finish_recovery(&tc.committee).unwrap();
        partial_ledger
            .save_proposal(&b_present, None, None)
            .unwrap();
        for i in 0..31u64 {
            let filler = tc.mint(3, 2600 + i);
            partial_ledger.save_proposal(&filler, None, None).unwrap();
        }
        assert_eq!(partial_ledger.pending_ids().unwrap().len(), MAX_MEMBERS);
        let mut r3_partial = Round::new(
            &tc.committee,
            tc.validators[3].id,
            &j3_partial,
            &partial_ledger,
        )
        .unwrap();
        assert!(!r3_partial.restored);
        assert!(r3_partial.is_full());
        assert!(r3_partial.protected_values().contains(&h_present));
        assert!(r3_partial.protected_values().contains(&h_missing));

        // Peer votes cannot evict `h_present` while `self.resume` is waiting.
        let mut peer0_voted = Vec::new();
        for i in 0..8u64 {
            let b = tc.mint(3, 2700 + i);
            let h = b.native.hash();
            peer0_voted.push(h);
            let stmt = tc.sign_nominate(0, r3_partial.height, r3_partial.parent, &peer0_voted);
            r3_partial
                .learn(stmt, &tc.committee, &tc.validators[3].key, &mut j3_partial)
                .unwrap();
            r3_partial
                .admit_peer(
                    &partial_ledger,
                    &tc.committee,
                    tc.validators[0].id,
                    &b.encode().unwrap(),
                    Some(h),
                )
                .unwrap();
            assert!(r3_partial.ids().contains(&h_present));
        }
        // Supplying `b_missing` evicts an unprotected filler and resumes SCP.
        assert!(r3_partial.can_admit_peer(&tc.committee, tc.validators[2].id, h_missing));
        r3_partial
            .admit_peer(
                &partial_ledger,
                &tc.committee,
                tc.validators[2].id,
                &b_missing.encode().unwrap(),
                Some(h_missing),
            )
            .unwrap();
        assert!(r3_partial.ids().contains(&h_present));
        assert!(r3_partial.ids().contains(&h_missing));
        r3_partial
            .drive(&tc.committee, &tc.validators[3].key, &mut j3_partial)
            .unwrap();
        assert!(r3_partial.restored);

        // --- Part 3: When all 32 slots are protected and the slot is NOT
        // settled, eviction is refused; once certified, eviction is allowed. ---
        let (mut j2, mut r2) = tc.open_round(2);
        let mut all_protected = BTreeSet::new();
        for i in 0..MAX_MEMBERS as u64 {
            let b = tc.mint(2, 3000 + i);
            let h = r2
                .admit_local(&tc.validators[2].ledger, &b.encode().unwrap())
                .unwrap();
            all_protected.insert(h);
        }
        assert_eq!(r2.protected_values().len(), MAX_MEMBERS);

        let outsider = tc.mint(2, 4000);
        let outsider_hash = outsider.native.hash();
        let vote = tc.sign_nominate(0, r2.height, r2.parent, &[outsider_hash]);
        r2.learn(vote, &tc.committee, &tc.validators[2].key, &mut j2)
            .unwrap();
        assert!(!r2.can_admit_peer(&tc.committee, tc.validators[0].id, outsider_hash));
        assert!(r2
            .admit_peer(
                &tc.validators[2].ledger,
                &tc.committee,
                tc.validators[0].id,
                &outsider.encode().unwrap(),
                Some(outsider_hash),
            )
            .is_err());
        assert_eq!(r2.ids(), all_protected);

        // Certify `outsider`: now admission overrides protection and finalizes.
        let cert = tc.make_certificate(&[0, 1, 3], r2.height, r2.parent, outsider_hash);
        r2.accept_certificate(cert).unwrap();
        assert!(r2.can_admit_peer(&tc.committee, tc.validators[0].id, outsider_hash));
        r2.admit_peer(
            &tc.validators[2].ledger,
            &tc.committee,
            tc.validators[0].id,
            &outsider.encode().unwrap(),
            Some(outsider_hash),
        )
        .unwrap();
        assert!(r2.commit(&tc.committee, &tc.validators[2].ledger).unwrap());
        assert_eq!(
            tc.validators[2].ledger.state().unwrap().tip_hash,
            outsider_hash
        );
    }

    #[test]
    fn per_member_limit_prevents_one_member_from_filling_cache() {
        let tc = TestCommittee::new(4, 3);
        let (mut j0, mut r0) = tc.open_round(0);
        let limit = Round::per_member_limit(&tc.committee);
        assert_eq!(limit, 8);
        assert!(limit < MAX_MEMBERS);

        let spammer = tc.validators[1].id;
        let mut spammer_admitted = BTreeSet::new();
        for i in 0..MAX_MEMBERS as u64 {
            let b = tc.mint(0, i);
            let h = b.native.hash();
            let res = r0.admit_peer(
                &tc.validators[0].ledger,
                &tc.committee,
                spammer,
                &b.encode().unwrap(),
                Some(h),
            );
            if (i as usize) < limit {
                assert_eq!(res.unwrap(), h);
                spammer_admitted.insert(h);
            } else {
                assert!(res.is_err());
                assert!(!r0.can_admit_peer(&tc.committee, spammer, h));
            }
        }
        assert!(!r0.is_full());
        assert_eq!(r0.ids().len(), limit);

        // Other honest peers and local validator 0 still have plenty of space.
        let honest_peer = tc.validators[2].id;
        let honest_block = tc.mint(0, 500);
        let honest_hash = r0
            .admit_peer(
                &tc.validators[0].ledger,
                &tc.committee,
                honest_peer,
                &honest_block.encode().unwrap(),
                Some(honest_block.native.hash()),
            )
            .unwrap();
        let own_block = tc.mint(0, 501);
        let own_hash = r0
            .admit_local(&tc.validators[0].ledger, &own_block.encode().unwrap())
            .unwrap();
        assert_eq!(r0.ids().len(), limit + 2);

        // If the spammer then signs a verified SCP vote for a new block, it can
        // only replace one of its OWN unprotected blocks and still cannot exceed
        // `limit` or evict honest peers' blocks.
        let voted_block = tc.mint(0, 600);
        let voted_hash = voted_block.native.hash();
        let stmt = tc.sign_nominate(1, r0.height, r0.parent, &[voted_hash]);
        r0.learn(stmt, &tc.committee, &tc.validators[0].key, &mut j0)
            .unwrap();
        assert!(r0.can_admit_peer(&tc.committee, spammer, voted_hash));
        r0.admit_peer(
            &tc.validators[0].ledger,
            &tc.committee,
            spammer,
            &voted_block.encode().unwrap(),
            Some(voted_hash),
        )
        .unwrap();
        assert_eq!(r0.ids().len(), limit + 2);
        assert!(r0.ids().contains(&voted_hash));
        assert!(r0.ids().contains(&honest_hash));
        assert!(r0.ids().contains(&own_hash));
        assert_eq!(r0.member_candidate_count(spammer), limit);
        assert_eq!(r0.ids().intersection(&spammer_admitted).count(), limit - 1);
    }

    #[test]
    fn validators_with_disjoint_full_caches_converge_and_finalize() {
        for peer_attributed in [false, true] {
            let tc = TestCommittee::new(4, 3);
            let limit = Round::per_member_limit(&tc.committee);
            assert_eq!(limit, 8);

            // Give each of the 4 validators 32 completely distinct valid blocks
            // (128 distinct blocks total; zero overlap between any two caches).
            let mut global_seen = BTreeSet::new();
            let mut journals_and_rounds: Vec<(Journal<'_>, Round)> =
                (0..4).map(|i| tc.open_round(i)).collect();

            for (v_idx, (_, round)) in journals_and_rounds.iter_mut().enumerate() {
                for slot_idx in 0..MAX_MEMBERS {
                    let salt = (v_idx * 100 + slot_idx) as u64;
                    let b = tc.mint(v_idx, salt);
                    let h = b.native.hash();
                    assert!(global_seen.insert(h));
                    if peer_attributed {
                        let source_member = tc.validators[slot_idx / limit].id;
                        round
                            .admit_peer(
                                &tc.validators[v_idx].ledger,
                                &tc.committee,
                                source_member,
                                &b.encode().unwrap(),
                                Some(h),
                            )
                            .unwrap();
                    } else {
                        round
                            .admit(&tc.validators[v_idx].ledger, &b.encode().unwrap(), None)
                            .unwrap();
                    }
                }
                assert!(round.is_full());
                assert_eq!(round.ids().len(), MAX_MEMBERS);
                assert_eq!(
                    tc.validators[v_idx].ledger.pending_ids().unwrap().len(),
                    MAX_MEMBERS
                );
            }

            // Confirm pairwise disjointness across all 4 validators' full caches.
            for i in 0..4 {
                for j in (i + 1)..4 {
                    assert!(journals_and_rounds[i]
                        .1
                        .ids()
                        .is_disjoint(&journals_and_rounds[j].1.ids()));
                }
            }

            // Simulate the validator Round bulletin + Block fetch protocol
            // until all 4 validators commit height 1. When round-1 SCP
            // neighbor sampling splits leadership (< threshold), advance wall
            // time so `process_timeouts` opens the next nomination round.
            let mut finalized = [false; 4];
            for _step in 0..60 {
                let mut progressed = false;
                for i in 0..4 {
                    if finalized[i] {
                        continue;
                    }
                    let (ref mut j_i, ref mut r_i) = journals_and_rounds[i];
                    let before_stmt = r_i.latest.clone();
                    r_i.drive(&tc.committee, &tc.validators[i].key, j_i)
                        .unwrap();
                    if r_i.latest != before_stmt {
                        progressed = true;
                    }
                    if r_i.commit(&tc.committee, &tc.validators[i].ledger).unwrap() {
                        finalized[i] = true;
                        progressed = true;
                    }
                }
                if finalized.iter().all(|done| *done) {
                    break;
                }

                // Snapshot bulletins from every validator for height 1.
                let bulletins: Vec<(Hash, Bulletin)> = (0..4)
                    .map(|sender| {
                        let raw = super::super::reply(
                            &tc.validators[sender].ledger,
                            &journals_and_rounds[sender].1,
                            Request::Round { height: 1 },
                        )
                        .unwrap();
                        let b: Bulletin = decode(&raw, MAX_CERT + MAX_STATEMENT + 2048).unwrap();
                        (tc.validators[sender].id, b)
                    })
                    .collect();

                for receiver in 0..4 {
                    if finalized[receiver] {
                        continue;
                    }
                    for (sender, (sender_key, b)) in bulletins.iter().enumerate() {
                        if sender == receiver {
                            continue;
                        }
                        let missing = {
                            let (ref mut j_r, ref mut r_r) = journals_and_rounds[receiver];
                            if let Some(raw_cert) = &b.certificate {
                                let cert = tc
                                    .committee
                                    .verify_certificate(raw_cert, 1, r_r.parent)
                                    .unwrap();
                                r_r.accept_certificate(cert).unwrap();
                            }
                            if let Some(s) = &b.latest {
                                r_r.learn(
                                    s.clone(),
                                    &tc.committee,
                                    &tc.validators[receiver].key,
                                    j_r,
                                )
                                .unwrap();
                            }

                            // Select the next missing block using the same priority
                            // order as `Service::next_missing_block`.
                            let ready = r_r.ids();
                            if let Some(chosen) = r_r.cert.as_ref().map(VerifiedCertificate::block)
                            {
                                (!ready.contains(&chosen) && b.available.contains(&chosen))
                                    .then_some(chosen)
                            } else {
                                let avail_set: BTreeSet<Hash> =
                                    b.available.iter().copied().collect();
                                let sender_voted = r_r.statement_values_for(sender_key);
                                let all_voted = r_r.all_statement_values();
                                sender_voted
                                    .into_iter()
                                    .filter(|h| avail_set.contains(h))
                                    .chain(
                                        b.available
                                            .iter()
                                            .copied()
                                            .filter(|h| all_voted.contains(h)),
                                    )
                                    .chain(b.available.iter().copied())
                                    .find(|h| {
                                        !ready.contains(h)
                                            && r_r.can_admit_peer(&tc.committee, *sender_key, *h)
                                    })
                            }
                        };

                        if let Some(hash) = missing {
                            let block_bytes = super::super::reply(
                                &tc.validators[sender].ledger,
                                &journals_and_rounds[sender].1,
                                Request::Block { height: 1, hash },
                            )
                            .unwrap();
                            let r_r = &mut journals_and_rounds[receiver].1;
                            r_r.admit_peer(
                                &tc.validators[receiver].ledger,
                                &tc.committee,
                                *sender_key,
                                &block_bytes,
                                Some(hash),
                            )
                            .unwrap();
                            progressed = true;
                            assert!(r_r.ids().len() <= MAX_MEMBERS);
                            assert!(
                                tc.validators[receiver].ledger.pending_ids().unwrap().len()
                                    <= MAX_MEMBERS
                            );
                        }
                    }
                }
                if !progressed {
                    std::thread::sleep(Duration::from_millis(250));
                }
            }

            assert_eq!(finalized, [true, true, true, true]);
            let settled_tip = tc.validators[0].ledger.state().unwrap().tip_hash;
            for i in 0..4 {
                let state = tc.validators[i].ledger.state().unwrap();
                assert_eq!(state.height, 1);
                assert_eq!(state.tip_hash, settled_tip);
                assert!(tc.validators[i].ledger.pending_ids().unwrap().is_empty());
                let cert_raw = tc.validators[i].ledger.certificate(1).unwrap().unwrap();
                let cert = tc
                    .committee
                    .verify_certificate(&cert_raw, 1, tc.committee.anchor)
                    .unwrap();
                assert_eq!(cert.block(), settled_tip);
            }
        }
    }
}
