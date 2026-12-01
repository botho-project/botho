//! Sync confidential candidate blocks from explicit archive peers. Receivers
//! pin their destination hash and validate the chain through the native writer.
use super::{load_or_create_keypair, SyncRateLimiter};
use crate::{
    block::{Block, BlockHeader},
    consensus::ct::{Committee, VerifiedCertificate},
    ledger::{CandidateBlock, ConfidentialLedger},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use bth_transaction_types::Network;
use futures::StreamExt;
use libp2p::{
    connection_limits, identity,
    multiaddr::Protocol,
    noise,
    request_response::{self, ProtocolSupport},
    swarm::{NetworkBehaviour, SwarmEvent},
    tcp, yamux, Multiaddr, PeerId, StreamProtocol, Swarm, SwarmBuilder,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::Duration,
};
pub mod validator;
mod wire;
use wire::{BlockCodec, Reply, Request};
type Hash = [u8; 32];

#[derive(NetworkBehaviour)]
struct Behaviour {
    sync: request_response::Behaviour<BlockCodec>,
    limits: connection_limits::Behaviour,
}
fn swarm(
    network: Network,
    identity: identity::Keypair,
    direction: ProtocolSupport,
    voting: bool,
) -> Result<Swarm<Behaviour>> {
    let name = match (network, voting) {
        (Network::Mainnet, true) => "/botho/ct1-scp/mainnet/1.0.0",
        (Network::Testnet, true) => "/botho/ct1-scp/testnet/1.0.0",
        (Network::Mainnet, false) => "/botho/ct1-sync/mainnet/1.0.0",
        (Network::Testnet, false) => "/botho/ct1-sync/testnet/1.0.0",
    };
    Ok(SwarmBuilder::with_existing_identity(identity)
        .with_tokio()
        .with_tcp(
            tcp::Config::default(),
            noise::Config::new,
            yamux::Config::default,
        )?
        .with_behaviour(|_| Behaviour {
            sync: request_response::Behaviour::with_codec(
                BlockCodec,
                [(StreamProtocol::new(name), direction)],
                request_response::Config::default()
                    .with_request_timeout(Duration::from_secs(20))
                    .with_max_concurrent_streams(8),
            ),
            limits: connection_limits::Behaviour::new(
                connection_limits::ConnectionLimits::default()
                    .with_max_pending_incoming(Some(16))
                    .with_max_established(Some(32))
                    .with_max_established_per_peer(Some(2)),
            ),
        })?
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(90)))
        .build())
}

fn archive_reply(ledger: &ConfidentialLedger, request: Request) -> Result<Vec<u8>> {
    match request {
        Request::Round { .. }
        | Request::Pool { .. }
        | Request::Transfer { .. }
        | Request::NativePool { .. }
        | Request::NativeTransfer { .. } => {
            bail!("validator protocol required")
        }
        Request::Block { height, hash } => ledger.candidate_block(height, hash)?.encode(),
        Request::Certificate { height, hash } => {
            ensure!(
                ledger.block(height)?.hash() == hash,
                "archive checkpoint differs"
            );
            ledger
                .certificate(height)?
                .context("no quorum certificate at height")
        }
        Request::Headers {
            height,
            hash,
            count,
        } => {
            let headers = ledger.sync_headers(height, hash, count)?;
            let mut raw = Vec::new();
            for h in headers {
                bincode::serialize_into(&mut raw, &h)?;
            }
            Ok(raw)
        }
    }
}

/// Serve accepted receipts from a candidate LMDB over authenticated TCP.
pub async fn serve(
    ledger: &ConfidentialLedger,
    network: Network,
    key_file: &Path,
    listen: Multiaddr,
) -> Result<()> {
    let mut swarm = swarm(
        network,
        load_or_create_keypair(key_file)?,
        ProtocolSupport::Inbound,
        false,
    )?;
    let listener = swarm.listen_on(listen)?;
    let mut limiter = SyncRateLimiter::default();
    let mut pending = HashSet::new();
    let mut cleanup = tokio::time::interval(Duration::from_secs(60));
    loop {
        let event = tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = cleanup.tick() => { limiter.cleanup(); continue; }
            event = swarm.select_next_some() => event,
        };
        match event {
            SwarmEvent::NewListenAddr { address, .. } => {
                let addr = address.with(Protocol::P2p(*swarm.local_peer_id()));
                println!("{}", serde_json::json!({"listen":addr.to_string()}));
                std::io::stdout().flush()?;
            }
            SwarmEvent::ListenerClosed {
                listener_id,
                reason,
                ..
            } if listener_id == listener => {
                reason.context("archive listener closed")?;
                bail!("archive listener closed");
            }
            SwarmEvent::Behaviour(BehaviourEvent::Sync(event)) => match event {
                request_response::Event::Message {
                    peer,
                    message:
                        request_response::Message::Request {
                            request_id,
                            request,
                            channel,
                        },
                    ..
                } => {
                    let reply = if pending.len() >= 4 || !limiter.check_and_record(&peer) {
                        Reply::Busy
                    } else {
                        match archive_reply(ledger, request) {
                            Ok(bytes) => {
                                pending.insert(request_id);
                                Reply::Data(bytes)
                            }
                            Err(e) => {
                                tracing::debug!(%peer, error=%e, "archive request unavailable");
                                Reply::Unavailable
                            }
                        }
                    };
                    if swarm
                        .behaviour_mut()
                        .sync
                        .send_response(channel, reply)
                        .is_err()
                    {
                        pending.remove(&request_id);
                    }
                }
                request_response::Event::ResponseSent { request_id, .. }
                | request_response::Event::InboundFailure { request_id, .. } => {
                    pending.remove(&request_id);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

struct ArchivePeers {
    swarm: Swarm<Behaviour>,
    addresses: Vec<(PeerId, Multiaddr)>,
    preferred: usize,
}
impl ArchivePeers {
    fn new(network: Network, peers: Vec<Multiaddr>) -> Result<Self> {
        ensure!(!peers.is_empty(), "at least one archive peer required");
        let mut addresses = Vec::new();
        for mut addr in peers {
            let Some(Protocol::P2p(peer)) = addr.pop() else {
                bail!("archive address must end in /p2p/<peer-id>");
            };
            addresses.push((peer, addr));
        }
        Ok(Self {
            swarm: swarm(
                network,
                identity::Keypair::generate_ed25519(),
                ProtocolSupport::Outbound,
                false,
            )?,
            addresses,
            preferred: 0,
        })
    }
    async fn request(&mut self, i: usize, request: Request) -> Result<Reply> {
        let (peer, addr) = &self.addresses[i];
        let id = self.swarm.behaviour_mut().sync.send_request_with_addresses(
            peer,
            request,
            vec![addr.clone()],
        );
        tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                if let SwarmEvent::Behaviour(BehaviourEvent::Sync(event)) =
                    self.swarm.select_next_some().await
                {
                    match event {
                        request_response::Event::Message {
                            peer: from,
                            message:
                                request_response::Message::Response {
                                    request_id,
                                    response,
                                },
                            ..
                        } if id == request_id && &from == peer => return Ok(response),
                        request_response::Event::OutboundFailure {
                            request_id, error, ..
                        } if id == request_id => return Err(anyhow!(error)),
                        _ => {}
                    }
                }
            }
        })
        .await
        .context("archive request timed out")?
    }

    async fn verified<T>(
        &mut self,
        request: Request,
        mut verify: impl FnMut(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let started = tokio::time::Instant::now();
        let mut delay = Duration::from_secs(1);
        loop {
            let mut busy = false;
            let mut failures = Vec::new();
            for off in 0..self.addresses.len() {
                let i = (self.preferred + off) % self.addresses.len();
                let checked = match self.request(i, request).await {
                    Ok(Reply::Data(bytes)) => verify(&bytes),
                    Ok(Reply::Busy) => {
                        busy = true;
                        Err(anyhow!("busy"))
                    }
                    Ok(Reply::Unavailable) => Err(anyhow!("checkpoint unavailable")),
                    Err(error) => Err(error),
                };
                match checked {
                    Ok(result) => {
                        self.preferred = i;
                        return Ok(result);
                    }
                    Err(error) => failures.push(format!("{}: {error}", self.addresses[i].0)),
                }
            }
            if !busy || started.elapsed() >= Duration::from_secs(75) {
                bail!(
                    "no archive peer supplied a verified response: {}",
                    failures.join(", ")
                );
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(8));
        }
    }
}

fn verified_headers(
    mut bytes: &[u8],
    height: u64,
    mut tip: Hash,
    count: u16,
) -> Result<Vec<BlockHeader>> {
    let mut result = Vec::with_capacity(usize::from(count));
    for offset in 0..u64::from(count) {
        let header: BlockHeader = bincode::deserialize_from(&mut bytes)?;
        ensure!(
            height.checked_sub(offset) == Some(header.height) && header.hash() == tip,
            "header differs from pinned chain"
        );
        tip = header.prev_block_hash;
        result.push(header);
    }
    ensure!(bytes.is_empty(), "trailing candidate headers");
    Ok(result)
}

fn stored_certificate(
    ledger: &ConfidentialLedger,
    committee: &Committee,
    block: &Block,
) -> Result<VerifiedCertificate> {
    let raw = ledger
        .certificate(block.height())?
        .context("no quorum certificate at height")?;
    let cert = committee.verify_certificate(&raw, block.height(), block.header.prev_block_hash)?;
    ensure!(
        cert.block() == block.hash(),
        "certified block differs from ledger"
    );
    Ok(cert)
}

#[derive(Serialize)]
pub struct CatchUp {
    pub from: u64,
    pub height: u64,
    pub tip: String,
    pub applied: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub committee: Option<String>,
}

/// Authenticate the target ancestry before writing. Keep only 32 bytes per
/// height on disk. Each forward block uses the normal atomic candidate writer.
pub async fn catch_up(
    ledger: &ConfidentialLedger,
    network: Network,
    addresses: Vec<Multiaddr>,
    height: u64,
    tip: Hash,
) -> Result<CatchUp> {
    catch_up_with_committee(ledger, network, addresses, height, tip, None).await
}

/// Require a quorum certificate for each block when a committee file is
/// supplied.
pub async fn catch_up_with_committee(
    ledger: &ConfidentialLedger,
    network: Network,
    addresses: Vec<Multiaddr>,
    height: u64,
    tip: Hash,
    committee_file: Option<&Path>,
) -> Result<CatchUp> {
    let committee = committee_file
        .map(|p| Committee::load(p, network))
        .transpose()?;
    let committee_id = committee.as_ref().map(|c| hex::encode(c.digest));
    let state = ledger.state()?;
    if let Some(c) = &committee {
        ensure!(
            height >= c.anchor_height
                && state.height >= c.anchor_height
                && ledger.block(c.anchor_height)?.hash() == c.anchor,
            "committee anchor differs from requested history"
        );
        if state.height > c.anchor_height {
            ensure!(
                ledger.wallet_committee()? == c.digest,
                "different validator committee"
            );
            stored_certificate(ledger, c, &ledger.block(state.height)?)?;
        }
    }
    if height <= state.height {
        ensure!(
            ledger.block(height)?.hash() == tip,
            "checkpoint differs from local history"
        );
        if let Some(c) = &committee {
            if state.height == c.anchor_height {
                ledger.enroll(c.digest, c.anchor_height, c.anchor, None)?;
            } else if height > c.anchor_height && height != state.height {
                stored_certificate(ledger, c, &ledger.block(height)?)?;
            }
        }
        return Ok(CatchUp {
            from: state.height,
            height,
            tip: hex::encode(tip),
            applied: 0,
            committee: committee_id,
        });
    }
    let span = height - state.height;
    ensure!(
        span.checked_mul(32).is_some(),
        "checkpoint range exceeds file offsets"
    );
    let mut peers = ArchivePeers::new(network, addresses)?;
    let mut hashes = tempfile::tempfile()?;
    let mut end = height;
    let mut expected = tip;
    while end > state.height {
        let count =
            (end - state.height).min(u64::from(ConfidentialLedger::MAX_SYNC_HEADERS)) as u16;
        let headers = peers
            .verified(
                Request::Headers {
                    height: end,
                    hash: expected,
                    count,
                },
                |bytes| verified_headers(bytes, end, expected, count),
            )
            .await?;
        for header in headers {
            hashes.write_all(&expected)?;
            expected = header.prev_block_hash;
        }
        end -= u64::from(count);
    }
    ensure!(
        expected == state.tip_hash,
        "target checkpoint does not descend from local tip"
    );
    let mut applied = 0;
    let mut parent = state.tip_hash;
    for step in 0..span {
        let h = state.height + step + 1;
        hashes.seek(SeekFrom::Start((span - 1 - step) * 32))?;
        let mut hash = [0; 32];
        hashes.read_exact(&mut hash)?;
        let certificate = if let Some(c) = &committee {
            Some((
                c,
                peers
                    .verified(Request::Certificate { height: h, hash }, |raw| {
                        let cert = c.verify_certificate(raw, h, parent)?;
                        ensure!(
                            cert.block() == hash,
                            "certificate differs from pinned header"
                        );
                        Ok(cert)
                    })
                    .await?,
            ))
        } else {
            None
        };
        let committed = peers
            .verified(Request::Block { height: h, hash }, |raw| {
                let block = CandidateBlock::decode(raw)?;
                ensure!(
                    block.native.height() == h && block.native.hash() == hash,
                    "archive body differs from pinned header"
                );
                let result = match &certificate {
                    Some((c, cert)) => {
                        let anchor = (step == 0).then_some((c.anchor_height, c.anchor));
                        ledger.apply_certified_from(&block, cert, anchor)
                    }
                    None => ledger.apply(&block),
                };
                match result {
                    Ok(_) => Ok(true),
                    Err(_) if ledger.candidate_block(h, hash).is_ok() => {
                        if let Some(c) = &committee {
                            stored_certificate(ledger, c, &block.native)?;
                        }
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            })
            .await?;
        applied += u64::from(committed);
        parent = hash;
    }
    ensure!(
        ledger.block(height)?.hash() == tip,
        "ledger did not reach requested checkpoint"
    );
    Ok(CatchUp {
        from: state.height,
        height,
        tip: hex::encode(tip),
        applied,
        committee: committee_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descending_headers_require_exact_ancestry_and_count() {
        let mut first = BlockHeader::genesis();
        first.height = 8;
        let mut next = first.clone();
        next.height = 9;
        next.prev_block_hash = first.hash();
        let mut raw = bincode::serialize(&next).unwrap();
        raw.extend(bincode::serialize(&first).unwrap());
        assert_eq!(
            verified_headers(&raw, 9, next.hash(), 2).unwrap()[1].hash(),
            first.hash()
        );
        assert!(verified_headers(&raw, 9, first.hash(), 2).is_err());
        assert!(verified_headers(&raw, 9, next.hash(), 1).is_err());
        raw.pop();
        assert!(verified_headers(&raw, 9, next.hash(), 2).is_err());
    }
}
