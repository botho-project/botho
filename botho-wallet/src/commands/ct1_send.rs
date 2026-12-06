//! Prepare and approve a parent-bound confidential payment using a trusted
//! committee validator.
#[cfg(feature = "ct1-wallet")]
use super::{decrypt_wallet_with_rate_limiting, prompt_confirm};
#[cfg(feature = "ct1-wallet")]
use crate::{
    keys::WalletKeys,
    transaction::{format_amount, parse_amount, WalletScanner},
};
#[cfg(feature = "ct1-wallet")]
use anyhow::anyhow;
use anyhow::{bail, ensure, Context, Result};
#[cfg(feature = "ct1-wallet")]
use botho::ledger::WalletCommittee;
use bth_ct1_archive::{LedgerAnchor, SettledRecord};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    path::Path,
    time::Duration,
};

#[cfg(feature = "ct1-wallet")]
use serde::Serialize;
#[cfg(feature = "ct1-wallet")]
use std::{fs::File, io::Read, path::PathBuf};
#[cfg(feature = "ct1-wallet")]
mod approval;
mod discovery;
#[cfg(feature = "ct1-wallet")]
mod funding;
#[cfg(feature = "ct1-wallet")]
mod receipt;
use bth_ct1_archive::wallet_funding::{Outpoint, Plan, Selection};
#[cfg(feature = "ct1-wallet")]
use receipt::{Decision, Journal, Receipt};

#[cfg(feature = "ct1-wallet")]
#[derive(clap::Args)]
pub struct Args {
    /// Full receiving address on the wallet's network
    address: String,
    /// Exact amount in BTH
    amount: String,
    #[command(flatten)]
    fee_limit: super::send::FeeLimit,
    /// Trusted CT1 validator: a loopback socket address or an HTTPS endpoint
    #[arg(long)]
    rpc: String,
    /// Use only these PEM certificate authorities to authenticate the HTTPS
    /// endpoint
    #[arg(long, value_name = "PEM")]
    rpc_ca: Option<PathBuf>,
    /// Verify the final decision against this locally selected committee file.
    #[arg(long, value_name = "FILE")]
    committee: Option<PathBuf>,
    /// Override automatic local discovery with an explicit funding ring file
    #[arg(long)]
    rings: Option<PathBuf>,
    /// Additional owned subaddress outside the wallet's customer range
    /// (repeatable)
    #[arg(long)]
    subaddress: Vec<u64>,
}

pub(super) fn decode(s: &str) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    hex::decode_to_slice(s, &mut hash)?;
    Ok(hash)
}

#[cfg(feature = "ct1-wallet")]
fn load_plan(path: &Path) -> Result<Plan> {
    let mut data = Vec::new();
    File::open(path)?
        .take(128 * 1024 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 128 * 1024, "ring file too large");
    Plan::new(serde_json::from_slice(&data)?)
}

pub struct Node {
    http: reqwest::Client,
    url: reqwest::Url,
}
impl Node {
    pub fn connect(endpoint: &str, ca: Option<&Path>) -> Result<Self> {
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30));
        let url = if let Ok(addr) = endpoint.parse::<SocketAddr>() {
            ensure!(addr.ip().is_loopback(), "remote wallet RPC requires HTTPS");
            ensure!(ca.is_none(), "--rpc-ca requires an HTTPS endpoint");
            reqwest::Url::parse(&format!("http://{addr}/"))?
        } else {
            let url = reqwest::Url::parse(endpoint)
                .context("expected a loopback socket address or HTTPS URL")?;
            ensure!(
                url.scheme() == "https" && url.host().is_some(),
                "remote wallet RPC requires HTTPS"
            );
            ensure!(
                url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "wallet RPC URL must omit user information, query and fragment"
            );
            builder = builder.https_only(true);
            if let Some(path) = ca {
                let pem = std::fs::read(path)
                    .with_context(|| format!("reading RPC CA file {}", path.display()))?;
                let roots =
                    reqwest::Certificate::from_pem_bundle(&pem).context("invalid RPC CA bundle")?;
                ensure!(!roots.is_empty(), "RPC CA bundle contains no certificates");
                builder = builder.tls_built_in_root_certs(false);
                for root in roots {
                    builder = builder.add_root_certificate(root);
                }
            }
            url
        };
        Ok(Self {
            http: builder.build()?,
            url,
        })
    }

    pub fn endpoint(&self) -> &str {
        self.url.as_str()
    }

    /// Select the ring plan locally. Only public history and unordered ring
    /// members go over RPC. The caller supplies its own ownership scanner.
    pub async fn discover_funding(
        &self,
        network: bth_address_codec::Network,
        amount: u64,
        max_fee: Option<u64>,
        recover: impl FnMut(
            &SettledRecord,
            Option<Vec<u8>>,
            u32,
            [u8; 32],
        ) -> Result<Option<(u64, bth_crypto_keys::RistrettoPrivate)>>,
    ) -> Result<Plan> {
        discovery::discover(
            self,
            network,
            amount,
            &super::send::FeeLimit { max_fee },
            recover,
        )
        .await
    }

    pub async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        let mut resp = self
            .http
            .post(self.url.clone())
            .json(&json!({"jsonrpc":"2.0","method":method,"params":params,"id":1}))
            .send()
            .await?
            .error_for_status()?;
        ensure!(
            resp.status().is_success(),
            "wallet RPC returned HTTP {}",
            resp.status()
        );
        let mut raw = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            ensure!(
                chunk.len() <= 4 * 1024 * 1024 - raw.len(),
                "wallet RPC response too large"
            );
            raw.extend_from_slice(&chunk);
        }
        let reply: Value = serde_json::from_slice(&raw)?;
        ensure!(
            reply["jsonrpc"] == "2.0" && reply["id"] == 1,
            "invalid wallet RPC response"
        );
        if let Some(err) = reply.get("error") {
            bail!(
                "{method}: {}",
                err["message"].as_str().unwrap_or("RPC error")
            );
        }
        Ok(serde_json::from_value(
            reply.get("result").context("missing result")?.clone(),
        )?)
    }
    pub async fn tip(&self) -> Result<[u8; 32]> {
        #[derive(Deserialize)]
        struct Status {
            tip: String,
        }
        decode(&self.call::<Status>("node_getStatus", json!({})).await?.tip)
    }
}

#[cfg(feature = "ct1-wallet")]
pub async fn run(path: &Path, args: Args) -> Result<()> {
    let node = Node::connect(&args.rpc, args.rpc_ca.as_deref())?;
    let amount = parse_amount(&args.amount)?;
    ensure!(amount > 0, "amount must be positive");
    let explicit = args.rings.as_deref().map(load_plan).transpose()?;
    let journal = Journal::open(path, true)?;
    journal.ensure_resolved()?;
    let (wallet, phrase, _) = decrypt_wallet_with_rate_limiting(path)?;
    let network = wallet.address_network()?;
    let trust = args
        .committee
        .as_deref()
        .map(|file| WalletCommittee::load(file, funding::chain_network(network)))
        .transpose()?;
    let recipient = super::send::parse_address(&args.address, network)?;
    let keys = WalletKeys::from_mnemonic(&phrase)?;
    let indices = crate::storage::ct1_subaddresses(path, &args.subaddress)?;
    let scanner = WalletScanner::new(&keys).with_indices(indices.iter().copied())?;
    let plan = match explicit {
        Some(plan) => plan,
        None => {
            node.discover_funding(
                network,
                amount,
                args.fee_limit.max_fee,
                |r, kem, network, genesis| {
                    Ok(
                        funding::recover_owned(r, kem, network, genesis, &keys, &scanner)?
                            .map(|(opening, key)| (opening.amount, key)),
                    )
                },
            )
            .await?
        }
    };
    let mut selected_committee = None;
    let mut approval: Option<approval::Approval> = None;
    for _ in 0..bth_ct1_archive::wallet_funding::MAX_CHECKOUT_ATTEMPTS {
        let parent = node.tip().await?;
        let context: funding::Context = match node
            .call(
                "wallet_getFundingContext",
                json!({"parent":hex::encode(parent),"outpoints":plan.public()}),
            )
            .await
        {
            Ok(context) => context,
            Err(e) => {
                if node.tip().await? != parent {
                    continue;
                }
                return Err(e);
            }
        };
        let committee = decode(&context.committee)?;
        if let Some(trust) = &trust {
            ensure!(
                trust.digest() == committee,
                "funding context differs from pinned committee"
            );
        }
        ensure!(
            *selected_committee.get_or_insert(committee) == committee,
            "funding committee changed during payment review"
        );
        let (anchor, records, inputs) =
            context.recover(parent, network, &plan, |record, kem, magic, genesis| {
                funding::recover_owned(record, kem, magic, genesis, &keys, &scanner)
            })?;
        let prepared = bth_ct1_archive::prepare_wallet_payment(
            anchor,
            &records,
            inputs,
            &recipient,
            amount,
            &keys.public_address(),
        )
        .map_err(|e| anyhow!(e))?;
        if node.tip().await? != parent {
            println!("The chain advanced during preparation. Repricing the payment.");
            continue;
        }
        let fee = prepared.fee();
        let change = prepared.change();
        args.fee_limit.check(fee)?;
        let wire = if let (Some(approved), Some(trust)) = (&mut approval, trust.as_ref()) {
            approved.verify_parent(&node, trust, anchor, fee, change).await?;
            tokio::task::spawn_blocking(move || prepared.sign()).await
        } else {
            let scope = trust.as_ref().map(|_| approval::Approval::new(anchor, fee, change)).transpose()?;
            println!("Parent: {} ({})", hex::encode(parent), anchor.height);
            println!("Recipient: {}", args.address);
            println!("Amount: {}", format_amount(amount));
            println!("Fee: {}", format_amount(fee));
            println!("Change: {}", format_amount(change));
            if let Some(approved) = &scope {
                println!("One payment with these exact amounts, using the selected inputs. The wallet may retry on certified descendants through block {}.", approved.last_spend_height());
            }
            let proof = tokio::task::spawn_blocking(move || prepared.sign());
            let confirmation = prompt_confirm("Send this confidential payment?");
            let result = proof.await;
            if !confirmation? {
                println!("Aborted.");
                return Ok(());
            }
            approval = scope;
            result
        }
        .context("payment proof worker stopped")?
        .map_err(|e| anyhow!(e))?
        .wire;
        if node.tip().await? != parent {
            println!("The chain advanced. Checking the new payment terms.");
            continue;
        }
        let expected = hex::encode(bth_ct1_archive::transaction_id(&wire));
        #[derive(Deserialize)]
        #[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
        enum Outcome {
            Accepted {
                #[serde(rename = "txHash")]
                hash: String,
            },
            ParentChanged,
        }
        let mut receipt = Receipt {
            tx_hash: expected.clone(),
            committee: hex::encode(committee),
            parent: hex::encode(parent),
            parent_height: anchor.height,
            proof_required: trust.is_some(),
            decision: Decision::Unresolved,
        };
        journal.begin(&receipt)?;
        let result: Outcome = node.call("wallet_submitAtParent", json!({"parent":receipt.parent,"committee":receipt.committee,"tx_hex":hex::encode(wire)})).await
            .with_context(|| format!("Submission of {expected} did not return an acceptance receipt. Run ct1-status with the trusted committee RPC"))?;
        match result {
            Outcome::ParentChanged => {
                println!("The validator advanced before acceptance. Checking the reviewed block.")
            }
            Outcome::Accepted { hash } => {
                ensure!(
                    hash == expected,
                    "node returned a different transaction ID. Run ct1-status for {expected}"
                );
                println!("Validator accepted {expected}. Waiting for its block.");
            }
        }
        receipt.decision = wait_for_inclusion(&node, &receipt, trust.as_ref()).await
            .with_context(|| format!("Inclusion is unresolved for {expected}. Run ct1-status with the trusted committee RPC"))?;
        journal.save(&receipt)?;
        if matches!(receipt.decision, Decision::Confirmed { .. }) {
            println!("Transaction confirmed: {expected}");
            return Ok(());
        }
        println!("The block excluded {expected}. Checking the next payment opportunity.");
    }
    bail!("The payment could not settle within eight attempts. Check the reported transaction IDs.")
}

#[cfg(feature = "ct1-wallet")]
async fn inclusion(
    node: &Node,
    receipt: &Receipt,
    trust: Option<&WalletCommittee>,
) -> Result<Decision> {
    if let Some(trust) = trust {
        return tokio::time::timeout(
            Duration::from_secs(180),
            verified_inclusion(node, receipt, trust),
        )
        .await
        .context("timed out fetching the certified payment batch")?;
    }
    ensure!(
        !receipt.proof_required,
        "supply the pinned --committee file to verify this payment"
    );

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Inclusion {
        status: String,
        tx_hash: String,
        height: Option<u64>,
        parent: Option<String>,
        block: Option<String>,
    }
    let params = json!({"txHash":receipt.tx_hash,"parent":receipt.parent,"parentHeight":receipt.parent_height,"committee":receipt.committee});
    let reply: Inclusion = node.call("wallet_getInclusion", params).await?;
    ensure!(
        reply.tx_hash == receipt.tx_hash,
        "wrong transaction in inclusion response"
    );
    match reply.status.as_str() {
        "undecided" => Ok(Decision::Unresolved),
        "confirmed" | "expired" => {
            let height = receipt
                .parent_height
                .checked_add(1)
                .context("inclusion height overflow")?;
            ensure!(
                reply.height == Some(height) && reply.parent.as_ref() == Some(&receipt.parent),
                "inclusion decision differs from reviewed slot"
            );
            let block = hex::encode(decode(&reply.block.context("missing certified block")?)?);
            if reply.status == "confirmed" {
                Ok(Decision::Confirmed { height, block })
            } else {
                Ok(Decision::Expired { height, block })
            }
        }
        _ => bail!("unknown inclusion decision"),
    }
}

#[cfg(feature = "ct1-wallet")]
async fn verified_inclusion(
    node: &Node,
    receipt: &Receipt,
    trust: &WalletCommittee,
) -> Result<Decision> {
    use botho::ledger::{DecisionProof, DECISION_PAGE_BYTES};
    ensure!(
        trust.digest() == decode(&receipt.committee)?,
        "receipt differs from pinned committee"
    );
    let params = json!({"committee":receipt.committee, "parent":receipt.parent, "parentHeight":receipt.parent_height});
    let proof: DecisionProof = node.call("wallet_getDecisionProof", params).await?;
    let DecisionProof::Finalized(proof) = proof else {
        return Ok(Decision::Unresolved);
    };
    let verified = trust.verify(proof, decode(&receipt.parent)?, receipt.parent_height)?;
    let height = verified.height();
    let mut batch = Vec::with_capacity(verified.batch_bytes());
    while batch.len() < verified.batch_bytes() {
        let offset = batch.len();
        let len = DECISION_PAGE_BYTES.min(verified.batch_bytes() - offset);
        let page: String = node
            .call(
                "wallet_getDecisionPage",
                json!({"committee":receipt.committee, "height":height, "offset":offset}),
            )
            .await?;
        ensure!(page.len() == 2 * len, "incomplete decision page");
        batch.resize(offset + len, 0);
        hex::decode_to_slice(page, &mut batch[offset..])?;
    }
    let included = verified.contains(&batch, decode(&receipt.tx_hash)?)?;
    let block = hex::encode(verified.hash());
    println!("Verified committee signatures and certified payment batch at height {height}.");
    Ok(if included {
        Decision::Confirmed { height, block }
    } else {
        Decision::Expired { height, block }
    })
}

#[cfg(feature = "ct1-wallet")]
async fn wait_for_inclusion(
    node: &Node,
    receipt: &Receipt,
    trust: Option<&WalletCommittee>,
) -> Result<Decision> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let decision = inclusion(node, receipt, trust).await?;
        if decision != Decision::Unresolved {
            return Ok(decision);
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for certified inclusion"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(feature = "ct1-wallet")]
#[derive(clap::Args)]
pub struct StatusArgs {
    /// Read a specific saved transaction. Defaults to the most recent approved
    /// attempt.
    #[arg(long)]
    tx: Option<String>,
    /// Query a trusted validator of the original committee. Omit for the saved
    /// status.
    #[arg(long)]
    rpc: Option<String>,
    /// Verify the decision against this locally selected committee file.
    #[arg(long, requires = "rpc", value_name = "FILE")]
    committee: Option<PathBuf>,
    /// Use this PEM CA bundle to authenticate an HTTPS endpoint.
    #[arg(long, requires = "rpc", value_name = "PEM")]
    rpc_ca: Option<PathBuf>,
}

#[cfg(feature = "ct1-wallet")]
pub async fn status(path: &Path, args: StatusArgs) -> Result<()> {
    let journal = Journal::open(path, false)?;
    let mut receipt = journal.find(args.tx.as_deref())?;
    if let Some(endpoint) = args.rpc {
        let node = Node::connect(&endpoint, args.rpc_ca.as_deref())?;
        let trust = args
            .committee
            .as_deref()
            .map(|file| WalletCommittee::for_receipt(file, decode(&receipt.committee)?))
            .transpose()?;
        if trust.is_some() && !receipt.proof_required && receipt.decision == Decision::Unresolved {
            receipt.proof_required = true;
            journal.save(&receipt)?;
        }
        let decision = inclusion(&node, &receipt, trust.as_ref()).await?;
        if receipt.decision == Decision::Unresolved {
            if decision != Decision::Unresolved {
                receipt.decision = decision;
                journal.save(&receipt)?;
            }
        } else {
            ensure!(
                decision == receipt.decision,
                "validator disagrees with the saved decision"
            );
        }
    }
    receipt.show();
    Ok(())
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn loopback_sockets_and_https_urls_keep_their_address_and_path() {
        for (input, want) in [
            ("127.0.0.1:17110", "http://127.0.0.1:17110/"),
            ("[::1]:17110", "http://[::1]:17110/"),
            (
                "https://validator.example:8443/ct1",
                "https://validator.example:8443/ct1",
            ),
        ] {
            assert_eq!(Node::connect(input, None).unwrap().url.as_str(), want);
        }
    }

    #[test]
    fn reject_cleartext_remote_and_ambiguous_endpoint_credentials() {
        for endpoint in [
            "192.0.2.1:17110",
            "http://validator.example/ct1",
            "ftp://validator.example/ct1",
            "https://user@validator.example/ct1",
            "https://user:pass@validator.example/ct1",
            "https://validator.example/ct1?token=test",
            "https://validator.example/ct1#section",
        ] {
            assert!(Node::connect(endpoint, None).is_err(), "{endpoint}");
        }
        assert!(Node::connect("127.0.0.1:17110", Some(Path::new("ca.pem"))).is_err());
    }

    #[test]
    fn explicit_empty_root_store_stops_before_connecting() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(Node::connect("https://validator.example/ct1", Some(file.path())).is_err());
    }
}
