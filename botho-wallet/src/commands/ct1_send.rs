//! Prepare and approve a parent-bound confidential payment using a local
//! committee node.
use super::{decrypt_wallet_with_rate_limiting, prompt_confirm};
use crate::{
    keys::WalletKeys,
    transaction::{format_amount, parse_amount},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use bth_ct1_archive::{LedgerAnchor, SettledRecord, WalletPayment};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

mod discovery;
mod funding;

#[derive(clap::Args)]
pub struct Args {
    /// Full receiving address on the wallet's network
    address: String,
    /// Exact amount in BTH
    amount: String,
    /// Socket address of the locally configured CT1 validator
    #[arg(long)]
    rpc: SocketAddr,
    /// Override automatic local discovery with an explicit funding ring file
    #[arg(long)]
    rings: Option<PathBuf>,
    /// Additional owned subaddress indexes to check when recovering inputs
    #[arg(long)]
    subaddress: Vec<u64>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Outpoint {
    id: String,
    index: u32,
}

impl Outpoint {
    fn binary(&self) -> Result<([u8; 32], u32)> {
        Ok((decode(&self.id)?, self.index))
    }
}

pub(super) fn decode(s: &str) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    hex::decode_to_slice(s, &mut hash)?;
    Ok(hash)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    spend: Outpoint,
    ring: Vec<Outpoint>,
}
struct Plan {
    rings: Vec<Selection>,
    public: Vec<Outpoint>,
}
impl Plan {
    fn load(path: &Path) -> Result<Self> {
        let mut data = Vec::new();
        File::open(path)?
            .take(128 * 1024 + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= 128 * 1024, "ring file too large");
        Self::new(serde_json::from_slice(&data)?)
    }
    fn new(mut rings: Vec<Selection>) -> Result<Self> {
        ensure!(
            (1..=16).contains(&rings.len()),
            "expected one to sixteen input rings"
        );
        let mut real = BTreeSet::new();
        let mut public = BTreeSet::new();
        for r in &mut rings {
            r.spend.id = hex::encode(r.spend.binary()?.0);
            ensure!(real.insert(r.spend.clone()), "repeated input");
            for o in &mut r.ring {
                o.id = hex::encode(o.binary()?.0);
            }
            r.ring.sort();
            ensure!(
                r.ring.len() == bth_ct1_archive::MIN_FUNDING_RECORDS
                    && r.ring.windows(2).all(|p| p[0] != p[1])
                    && r.ring.binary_search(&r.spend).is_ok(),
                "invalid funding ring"
            );
            public.extend(r.ring.iter().cloned());
        }
        ensure!(
            rings
                .iter()
                .all(|r| r.ring.iter().all(|o| *o == r.spend || !real.contains(o))),
            "another selected input appears as a decoy"
        );
        Ok(Self {
            rings,
            public: public.into_iter().collect(),
        })
    }
}

struct Node {
    http: reqwest::Client,
    url: String,
}
impl Node {
    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        let mut resp = self
            .http
            .post(&self.url)
            .json(&json!({"jsonrpc":"2.0","method":method,"params":params,"id":1}))
            .send()
            .await?
            .error_for_status()?;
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
    async fn tip(&self) -> Result<[u8; 32]> {
        #[derive(Deserialize)]
        struct Status {
            tip: String,
        }
        decode(&self.call::<Status>("node_getStatus", json!({})).await?.tip)
    }
}

pub async fn run(path: &Path, args: Args) -> Result<()> {
    ensure!(
        args.rpc.ip().is_loopback(),
        "CT1 wallet requires a local committee RPC"
    );
    let amount = parse_amount(&args.amount)?;
    ensure!(amount > 0, "amount must be positive");
    let explicit = args.rings.as_deref().map(Plan::load).transpose()?;
    let (wallet, phrase, _) = decrypt_wallet_with_rate_limiting(path)?;
    let network = wallet.address_network()?;
    let recipient = super::send::parse_address(&args.address, network)?;
    let keys = WalletKeys::from_mnemonic(&phrase)?;
    let node = Node {
        url: format!("http://{}/", args.rpc),
        http: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()?,
    };
    let plan = match explicit {
        Some(plan) => plan,
        None => discovery::discover(&node, network, &keys, &args.subaddress, amount).await?,
    };
    for _ in 0..8 {
        let parent = node.tip().await?;
        let context: funding::Context = match node
            .call(
                "wallet_getFundingContext",
                json!({"parent":hex::encode(parent),"outpoints":plan.public}),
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
        let (anchor, records, inputs) =
            context.recover(parent, network, &plan, &keys, &args.subaddress)?;
        let WalletPayment { wire, fee, change } = bth_ct1_archive::sign_wallet_payment(
            anchor,
            &records,
            inputs,
            &recipient,
            amount,
            &keys.public_address(),
        )
        .map_err(|e| anyhow!(e))?;
        if node.tip().await? != parent {
            println!("The chain advanced during signing. Repricing the payment.");
            continue;
        }
        println!("Parent: {} ({})", hex::encode(parent), anchor.height);
        println!("Recipient: {}", args.address);
        println!("Amount: {}", format_amount(amount));
        println!("Fee: {}", format_amount(fee));
        println!("Change: {}", format_amount(change));
        if !prompt_confirm("Send this confidential payment?")? {
            println!("Aborted.");
            return Ok(());
        }
        if node.tip().await? != parent {
            println!("The chain advanced during review. Review the new payment before submitting.");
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
        let result: Outcome = node.call("wallet_submitAtParent", json!({"parent":hex::encode(parent),"tx_hex":hex::encode(wire)})).await
            .with_context(|| format!("Submission of {expected} did not return an acceptance receipt. Check tx_getStatus before retrying"))?;
        match result {
            Outcome::ParentChanged => {
                println!("The validator advanced before acceptance. Review the new payment before submitting.");
                continue;
            }
            Outcome::Accepted { hash } => ensure!(
                hash == expected,
                "node returned a different transaction ID; check {expected} before retrying"
            ),
        }
        println!("Validator accepted {expected}. Waiting for its block.");
        let decision = wait_for_inclusion(&node, &expected, parent, anchor.height).await
            .with_context(|| format!("Acceptance was acknowledged for {expected}. Check wallet_getInclusion before retrying"))?;
        if decision {
            println!("Transaction confirmed: {expected}");
            return Ok(());
        }
        println!("The certified block excluded {expected}. Review the replacement payment before submitting.");
    }
    bail!("The payment could not settle within eight reviews. Check the reported transaction IDs.")
}

async fn wait_for_inclusion(node: &Node, id: &str, parent: [u8; 32], height: u64) -> Result<bool> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Inclusion {
        status: String,
        tx_hash: String,
        height: Option<u64>,
        parent: Option<String>,
        block: Option<String>,
    }
    let parent = hex::encode(parent);
    let params = json!({"txHash":id,"parent":parent,"parentHeight":height});
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let reply: Inclusion = node.call("wallet_getInclusion", params.clone()).await?;
        ensure!(
            reply.tx_hash == id,
            "wrong transaction in inclusion response"
        );
        match reply.status.as_str() {
            "confirmed" | "expired" => {
                ensure!(
                    reply.height
                        == Some(height.checked_add(1).context("inclusion height overflow")?)
                        && reply.parent.as_ref() == Some(&parent),
                    "inclusion decision differs from reviewed slot"
                );
                decode(&reply.block.context("missing certified block")?)?;
                return Ok(reply.status == "confirmed");
            }
            "undecided" => {
                ensure!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for certified inclusion"
                );
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            _ => bail!("unknown inclusion decision"),
        }
    }
}
