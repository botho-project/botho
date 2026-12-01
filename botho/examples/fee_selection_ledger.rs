//! Inspect an offline testnet validator archive for fee-priority evidence
//! (#1731). Only temporary copies of the supplied LMDB files are opened by the
//! node.
use anyhow::{ensure, Context, Result};
use botho::{
    block::difficulty::EmissionController,
    ledger::{Ledger, TransferBlockCheck},
    node::commit_block_locked,
};
use bth_cluster_tax::FeeConfig;
use clap::Parser;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

#[derive(Parser)]
struct Args {
    /// Archived final validator data.mdb.
    #[arg(long)]
    ledger: PathBuf,
    /// Earlier canonical data.mdb, required when examining signed transfers.
    #[arg(long)]
    checkpoint: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    /// Height of the finalized child block, in ascending order when profiling.
    height: u64,
    #[serde(default)]
    hashes: Vec<String>,
}

fn copy_ledger(input: &Path, dest: &Path) -> Result<Ledger> {
    ensure!(input.is_file(), "expected an archived data.mdb file");
    fs::create_dir(dest)?;
    // The archive may be read-only. Create a writable private copy for Ledger's
    // normal open and checkpoint advancement, without inheriting source
    // permissions.
    let mut original = fs::File::open(input)?;
    let mut private = fs::File::create_new(dest.join("data.mdb"))?;
    io::copy(&mut original, &mut private)?;
    drop(private);
    let ledger = Ledger::open(dest).context("open private ledger copy")?;
    ensure!(
        ledger.get_block(0)?.hash() == botho::block::Block::genesis().hash(),
        "archived ledger is not testnet"
    );
    Ok(ledger)
}

struct Prestate {
    ledger: Arc<RwLock<Ledger>>,
    emission: EmissionController,
    height: u64,
}

impl Prestate {
    fn new(checkpoint: Ledger, source: &Ledger) -> Result<Self> {
        let state = checkpoint.get_chain_state()?;
        ensure!(
            source.get_block(state.height)?.hash() == state.tip_hash,
            "checkpoint is on a different chain"
        );
        let emission = EmissionController::from_chain_state(
            state.difficulty,
            state.total_mined,
            state.total_fees_burned,
            state.total_tx,
            state.epoch_tx,
            state.epoch_emission,
            state.epoch_burns,
            state.current_reward,
        );
        Ok(Self {
            ledger: Arc::new(RwLock::new(checkpoint)),
            emission,
            height: state.height,
        })
    }

    fn advance(&mut self, source: &Ledger, parent: u64) -> Result<()> {
        ensure!(
            self.height <= parent,
            "checkpoint or prior request is past the requested parent"
        );
        while self.height < parent {
            let block = source.get_block(self.height + 1)?;
            commit_block_locked(&self.ledger, &mut self.emission, &block)?;
            self.height += 1;
        }
        Ok(())
    }
}

fn profile(
    source: &Ledger,
    parent: &Ledger,
    height: u64,
    parent_hash: [u8; 32],
    hash: &str,
) -> Result<Value> {
    let id: [u8; 32] = hex::decode(hash)?
        .try_into()
        .ok()
        .context("invalid transaction hash length")?;
    let (tx, committed, _) = source
        .get_transaction(&id)?
        .context("signed transfer missing from final ledger")?;
    ensure!(
        tx.hash() == id && committed >= height,
        "indexed transfer identity or height mismatch"
    );
    ensure!(
        matches!(
            parent.check_transfer_for_block(&tx, height - 1, parent_hash)?,
            TransferBlockCheck::Valid
        ),
        "transfer is not valid at the proposal parent"
    );
    let cfg = FeeConfig::default();
    let wealth = parent.effective_cluster_wealth_from_outputs(&tx.outputs)?;
    let claimed = cfg.cluster_factor(wealth);
    let effective = parent
        .ring_floored_factor_for_tx(claimed, &tx, &cfg.cluster_curve)?
        .max(parent.import_floor_factor_from_inputs(&tx)?)
        .max(parent.import_floor_factor_from_outputs(&tx.outputs)?);
    let mut rings: Vec<_> = tx
        .inputs
        .clsag()
        .iter()
        .map(|input| input.ring.len())
        .collect();
    rings.sort_unstable();
    let mut outputs: Vec<_> = tx
        .outputs
        .iter()
        .map(|output| {
            (
                output.cluster_tags.entries.len(),
                output.has_memo(),
                output.kem_ciphertext.as_ref().map(|ct| ct.len()),
            )
        })
        .collect();
    outputs.sort_unstable();
    Ok(
        json!({"hash":hash,"fee":tx.fee,"height":committed,"settlement":tx.is_settlement(),
        "shape":{"bytes":bincode::serialized_size(&tx)?,"rings":rings,"outputs":outputs},
        "claimed_factor":claimed,"effective_factor":effective}),
    )
}

fn main() -> Result<()> {
    let args = Args::parse();
    let scratch = tempfile::tempdir()?;
    let source = copy_ledger(&args.ledger, &scratch.path().join("source"))?;
    let mut prestate = args
        .checkpoint
        .as_ref()
        .map(|path| Prestate::new(copy_ledger(path, &scratch.path().join("parent"))?, &source))
        .transpose()?;
    for line in io::stdin().lock().lines() {
        let req: Request = serde_json::from_str(&line?)?;
        ensure!(
            req.height > 0 && req.hashes.len() <= 256,
            "invalid selection request"
        );
        let child = source.get_block(req.height)?;
        ensure!(child.height() == req.height, "wrong archived block");
        let members: Vec<_> = child
            .transactions
            .iter()
            .map(|tx| (hex::encode(tx.hash()), tx.fee))
            .collect();
        let mut profiles = Vec::new();
        if !req.hashes.is_empty() {
            let state = prestate.as_mut().context("profiling needs a checkpoint")?;
            state.advance(&source, req.height - 1)?;
            let ledger = state
                .ledger
                .read()
                .map_err(|_| anyhow::anyhow!("checkpoint lock poisoned"))?;
            for hash in &req.hashes {
                profiles.push(profile(
                    &source,
                    &ledger,
                    req.height,
                    child.header.prev_block_hash,
                    hash,
                )?);
            }
        }
        println!(
            "{}",
            json!({"height":req.height,"hash":hex::encode(child.hash()),"parent_hash":hex::encode(child.header.prev_block_hash),
            "mint":hex::encode(child.minting_tx.hash()),"transfers":members,"profiles":profiles})
        );
    }
    Ok(())
}
