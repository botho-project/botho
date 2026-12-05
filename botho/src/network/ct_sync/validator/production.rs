//! Live confidential block production with the node's RandomX minter.
use super::*;
use crate::node::{MintedMintingTx, Minter, MintingWork};
use bth_account_keys::PublicAddress;
use std::{
    net::SocketAddr,
    sync::{mpsc::Receiver, Arc},
    time::{Duration, Instant},
};

/// Runtime options for an explicitly enrolled confidential validator.
pub struct LiveOptions {
    pub committee: PathBuf,
    pub key: PathBuf,
    pub listen: Multiaddr,
    pub rpc: SocketAddr,
    pub payout: Option<PublicAddress>,
    pub threads: usize,
}
pub async fn run_live(ledger: ConfidentialLedger, n: Network, options: LiveOptions) -> Result<()> {
    ensure!(
        options.rpc.ip().is_loopback(),
        "confidential wallet RPC requires a loopback address"
    );
    let listener = tokio::net::TcpListener::bind(options.rpc).await?;
    let addr = listener.local_addr()?;
    let ledger = Arc::new(ledger);
    let mining = MiningOptions {
        payout: options.payout,
        threads: options.threads,
    };
    println!("{}", serde_json::json!({"wallet_rpc":addr.to_string()}));
    tokio::select! {
        r=serve_validator(&ledger,n,&options.committee,&options.key,options.listen,None,Some(mining))=>r,
        r=rpc::serve(listener,Arc::clone(&ledger),false)=>r,
    }
}
pub(super) struct MiningOptions {
    payout: Option<PublicAddress>,
    threads: usize,
}
// Allow an exact-parent payment to reach an otherwise empty proposal. Mining
// proceeds during the wait; a funded proposal can be assembled immediately.
const EMPTY_PROPOSAL_WINDOW: Duration = Duration::from_secs(2);

pub(super) struct Producer {
    worker: Option<Minter>,
    results: Receiver<MintedMintingTx>,
    parent: Hash,
    proposed: bool,
    propose_empty_at: Instant,
    ready: Option<MintedMintingTx>,
}
impl Producer {
    fn work(l: &ConfidentialLedger) -> Result<MintingWork> {
        let s = l.state()?;
        Ok(MintingWork {
            prev_block_hash: s.tip_hash,
            height: s.height.checked_add(1).context("slot overflow")?,
            difficulty: s.difficulty,
            total_minted: s.total_mined,
            min_timestamp: s.next_min_timestamp(),
        })
    }
    pub fn start(options: MiningOptions, l: &ConfidentialLedger) -> Result<Option<Self>> {
        let Some(payout) = options.payout else {
            return Ok(None);
        };
        let work = Self::work(l)?;
        let parent = work.prev_block_hash;
        let mut worker = Minter::new(options.threads, payout);
        let results = worker
            .take_tx_receiver()
            .context("missing mining result channel")?;
        worker.update_work(work);
        worker.start();
        Ok(Some(Self {
            worker: Some(worker),
            results,
            parent,
            proposed: false,
            propose_empty_at: Instant::now() + EMPTY_PROPOSAL_WINDOW,
            ready: None,
        }))
    }
    pub fn propose(&mut self, l: &ConfidentialLedger, r: &mut Round) -> Result<()> {
        let worker = self.worker.as_ref().context("miner stopped")?;
        if r.parent != self.parent {
            worker.update_work(Self::work(l)?);
            self.parent = r.parent;
            self.proposed = false;
            self.propose_empty_at = Instant::now() + EMPTY_PROPOSAL_WINDOW;
            self.ready = None;
        }
        for found in self.results.try_iter() {
            if !self.proposed
                && self.ready.is_none()
                && found.work_version == worker.current_work_version()
                && found.minting_tx.prev_block_hash == r.parent
                && found.minting_tx.block_height == r.height
            {
                self.ready = Some(found);
            }
        }
        if self.ready.is_some()
            && Instant::now() < self.propose_empty_at
            && l.pool_ids(r.parent)?.is_empty()
            && l.native_ids(r.parent)?.is_empty()
        {
            return Ok(());
        }
        if let Some(found) = self.ready.take() {
            let candidate = l.mined_candidate(found.minting_tx)?;
            let hash = r.admit(l, &candidate.encode()?, None)?;
            self.proposed = true;
            println!(
                "{}",
                serde_json::json!({"mined_proposal":r.height,"block":hex::encode(hash),"transfers":candidate.transfers.len(),"native_transfers":candidate.native.transactions.len()})
            );
        }
        Ok(())
    }
}
impl Drop for Producer {
    fn drop(&mut self) {
        if let Some(miner) = self.worker.take() {
            miner.stop();
        }
    }
}
