//! Drive the whole send loop against a scripted validator. The wallet file,
//! payment proofs, receipts and committee signatures are real. Only the
//! password entry, the confirmation prompt and the node are replaced.
use super::*;
use bth_crypto_keys::{Ed25519Pair, ReprBytes, Signer};
use bth_transaction_clsag::TxOutput;
use bth_transaction_types::ClusterTagVector;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};

const PASSWORD: &str = "send loop fixture";
const HEIGHT: u64 = 17_086;
const REWARD: u64 = 50_000_000_000_000;
const GROSS: u64 = 854_300_000_000_000_000;
/// The peer ID of the Ed25519 key whose seed is `[7; 32]`.
const VALIDATOR: &str = "12D3KooWRawPbxPtP1eZaJpumGnyWX2DcUyd3RQnydr3eAto4Az7";

thread_local! {
    static PROMPT: RefCell<Option<Box<dyn FnMut() -> bool>>> = const { RefCell::new(None) };
}

/// Stands in for the terminal in test builds of `run`.
pub(super) fn prompt_confirm(_: &str) -> Result<bool> {
    PROMPT.with_borrow_mut(|prompt| Ok(prompt.as_mut().context("unexpected prompt")?()))
}

/// The production decryption path with a scripted password.
pub(super) fn decrypt_wallet_with_rate_limiting(
    path: &Path,
) -> Result<(
    crate::storage::EncryptedWallet,
    zeroize::Zeroizing<String>,
    String,
)> {
    super::super::decrypt_with_prompt(path, || Ok(PASSWORD.to_owned()))
}

type Hash = [u8; 32];
type OnSubmit = fn(&mut Chain, &[u8]) -> Value;

struct Block {
    hash: Hash,
    proof: Value,
    batch: Vec<u8>,
}

/// The validator's view. `blocks` holds the certified child of each parent
/// height. `tip` is what the node claims, which a test can falsify.
struct Chain {
    committee: Hash,
    tip: Hash,
    height: u64,
    gross: u64,
    records: Vec<Value>,
    blocks: BTreeMap<u64, Block>,
    prompts: usize,
    submissions: Vec<(LedgerAnchor, Vec<u8>)>,
    /// One action per expected submission. An unexpected submission is
    /// recorded and answered with a malformed reply, which ends the send.
    on_submit: VecDeque<OnSubmit>,
}

impl Chain {
    fn anchor(&self) -> LedgerAnchor {
        LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis: decode(bth_address_codec::Network::Mainnet.genesis_hash()).unwrap(),
            tip: self.tip,
            height: self.height,
            epoch: 0,
            gross_issuance: self.gross.into(),
        }
    }

    /// Certify the next block, containing `wire` or no confidential payments.
    fn certify(&mut self, wire: Option<&[u8]>) {
        let height = self.height + 1;
        let mut batch = u32::from(wire.is_some()).to_le_bytes().to_vec();
        if let Some(wire) = wire {
            batch.extend((wire.len() as u32).to_le_bytes());
            batch.extend(wire);
            // The ledger stores each payment's encrypted outputs beside it.
            batch.extend([1u32, 0].map(u32::to_le_bytes).concat());
        }
        let native_root = [3; 32];
        let header = botho::block::BlockHeader {
            version: 0x43540101,
            prev_block_hash: self.tip,
            tx_root: Sha256::new()
                .chain_update(b"Botho confidential candidate body v1\0")
                .chain_update(native_root)
                .chain_update(Sha256::digest(&batch))
                .finalize()
                .into(),
            height,
            ..botho::block::BlockHeader::genesis()
        };
        let hash = header.hash();
        // An SCP Externalize statement for exactly this block, signed over the
        // committee, slot and parent. `WalletCommittee` checks all of it.
        let topic = bincode::serialize(&(4u32, (1u32, vec![hash]), 1u32)).unwrap();
        let validator = Ed25519Pair::try_from([7u8; 32].as_slice()).unwrap();
        let signature = validator.sign(
            &[
                b"Botho CT1 SCP statement v1\0".as_slice(),
                &self.committee,
                &height.to_le_bytes(),
                &self.tip,
                &topic,
            ]
            .concat(),
        );
        let key: Hash = validator.public_key().to_bytes()[..].try_into().unwrap();
        let signature: &[u8] = signature.as_ref();
        let statement = (key, topic, signature.to_vec());
        let certificate =
            bincode::serialize(&(self.committee, height, self.tip, hash, vec![statement])).unwrap();
        let proof = json!({
            "status": "finalized",
            "header": header,
            "certificate": hex::encode(certificate),
            "nativeRoot": native_root,
            "batchBytes": batch.len(),
        });
        self.blocks
            .insert(self.height, Block { hash, proof, batch });
        self.tip = hash;
        self.height = height;
    }

    fn reply(&mut self, request: &Value) -> Value {
        let params = &request["params"];
        let child = |height: &Value| self.blocks.get(&height.as_u64().unwrap());
        match request["method"].as_str().unwrap() {
            "node_getStatus" => json!({"tip": hex::encode(self.tip)}),
            "wallet_getFundingContext" => {
                let anchor = self.anchor();
                json!({
                    "committee": hex::encode(self.committee),
                    "networkMagic": anchor.network,
                    "genesis": hex::encode(anchor.genesis),
                    "parent": hex::encode(anchor.tip),
                    "height": anchor.height,
                    "originEpoch": anchor.epoch,
                    "grossIssuance": anchor.gross_issuance.to_string(),
                    "records": self.records,
                })
            }
            "wallet_submitAtParent" => {
                let wire = hex::decode(params["tx_hex"].as_str().unwrap()).unwrap();
                self.submissions.push((self.anchor(), wire.clone()));
                match self.on_submit.pop_front() {
                    Some(action) => action(self, &wire),
                    None => Value::Null,
                }
            }
            "wallet_getDecisionProof" => match child(&params["parentHeight"]) {
                Some(block) => block.proof.clone(),
                None => json!({"status": "pending"}),
            },
            "wallet_getDecisionPage" => {
                let height = params["height"].as_u64().unwrap() - 1;
                let offset = params["offset"].as_u64().unwrap() as usize;
                let rest = &self.blocks[&height].batch[offset..];
                let page = rest.len().min(botho::ledger::DECISION_PAGE_BYTES);
                json!(hex::encode(&rest[..page]))
            }
            "wallet_getInclusion" => {
                let id = params["txHash"].as_str().unwrap();
                let block = child(&params["parentHeight"]).unwrap();
                let (_, wire) = self.submissions.last().unwrap();
                let included = !wire.is_empty()
                    && transaction(wire) == id
                    && block.batch.windows(wire.len()).any(|part| part == wire);
                json!({
                    "status": if included { "confirmed" } else { "expired" },
                    "txHash": id,
                    "height": params["parentHeight"].as_u64().unwrap() + 1,
                    "parent": params["parent"],
                    "block": hex::encode(block.hash),
                })
            }
            method => panic!("unexpected wallet RPC {method}"),
        }
    }
}

fn transaction(wire: &[u8]) -> String {
    hex::encode(bth_ct1_archive::transaction_id(wire))
}

fn accepted(wire: &[u8]) -> Value {
    json!({"status": "accepted", "txHash": transaction(wire)})
}

fn exclude(chain: &mut Chain, wire: &[u8]) -> Value {
    chain.certify(None);
    accepted(wire)
}

fn include(chain: &mut Chain, wire: &[u8]) -> Value {
    chain.certify(Some(wire));
    accepted(wire)
}

struct Payment {
    dir: tempfile::TempDir,
    chain: Arc<Mutex<Chain>>,
    rpc: String,
    address: String,
}

impl Payment {
    /// A wallet owning a ring of mature rewards, and a node that performs one
    /// `on_submit` action per submission.
    async fn new(on_submit: &[OnSubmit]) -> Self {
        let phrase =
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";
        let keys = WalletKeys::from_mnemonic(phrase).unwrap();
        let dir = tempfile::tempdir().unwrap();
        crate::storage::EncryptedWallet::encrypt(phrase, PASSWORD)
            .unwrap()
            .save_new(&dir.path().join("wallet"))
            .unwrap();
        // The default range derives keys for 10,001 addresses on every send.
        std::fs::write(
            dir.path().join("wallet.subaddresses.json"),
            r#"{"subaddress_min":0,"subaddress_max":0}"#,
        )
        .unwrap();
        let tip = [1; 32];
        std::fs::write(
            dir.path().join("committee"),
            json!({
                "anchor_height": HEIGHT,
                "anchor_hash": hex::encode(tip),
                "threshold": 1,
                "members": [format!("/ip4/127.0.0.1/tcp/1/p2p/{VALIDATOR}")],
            })
            .to_string(),
        )
        .unwrap();
        let committee = WalletCommittee::load(
            &dir.path().join("committee"),
            bth_transaction_types::Network::Mainnet,
        )
        .unwrap()
        .digest();
        let records: Vec<_> = (0..bth_ct1_archive::MIN_FUNDING_RECORDS as u8)
            .map(|n| {
                let reward = TxOutput::new_hybrid_to_address(
                    REWARD,
                    &keys.public_address(),
                    0,
                    None,
                    ClusterTagVector::empty(),
                )
                .unwrap();
                json!({
                    "kind": "reward",
                    "id": hex::encode([n; 32]),
                    "index": 0,
                    "createdAt": 16_000 + u64::from(n),
                    "amount": REWARD.to_string(),
                    "publicKey": hex::encode(reward.public_key),
                    "targetKey": hex::encode(reward.target_key),
                    "kemCiphertext": reward.kem_ciphertext.map(hex::encode),
                })
            })
            .collect();
        let ring: Vec<_> = records
            .iter()
            .map(|r| json!({"id": r["id"], "index": r["index"]}))
            .collect();
        std::fs::write(
            dir.path().join("rings"),
            json!([{"spend": ring[4], "ring": ring}]).to_string(),
        )
        .unwrap();
        let chain = Arc::new(Mutex::new(Chain {
            committee,
            tip,
            height: HEIGHT,
            gross: GROSS,
            records,
            blocks: BTreeMap::new(),
            prompts: 0,
            submissions: Vec::new(),
            on_submit: on_submit.iter().copied().collect(),
        }));
        let node = Arc::clone(&chain);
        let url = crate::rpc_pool::tests::rpc_fixture(move |r| node.lock().unwrap().reply(r)).await;
        let rpc = reqwest::Url::parse(&url).unwrap().authority().to_owned();
        let address = keys
            .public_address_string(bth_address_codec::Network::Mainnet)
            .unwrap();
        Self {
            dir,
            chain,
            rpc,
            address,
        }
    }

    /// Run the production send. Every prompt is approved after `on_prompt`.
    async fn send(
        &self,
        pinned: bool,
        mut on_prompt: impl FnMut(&mut Chain) + 'static,
    ) -> Result<()> {
        let chain = Arc::clone(&self.chain);
        PROMPT.set(Some(Box::new(move || {
            let mut chain = chain.lock().unwrap();
            chain.prompts += 1;
            on_prompt(&mut chain);
            true
        })));
        let args = Args {
            address: self.address.clone(),
            amount: "1".into(),
            fee_limit: super::super::send::FeeLimit { max_fee: None },
            rpc: self.rpc.clone(),
            rpc_ca: None,
            committee: pinned.then(|| self.dir.path().join("committee")),
            rings: Some(self.dir.path().join("rings")),
            subaddress: Vec::new(),
        };
        run(&self.dir.path().join("wallet"), args).await
    }

    fn chain(&self) -> MutexGuard<'_, Chain> {
        self.chain.lock().unwrap()
    }

    fn receipt(&self, id: Option<&str>) -> Receipt {
        Journal::open(&self.dir.path().join("wallet"), false)
            .unwrap()
            .find(id)
            .unwrap()
    }
}

/// Verify a submitted proof against the parent it was submitted at.
fn verify(chain: &Chain, attempt: usize) -> bth_ct1_archive::VerifiedTransfer {
    let (anchor, wire) = &chain.submissions[attempt];
    let records: Vec<_> = chain
        .records
        .iter()
        .map(|r| {
            let record: funding::Record = serde_json::from_value(r.clone()).unwrap();
            let (point, _) = record.location();
            record.unpack(&point).unwrap().0
        })
        .collect();
    bth_ct1_archive::verify_settled_transfer(*anchor, &records, wire).unwrap()
}

#[tokio::test]
async fn certified_exclusion_is_retried_and_settles_with_one_prompt() {
    let payment = Payment::new(&[exclude, include]).await;
    payment.send(true, |_| {}).await.unwrap();
    let chain = payment.chain();
    assert_eq!((chain.prompts, chain.submissions.len()), (1, 2));
    // The replacement is a new proof on the certified child. Both proofs spend
    // the same input for the same fee, so at most one of them can settle.
    let (first, second) = (verify(&chain, 0), verify(&chain, 1));
    assert_eq!(chain.submissions[1].0.tip, chain.blocks[&HEIGHT].hash);
    assert_ne!(chain.submissions[0].1, chain.submissions[1].1);
    assert_eq!(first.key_images, second.key_images);
    assert_eq!(first.fee, second.fee);
    let ids = [0, 1].map(|n: usize| transaction(&chain.submissions[n].1));
    assert_eq!(
        payment.receipt(Some(&ids[0])).decision,
        Decision::Expired {
            height: HEIGHT + 1,
            block: hex::encode(chain.blocks[&HEIGHT].hash),
        }
    );
    let settled = payment.receipt(None);
    assert_eq!(settled.tx_hash, ids[1]);
    assert_eq!(
        settled.decision,
        Decision::Confirmed {
            height: HEIGHT + 2,
            block: hex::encode(chain.blocks[&(HEIGHT + 1)].hash),
        }
    );
}

#[tokio::test]
async fn changed_price_after_approval_stops_without_a_replacement() {
    let repriced: OnSubmit = |chain, wire| {
        chain.gross /= 100_000;
        exclude(chain, wire)
    };
    let payment = Payment::new(&[repriced]).await;
    let error = payment.send(true, |_| {}).await.unwrap_err();
    assert!(
        error.to_string().contains("fee or change differs"),
        "{error:#}"
    );
    let chain = payment.chain();
    assert_eq!((chain.prompts, chain.submissions.len()), (1, 1));
}

#[tokio::test]
async fn parent_outside_the_reviewed_chain_is_never_submitted_to() {
    // The next height is certified, but the node offers a different block there.
    let forked: fn(&mut Chain) = |chain| {
        chain.certify(None);
        chain.tip = [9; 32];
    };
    // The node offers a next height that it cannot certify.
    let uncertified: fn(&mut Chain) = |chain| {
        chain.certify(None);
        chain.blocks.clear();
    };
    for (advance, reason) in [
        (forked, "differs from the certified chain"),
        (uncertified, "could not certify"),
    ] {
        let payment = Payment::new(&[]).await;
        let error = payment.send(true, advance).await.unwrap_err();
        assert!(error.to_string().contains(reason), "{error:#}");
        let chain = payment.chain();
        assert_eq!((chain.prompts, chain.submissions.len()), (1, 0));
    }
}

#[tokio::test]
async fn approval_expires_after_eight_certified_blocks() {
    let payment = Payment::new(&[]).await;
    let error = payment
        .send(true, |chain| (0..8).for_each(|_| chain.certify(None)))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("approval expired"), "{error:#}");
    let chain = payment.chain();
    assert_eq!((chain.prompts, chain.submissions.len()), (1, 0));
}

#[tokio::test]
async fn new_parent_prompts_again_without_a_pinned_committee() {
    let payment = Payment::new(&[exclude, include]).await;
    payment.send(false, |_| {}).await.unwrap();
    let chain = payment.chain();
    assert_eq!((chain.prompts, chain.submissions.len()), (2, 2));
    assert_eq!(
        payment.receipt(None).tx_hash,
        transaction(&chain.submissions[1].1)
    );
}

#[tokio::test]
async fn unresolved_submission_is_not_replaced() {
    // The acknowledgment is lost, or the exclusion has no valid signature.
    let lost: OnSubmit = |_, _| Value::Null;
    let unsigned: OnSubmit = |chain, wire| {
        let reply = exclude(chain, wire);
        let block = chain.blocks.get_mut(&HEIGHT).unwrap();
        let mut certificate = block.proof["certificate"].as_str().unwrap().to_owned();
        let last = if certificate.ends_with("00") {
            "01"
        } else {
            "00"
        };
        certificate.replace_range(certificate.len() - 2.., last);
        block.proof["certificate"] = certificate.into();
        reply
    };
    for action in [lost, unsigned] {
        let payment = Payment::new(&[action]).await;
        assert!(payment.send(true, |_| {}).await.is_err());
        assert_eq!(payment.receipt(None).decision, Decision::Unresolved);
        // A second send is refused before it reaches the prompt.
        let error = payment.send(true, |_| {}).await.unwrap_err();
        assert!(error.to_string().contains("unresolved"), "{error:#}");
        let chain = payment.chain();
        assert_eq!((chain.prompts, chain.submissions.len()), (1, 1));
    }
}
