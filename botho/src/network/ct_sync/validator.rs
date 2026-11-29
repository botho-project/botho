//! Fixed-committee SCP on validated confidential blocks. Each validator owns
//! its ledger and signing key. Peers exchange authenticated statements and
//! fetch proposed bodies on demand.
use super::*;
use crate::consensus::ct::{
    decode, externalized, Certificate, Committee, Statement, VerifiedCertificate, MAX_CERT,
    MAX_MEMBERS, MAX_STATEMENT,
};
use serde::Deserialize;
use sha2::Digest;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Read,
    path::PathBuf,
};
mod journal;
mod production;
mod rpc;
pub use production::{run_live, LiveOptions};
mod round;
mod service;
use journal::Journal;
use round::Round;

#[derive(Serialize, Deserialize)]
struct Bulletin {
    height: u64,
    parent: Hash,
    available: Vec<Hash>,
    latest: Option<Statement>,
    certificate: Option<Vec<u8>>,
}
fn reply(l: &ConfidentialLedger, r: &Round, request: Request) -> Result<Vec<u8>> {
    match request {
        Request::NativePool { parent } => Ok(bincode::serialize(&l.native_ids(parent)?)?),
        Request::NativeTransfer { parent, id } => l.native_body(parent, id),
        Request::Pool { parent } => Ok(bincode::serialize(&l.pool_ids(parent)?)?),
        Request::Transfer { parent, id } => l.pool_body(parent, id),
        Request::Block { height, hash } if height == r.height => l.pending_body(hash),
        Request::Block { height, hash } => l.candidate_block(height, hash)?.encode(),
        Request::Round { height } => {
            let bulletin = if height == r.height {
                Bulletin {
                    height,
                    parent: r.parent,
                    available: r.ids().into_iter().collect(),
                    latest: r.latest.clone(),
                    certificate: None,
                }
            } else {
                let certificate = l
                    .certificate(height)?
                    .context("certified slot unavailable")?;
                let block = l.block(height)?;
                Bulletin {
                    height,
                    parent: block.header.prev_block_hash,
                    available: vec![block.hash()],
                    latest: None,
                    certificate: Some(certificate),
                }
            };
            Ok(bincode::serialize(&bulletin)?)
        }
        Request::Headers { .. } => bail!("archive protocol required"),
    }
}
struct Pending {
    peer: PeerId,
    request: Request,
}
fn send(
    swarm: &mut Swarm<Behaviour>,
    out: &mut HashMap<request_response::OutboundRequestId, Pending>,
    member: &crate::consensus::ct::Member,
    request: Request,
) {
    let id = swarm.behaviour_mut().sync.send_request_with_addresses(
        &member.peer,
        request,
        vec![member.addr.clone()],
    );
    out.insert(
        id,
        Pending {
            peer: member.peer,
            request,
        },
    );
}
/// Give an operator a persistent validator identity for the committee file.
pub fn identity(key: &Path) -> Result<String> {
    Ok(load_or_create_keypair(key)?
        .public()
        .to_peer_id()
        .to_string())
}

pub fn certificate(
    l: &ConfidentialLedger,
    n: Network,
    config: &Path,
    height: u64,
) -> Result<serde_json::Value> {
    let c = Committee::load(config, n)?;
    let block = l.block(height)?;
    let bytes = l
        .certificate(height)?
        .context("no quorum certificate at height")?;
    let cert = c.verify_certificate(&bytes, height, block.header.prev_block_hash)?;
    ensure!(
        cert.block() == block.hash(),
        "certified block differs from ledger"
    );
    Ok(
        serde_json::json!({"height":height,"block":hex::encode(cert.block()),"parent":hex::encode(cert.parent()),"committee":hex::encode(c.digest),"signers":cert.signers(),"certificate":hex::encode(bytes)}),
    )
}
/// Run a validator and recover its latest durable local SCP state.
pub async fn run(
    l: &ConfidentialLedger,
    n: Network,
    config: &Path,
    key_file: &Path,
    listen: Multiaddr,
    proposals: Option<&Path>,
) -> Result<()> {
    serve_validator(l, n, config, key_file, listen, proposals, None).await
}
async fn serve_validator(
    l: &ConfidentialLedger,
    n: Network,
    config: &Path,
    key_file: &Path,
    listen: Multiaddr,
    proposals: Option<&Path>,
    live: Option<production::MiningOptions>,
) -> Result<()> {
    let c = Committee::load(config, n)?;
    let k = load_or_create_keypair(key_file)?;
    let id = k.public().try_into_ed25519()?.to_bytes();
    ensure!(
        c.members.contains_key(&id),
        "signing identity is outside the validator committee"
    );
    let mut journal = Journal::open(key_file, &k, l)?;
    let state = l.state()?;
    journal.recover(
        &c,
        state.height.checked_add(1).context("slot overflow")?,
        state.tip_hash,
        id,
        l,
    )?;
    ensure!(
        state.height >= c.anchor_height && l.block(c.anchor_height)?.hash() == c.anchor,
        "committee anchor differs from local history"
    );
    if state.height > c.anchor_height {
        let tip = l.block(state.height)?;
        let raw = l
            .certificate(state.height)?
            .context("missing certificate for validator tip")?;
        ensure!(
            c.verify_certificate(&raw, state.height, tip.header.prev_block_hash)?
                .block()
                == state.tip_hash,
            "stored certificate disagrees with validator tip"
        );
    }
    journal.finish_recovery(&c)?;
    let round = Round::new(&c, id, &journal, l)?;
    let mut swarm = swarm(n, k.clone(), ProtocolSupport::Full, true)?;
    let listener = swarm.listen_on(listen)?;
    let live_mode = live.is_some();
    let mut producer = live
        .map(|options| production::Producer::start(options, l))
        .transpose()?
        .flatten();
    let mut service = service::Service::new(l, c, k, id, journal, round);
    let mut pool_tick = tokio::time::interval(Duration::from_secs(1));
    pool_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tick = tokio::time::interval(Duration::from_millis(350));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);
    loop {
        let event = tokio::select! {
            result = &mut shutdown => {result?;return Ok(())},
            _ = pool_tick.tick(), if live_mode => { service.poll_pool(&mut swarm); continue; }
            _ = tick.tick() => {
                if let Some(miner)=producer.as_mut() {miner.propose(l,&mut service.round)?;}
                service.tick(&mut swarm,proposals)?; continue;
            }
            event = swarm.select_next_some() => event,
        };
        match event {
            SwarmEvent::NewListenAddr { address, .. } => {
                let listen = address.with(Protocol::P2p(*swarm.local_peer_id()));
                println!(
                    "{}",
                    serde_json::json!({"listen":listen.to_string(),"slot":service.round.height,"committee":hex::encode(service.committee.digest),"replaying_persisted_vote":service.round.latest.is_some(),"resumed_scp_state":service.round.restored})
                );
                std::io::stdout().flush()?;
            }
            SwarmEvent::ListenerClosed {
                listener_id,
                reason,
                ..
            } if listener_id == listener => {
                reason?;
                bail!("validator listener closed");
            }
            SwarmEvent::Behaviour(BehaviourEvent::Sync(event)) => {
                service.handle(&mut swarm, event)?
            }
            _ => {}
        }
    }
}
