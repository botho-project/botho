use super::*;

pub(super) struct Service<'a> {
    ledger: &'a ConfidentialLedger,
    pub committee: Committee,
    key: identity::Keypair,
    id: Hash,
    journal: Journal<'a>,
    pub round: Round,
    member_keys: BTreeMap<PeerId, Hash>,
    pending: HashMap<request_response::OutboundRequestId, Pending>,
    sending: HashSet<request_response::InboundRequestId>,
    rejected_transfers: HashMap<PeerId, BTreeSet<Hash>>,
    rejected_blocks: HashMap<PeerId, BTreeSet<Hash>>,
}
impl<'a> Service<'a> {
    pub fn new(
        ledger: &'a ConfidentialLedger,
        committee: Committee,
        key: identity::Keypair,
        id: Hash,
        journal: Journal<'a>,
        round: Round,
    ) -> Self {
        let member_keys = committee
            .members
            .iter()
            .map(|(key, m)| (m.peer, *key))
            .collect();
        Self {
            ledger,
            committee,
            key,
            id,
            journal,
            round,
            member_keys,
            pending: HashMap::new(),
            sending: HashSet::new(),
            rejected_transfers: HashMap::new(),
            rejected_blocks: HashMap::new(),
        }
    }
    pub fn tick(&mut self, swarm: &mut Swarm<Behaviour>, proposals: Option<&Path>) -> Result<()> {
        if let Some(dir) = proposals {
            if let Err(e) = self.round.local_proposal(self.ledger, dir) {
                eprintln!("proposal at height {} refused: {e}", self.round.height);
            }
        }
        self.round
            .drive(&self.committee, &self.key, &mut self.journal)?;
        if self.round.commit(&self.committee, self.ledger)? {
            self.rejected_transfers.clear();
            self.rejected_blocks.clear();
            self.round = Round::new(&self.committee, self.id, &self.journal, self.ledger)?;
        }
        for (key, m) in &self.committee.members {
            if *key != self.id
                && !self.pending.values().any(|p| {
                    p.peer == m.peer
                        && matches!(p.request, Request::Round { .. } | Request::Block { .. })
                })
            {
                send(
                    swarm,
                    &mut self.pending,
                    m,
                    Request::Round {
                        height: self.round.height,
                    },
                );
            }
        }
        Ok(())
    }
    pub fn poll_pool(&mut self, swarm: &mut Swarm<Behaviour>) {
        let parent = self.round.parent;
        for (key, m) in &self.committee.members {
            if *key == self.id {
                continue;
            }
            for request in [Request::Pool { parent }, Request::NativePool { parent }] {
                let native = matches!(request, Request::NativePool { .. });
                if !self.pending.values().any(|p| {
                    p.peer == m.peer
                        && match p.request {
                            Request::Pool { .. } | Request::Transfer { .. } => !native,
                            Request::NativePool { .. } | Request::NativeTransfer { .. } => native,
                            _ => false,
                        }
                }) {
                    send(swarm, &mut self.pending, m, request);
                }
            }
        }
    }
    pub fn handle(
        &mut self,
        swarm: &mut Swarm<Behaviour>,
        event: request_response::Event<Request, Reply>,
    ) -> Result<()> {
        use request_response::{Event, Message};
        match event {
            Event::Message {
                peer,
                message:
                    Message::Request {
                        request_id,
                        request,
                        channel,
                    },
                ..
            } => {
                let response = if !self.member_keys.contains_key(&peer) {
                    Reply::Unavailable
                } else if self.sending.len() >= 8 {
                    Reply::Busy
                } else {
                    match reply(self.ledger, &self.round, request) {
                        Ok(data) => {
                            self.sending.insert(request_id);
                            Reply::Data(data)
                        }
                        Err(_) => Reply::Unavailable,
                    }
                };
                if swarm
                    .behaviour_mut()
                    .sync
                    .send_response(channel, response)
                    .is_err()
                {
                    self.sending.remove(&request_id);
                }
            }
            Event::Message {
                peer,
                message:
                    Message::Response {
                        request_id,
                        response,
                    },
                ..
            } => {
                let Some(pending) = self.pending.remove(&request_id) else {
                    return Ok(());
                };
                if let Reply::Data(bytes) = response {
                    if pending.peer == peer {
                        self.handle_data(swarm, peer, pending.request, &bytes)?;
                    }
                }
            }
            Event::OutboundFailure { request_id, .. } => {
                self.pending.remove(&request_id);
            }
            Event::InboundFailure { request_id, .. } | Event::ResponseSent { request_id, .. } => {
                self.sending.remove(&request_id);
            }
        }
        Ok(())
    }
    fn handle_data(
        &mut self,
        swarm: &mut Swarm<Behaviour>,
        peer: PeerId,
        request: Request,
        bytes: &[u8],
    ) -> Result<()> {
        let Some(key) = self.member_keys.get(&peer).copied() else {
            return Ok(());
        };
        match request {
            Request::Pool { parent } | Request::NativePool { parent }
                if parent == self.round.parent =>
            {
                let native = matches!(request, Request::NativePool { .. });
                let limit = ConfidentialLedger::MAX_POOL_ITEMS;
                let Ok(ids) = decode::<Vec<Hash>>(bytes, 8 + limit * 32) else {
                    return Ok(());
                };
                if ids.len() > limit {
                    return Ok(());
                }
                let have = if native {
                    self.ledger.native_ids(parent)?
                } else {
                    self.ledger.pool_ids(parent)?
                };
                if let Some(id) = ids.into_iter().find(|wanted| {
                    !have.contains(wanted)
                        && !self
                            .rejected_transfers
                            .get(&peer)
                            .is_some_and(|ids| ids.contains(wanted))
                        && !self
                            .pending
                            .values()
                            .any(|p| matches!(p.request,Request::Transfer{id,..}|Request::NativeTransfer{id,..} if id==*wanted))
                }) {
                    send(
                        swarm,
                        &mut self.pending,
                        &self.committee.members[&key],
                        if native {Request::NativeTransfer{parent,id}} else {Request::Transfer { parent, id }},
                    );
                }
            }
            Request::Transfer { parent, id } | Request::NativeTransfer { parent, id }
                if parent == self.round.parent =>
            {
                let native = matches!(request, Request::NativeTransfer { .. });
                let valid = bytes.len() <= ConfidentialLedger::MAX_TRANSFER_BYTES
                    && self
                        .ledger
                        .admit_wire(bytes.to_vec(), Some((parent, id, native)))
                        .is_ok();
                if !valid {
                    let ids = self.rejected_transfers.entry(peer).or_default();
                    if ids.len() < ConfidentialLedger::MAX_POOL_ITEMS {
                        ids.insert(id);
                    }
                }
            }
            Request::Block { height, hash } if height == self.round.height => {
                let could_admit = self.round.can_admit_peer(&self.committee, key, hash);
                if let Err(error) =
                    self.round
                        .admit_peer(self.ledger, &self.committee, key, bytes, Some(hash))
                {
                    if could_admit && !self.round.is_certified(hash) {
                        let ids = self.rejected_blocks.entry(peer).or_default();
                        if ids.len() < MAX_MEMBERS * 2 {
                            ids.insert(hash);
                        }
                    }
                    tracing::debug!(%peer,%error,"discarded candidate block");
                }
            }
            Request::Round { height } if height == self.round.height => {
                let Ok(b) = decode::<Bulletin>(bytes, MAX_CERT + MAX_STATEMENT + 2048) else {
                    return Ok(());
                };
                if b.height != height
                    || b.parent != self.round.parent
                    || b.available.len() > MAX_MEMBERS
                {
                    return Ok(());
                }
                if let Some(raw) = b.certificate {
                    let Ok(cert) =
                        self.committee
                            .verify_certificate(&raw, height, self.round.parent)
                    else {
                        return Ok(());
                    };
                    self.round.accept_certificate(cert)?;
                }
                if let Some(s) = b.latest {
                    if s.key != key
                        || s.verify(&self.committee, height, self.round.parent)
                            .is_err()
                    {
                        return Ok(());
                    }
                    self.round
                        .learn(s, &self.committee, &self.key, &mut self.journal)?;
                }
                if let Some(hash) = self.next_missing_block(peer, key, &b.available) {
                    send(
                        swarm,
                        &mut self.pending,
                        &self.committee.members[&key],
                        Request::Block { height, hash },
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn next_missing_block(&self, peer: PeerId, key: Hash, available: &[Hash]) -> Option<Hash> {
        let ready = self.round.ids();
        if let Some(chosen) = self.round.cert.as_ref().map(VerifiedCertificate::block) {
            return (!ready.contains(&chosen)).then_some(chosen);
        }
        let available_set: BTreeSet<Hash> = available.iter().copied().collect();
        let rejected = self.rejected_blocks.get(&peer);
        let in_flight = |target: Hash| {
            self.pending.values().any(|p| {
                matches!(p.request, Request::Block { height, hash }
                    if height == self.round.height && hash == target)
            })
        };
        let sender_voted = self.round.statement_values_for(&key);
        let all_voted = self.round.all_statement_values();
        sender_voted
            .into_iter()
            .filter(|h| available_set.contains(h))
            .chain(available.iter().copied().filter(|h| all_voted.contains(h)))
            .chain(available.iter().copied())
            .find(|h| {
                !ready.contains(h)
                    && !rejected.is_some_and(|ids| ids.contains(h))
                    && !in_flight(*h)
                    && self.round.can_admit_peer(&self.committee, key, *h)
            })
    }
}
