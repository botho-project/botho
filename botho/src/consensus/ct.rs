//! Whole-block SCP values and independently verifiable externalization
//! certificates for the confidential candidate protocol.
use anyhow::{anyhow, ensure, Context, Result};
use bincode::Options;
use bth_common::{NodeID, ResponderId};
use bth_consensus_scp::{ballot::Ballot, Msg, QuorumSet, Topic};
use bth_crypto_keys::Ed25519Public;
use bth_transaction_types::Network;
use libp2p::{identity, multiaddr::Protocol, Multiaddr, PeerId};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub(crate) type Hash = [u8; 32];
pub(crate) const MAX_CHECKPOINT: usize = 2 * 1024 * 1024;
pub(crate) const MAX_MEMBERS: usize = 32;
pub(crate) const MAX_STATEMENT: usize = 8192;
pub(crate) const MAX_CERT: usize = MAX_MEMBERS * (MAX_STATEMENT + 160) + 256;
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8], limit: usize) -> Result<T> {
    ensure!(bytes.len() <= limit, "validator message exceeds size limit");
    Ok(bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)?)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    anchor_height: u64,
    anchor_hash: String,
    threshold: u32,
    members: Vec<Multiaddr>,
}

pub(crate) struct Member {
    pub id: NodeID,
    pub peer: PeerId,
    pub addr: Multiaddr,
    public: identity::PublicKey,
}
pub(crate) struct Committee {
    pub digest: Hash,
    pub anchor_height: u64,
    pub anchor: Hash,
    pub quorum: QuorumSet,
    pub members: BTreeMap<Hash, Member>,
    pub threshold: usize,
}
impl Committee {
    pub fn load(path: &Path, network: Network) -> Result<Self> {
        let cfg: Config = serde_json::from_slice(&fs::read(path)?)?;
        let anchor: Hash = hex::decode(&cfg.anchor_hash)?
            .try_into()
            .map_err(|_| anyhow!("expected 32-byte anchor"))?;
        let n = cfg.members.len();
        let threshold = cfg.threshold as usize;
        ensure!(
            (1..=MAX_MEMBERS).contains(&n) && threshold <= n && threshold * 3 > n * 2,
            "expected intersecting supermajority committee"
        );
        let mut members = BTreeMap::new();
        for mut addr in cfg.members {
            let Some(Protocol::P2p(peer)) = addr.pop() else {
                anyhow::bail!("member address must end in /p2p/<peer-id>")
            };
            let public = identity::PublicKey::try_decode_protobuf(peer.as_ref().digest())?;
            ensure!(public.to_peer_id() == peer, "member identity mismatch");
            let raw = public.clone().try_into_ed25519()?.to_bytes();
            let id = NodeID {
                responder_id: ResponderId(peer.to_string()),
                public_key: Ed25519Public::try_from(raw.as_slice())
                    .map_err(|_| anyhow!("invalid validator Ed25519 key"))?,
            };
            ensure!(
                members
                    .insert(
                        raw,
                        Member {
                            id,
                            peer,
                            addr,
                            public
                        }
                    )
                    .is_none(),
                "duplicate validator"
            );
        }
        let mut digest = Sha256::new();
        digest.update(b"Botho CT1 SCP committee v1\0");
        digest.update(network.magic_bytes());
        digest.update(cfg.anchor_height.to_le_bytes());
        digest.update(anchor);
        digest.update(cfg.threshold.to_le_bytes());
        for key in members.keys() {
            digest.update(key);
        }
        let quorum = QuorumSet::new_with_node_ids(
            cfg.threshold,
            members.values().map(|m| m.id.clone()).collect(),
        );
        Ok(Self {
            digest: digest.finalize().into(),
            anchor_height: cfg.anchor_height,
            anchor,
            quorum,
            members,
            threshold,
        })
    }
    pub fn verify_certificate(
        &self,
        bytes: &[u8],
        height: u64,
        parent: Hash,
    ) -> Result<VerifiedCertificate> {
        let cert: Certificate = decode(bytes, MAX_CERT)?;
        ensure!(
            cert.height == height && cert.parent == parent && cert.committee == self.digest,
            "wrong certificate context"
        );
        ensure!(
            (self.threshold..=self.members.len()).contains(&cert.statements.len()),
            "insufficient or excess certificate signatures"
        );
        let mut seen = BTreeSet::new();
        for signed in &cert.statements {
            ensure!(seen.insert(signed.key), "duplicate certificate signer");
            let msg = signed.verify(self, height, parent)?;
            ensure!(
                externalized(&msg) == Some(cert.block),
                "signature does not externalize this block"
            );
        }
        Ok(VerifiedCertificate {
            cert,
            bytes: bytes.to_vec(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Statement {
    pub key: Hash,
    topic: Vec<u8>,
    signature: Vec<u8>,
}
fn signing_bytes(committee: Hash, height: u64, parent: Hash, topic: &[u8]) -> Vec<u8> {
    [
        b"Botho CT1 SCP statement v1\0".as_slice(),
        &committee,
        &height.to_le_bytes(),
        &parent,
        topic,
    ]
    .concat()
}
impl Statement {
    pub fn sign(
        key: &identity::Keypair,
        committee: &Committee,
        parent: Hash,
        msg: &Msg<Hash>,
    ) -> Result<Self> {
        let key_bytes = key.public().try_into_ed25519()?.to_bytes();
        let topic = bincode::serialize(&msg.topic)?;
        ensure!(
            topic.len() <= MAX_STATEMENT,
            "local SCP topic exceeds size limit"
        );
        let signature = key.sign(&signing_bytes(
            committee.digest,
            msg.slot_index,
            parent,
            &topic,
        ))?;
        Ok(Self {
            key: key_bytes,
            topic,
            signature,
        })
    }
    pub fn verify(&self, c: &Committee, height: u64, parent: Hash) -> Result<Msg<Hash>> {
        let member = c
            .members
            .get(&self.key)
            .context("unknown validator signature")?;
        ensure!(
            self.signature.len() == 64
                && self.topic.len() <= MAX_STATEMENT
                && member.public.verify(
                    &signing_bytes(c.digest, height, parent, &self.topic),
                    &self.signature
                ),
            "invalid validator signature"
        );
        let topic: Topic<Hash> = decode(&self.topic, MAX_STATEMENT)?;
        validate_block_ballots(&topic)?;
        let msg = Msg::new(member.id.clone(), c.quorum.clone(), height, topic);
        msg.validate().map_err(|e| anyhow!(e))?;
        ensure!(
            msg.values().len() <= MAX_MEMBERS,
            "too many block proposals"
        );
        Ok(msg)
    }
}

fn validate_block_ballots(topic: &Topic<Hash>) -> Result<()> {
    let check_active = |ballot: &Ballot<Hash>| -> Result<()> {
        ensure!(
            ballot.N > 0 && ballot.X.len() == 1,
            "active SCP ballot requires a positive counter and one block"
        );
        Ok(())
    };
    match topic {
        Topic::Nominate(_) => (),
        Topic::NominatePrepare(_, p) | Topic::Prepare(p) => {
            if !p.B.is_zero() {
                check_active(&p.B)?;
            }
            // SCP draft §3.6 permits a zero prepared counter; each prepared
            // ballot still names a single block.
            for ballot in [&p.P, &p.PP].into_iter().flatten() {
                ensure!(ballot.X.len() == 1, "prepared ballot must name one block");
            }
            if let Some(prime) = &p.PP {
                ensure!(
                    p.P.as_ref().is_some_and(|prepared| prepared.X != prime.X),
                    "prepared-prime ballot requires an incompatible prepared ballot"
                );
            }
        }
        Topic::Commit(p) => {
            check_active(&p.B)?;
            ensure!(p.CN > 0, "commit interval must start at a positive counter");
        }
        Topic::Externalize(p) => {
            check_active(&p.C)?;
            ensure!(p.HN >= p.C.N, "invalid externalize interval");
        }
    }
    Ok(())
}

pub(crate) fn externalized(msg: &Msg<Hash>) -> Option<Hash> {
    if let Topic::Externalize(p) = &msg.topic {
        if let [hash] = p.C.X.as_slice() {
            return Some(*hash);
        }
    }
    None
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Certificate {
    pub committee: Hash,
    pub height: u64,
    pub parent: Hash,
    pub block: Hash,
    pub statements: Vec<Statement>,
}
pub(crate) struct VerifiedCertificate {
    cert: Certificate,
    bytes: Vec<u8>,
}
impl VerifiedCertificate {
    pub fn committee(&self) -> Hash {
        self.cert.committee
    }
    pub fn height(&self) -> u64 {
        self.cert.height
    }
    pub fn parent(&self) -> Hash {
        self.cert.parent
    }
    pub fn block(&self) -> Hash {
        self.cert.block
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn signers(&self) -> usize {
        self.cert.statements.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_consensus_scp::msg::{
        CommitPayload, ExternalizePayload, NominatePayload, PreparePayload,
    };

    fn test_committee() -> (Committee, Vec<identity::Keypair>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("committee.json");
        let keys: Vec<_> = (0..5)
            .map(|_| identity::Keypair::generate_ed25519())
            .collect();
        let addresses: Vec<_> = keys
            .iter()
            .map(|k| format!("/ip4/127.0.0.1/tcp/7100/p2p/{}", k.public().to_peer_id()))
            .collect();
        let anchor = [1; 32];
        let config = serde_json::json!({
            "anchor_height": 10,
            "anchor_hash": hex::encode(anchor),
            "threshold": 4,
            "members": addresses,
        });
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        let c = Committee::load(&path, Network::Mainnet).unwrap();
        (c, keys)
    }

    #[test]
    fn prepared_counters_can_start_at_zero_before_commit() {
        let active = Ballot::new(1, &[[1; 32]]);
        let prepared = Ballot::new(0, &[[3; 32]]);
        let prime = Ballot::new(0, &[[2; 32]]);
        let payload = PreparePayload {
            B: active.clone(),
            P: Some(prepared.clone()),
            PP: Some(prime),
            HN: 0,
            CN: 0,
        };
        let (committee, keys) = test_committee();
        let key = &keys[0];
        let id = key.public().try_into_ed25519().unwrap().to_bytes();
        let sender = committee.members[&id].id.clone();
        let height = committee.anchor_height + 1;
        let nomination = NominatePayload {
            X: BTreeSet::new(),
            Y: BTreeSet::from([[1; 32]]),
        };
        for topic in [
            Topic::NominatePrepare(nomination, payload.clone()),
            Topic::Prepare(payload),
        ] {
            let msg = Msg::new(sender.clone(), committee.quorum.clone(), height, topic);
            let signed = Statement::sign(key, &committee, committee.anchor, &msg).unwrap();
            assert_eq!(
                signed.verify(&committee, height, committee.anchor).unwrap(),
                msg
            );
        }

        let no_commit = Topic::Commit(CommitPayload {
            B: active.clone(),
            PN: 1,
            HN: 1,
            CN: 0,
        });
        assert!(validate_block_ballots(&no_commit).is_err());

        for (ballot, valid) in [(prepared, false), (active, true)] {
            let commit = Topic::Commit(CommitPayload {
                B: ballot.clone(),
                PN: 1,
                HN: 1,
                CN: 1,
            });
            let externalize = Topic::Externalize(ExternalizePayload { C: ballot, HN: 1 });
            assert_eq!(validate_block_ballots(&commit).is_ok(), valid);
            assert_eq!(validate_block_ballots(&externalize).is_ok(), valid);
        }
    }

    #[test]
    fn certificate_requires_distinct_externalizations_for_the_exact_slot_and_parent() {
        let (c, keys) = test_committee();
        let anchor = c.anchor;
        let hash = [2; 32];
        let mut statements = Vec::new();
        for k in &keys[..4] {
            let id = k.public().try_into_ed25519().unwrap().to_bytes();
            let topic = Topic::Externalize(ExternalizePayload {
                C: Ballot::new(1, &[hash]),
                HN: 1,
            });
            statements.push(
                Statement::sign(
                    k,
                    &c,
                    anchor,
                    &Msg::new(c.members[&id].id.clone(), c.quorum.clone(), 11, topic),
                )
                .unwrap(),
            );
        }
        let mut cert = Certificate {
            committee: c.digest,
            height: 11,
            parent: anchor,
            block: hash,
            statements,
        };
        let encode = |v: &Certificate| bincode::serialize(v).unwrap();
        assert!(c.verify_certificate(&encode(&cert), 11, anchor).is_ok());
        assert!(c.verify_certificate(&encode(&cert), 12, anchor).is_err());
        assert!(c.verify_certificate(&encode(&cert), 11, [0; 32]).is_err());
        let last = cert.statements.pop().unwrap();
        assert!(c.verify_certificate(&encode(&cert), 11, anchor).is_err());
        cert.statements.push(cert.statements[0].clone());
        assert!(c.verify_certificate(&encode(&cert), 11, anchor).is_err());
        cert.statements[3] = last;
        cert.block = [3; 32];
        assert!(c.verify_certificate(&encode(&cert), 11, anchor).is_err());
        cert.block = hash;
        cert.statements[0].signature[0] ^= 1;
        assert!(c.verify_certificate(&encode(&cert), 11, anchor).is_err());
    }
}
