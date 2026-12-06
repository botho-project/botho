//! Whole-block SCP values and independently verifiable externalization
//! certificates for the confidential candidate protocol.
pub mod batch;
mod header;
pub use header::{DecisionHeader, CT1_BLOCK_VERSION};

use anyhow::{anyhow, ensure, Context, Result};
use bincode::Options;
use bth_common::{NodeID, ResponderId};
use bth_consensus_scp::{ballot::Ballot, Msg, QuorumSet, Topic};
use bth_crypto_keys::Ed25519Public;
use bth_transaction_types::Network;
use libp2p_identity::{self as identity, PeerId};
use multiaddr::{Multiaddr, Protocol};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub type Hash = [u8; 32];
pub const MAX_CHECKPOINT: usize = 2 * 1024 * 1024;
pub const MAX_MEMBERS: usize = 32;
pub const MAX_STATEMENT: usize = 8192;
pub const MAX_CERT: usize = MAX_MEMBERS * (MAX_STATEMENT + 160) + 256;
pub fn decode<T: DeserializeOwned>(bytes: &[u8], limit: usize) -> Result<T> {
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

pub struct Member {
    pub id: NodeID,
    pub peer: PeerId,
    pub addr: Multiaddr,
    public: identity::PublicKey,
}
pub struct Committee {
    pub digest: Hash,
    pub anchor_height: u64,
    pub anchor: Hash,
    pub quorum: QuorumSet,
    pub members: BTreeMap<Hash, Member>,
    pub threshold: usize,
}
impl Committee {
    pub fn load(path: &Path, network: Network) -> Result<Self> {
        Self::from_json(&fs::read(path)?, network)
    }

    pub fn from_json(bytes: &[u8], network: Network) -> Result<Self> {
        let cfg: Config = serde_json::from_slice(bytes)?;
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
    /// Authenticate the exact CT1 child of a reviewed parent on this committee.
    pub fn verify_child(
        &self,
        parent: Hash,
        parent_height: u64,
        header: &DecisionHeader,
        certificate: &str,
    ) -> Result<Hash> {
        let height = parent_height
            .checked_add(1)
            .context("decision height overflow")?;
        ensure!(
            parent_height >= self.anchor_height
                && (parent_height != self.anchor_height || parent == self.anchor),
            "reviewed parent outside pinned committee"
        );
        ensure!(
            header.version == CT1_BLOCK_VERSION
                && header.height == height
                && header.prev_block_hash == parent,
            "wrong decision header for reviewed parent"
        );
        ensure!(
            certificate.len() <= 2 * MAX_CERT,
            "decision certificate exceeds bound"
        );
        let cert = self.verify_certificate(&hex::decode(certificate)?, height, parent)?;
        ensure!(
            cert.block() == header.hash(),
            "certificate differs from decision header"
        );
        Ok(cert.block())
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
pub struct Statement {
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
        let check = |b: &Ballot<Hash>, zero: bool| -> Result<()> {
            ensure!(
                (zero && b.is_zero() && b.X.is_empty()) || (b.N > 0 && b.X.len() == 1),
                "SCP ballot must select exactly one block"
            );
            Ok(())
        };
        match &topic {
            Topic::Nominate(_) => (),
            Topic::NominatePrepare(_, p) | Topic::Prepare(p) => {
                check(&p.B, true)?;
                for b in [&p.P, &p.PP].into_iter().flatten() {
                    check(b, false)?;
                }
            }
            Topic::Commit(p) => check(&p.B, false)?,
            Topic::Externalize(p) => {
                check(&p.C, false)?;
                ensure!(p.HN >= p.C.N, "invalid externalize interval");
            }
        }
        let msg = Msg::new(member.id.clone(), c.quorum.clone(), height, topic);
        msg.validate().map_err(|e| anyhow!(e))?;
        ensure!(
            msg.values().len() <= MAX_MEMBERS,
            "too many block proposals"
        );
        Ok(msg)
    }
}
pub fn externalized(msg: &Msg<Hash>) -> Option<Hash> {
    if let Topic::Externalize(p) = &msg.topic {
        if let [hash] = p.C.X.as_slice() {
            return Some(*hash);
        }
    }
    None
}
#[derive(Serialize, Deserialize)]
pub struct Certificate {
    pub committee: Hash,
    pub height: u64,
    pub parent: Hash,
    pub block: Hash,
    pub statements: Vec<Statement>,
}
pub struct VerifiedCertificate {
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
    use bth_consensus_scp::msg::ExternalizePayload;

    #[test]
    fn certificate_requires_distinct_externalizations_for_the_exact_slot_and_parent() {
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
        let hash = [2; 32];
        fs::write(&path,serde_json::to_vec(&serde_json::json!({"anchor_height":10,"anchor_hash":hex::encode(anchor),"threshold":4,"members":addresses})).unwrap()).unwrap();
        let c = Committee::load(&path, Network::Mainnet).unwrap();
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
