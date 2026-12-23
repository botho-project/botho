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
            // Peers can fill the candidate cache. The slot can still finalize
            // one of their blocks, so give up this proposal and keep voting.
            if r.is_full() {
                eprintln!(
                    "mined proposal at height {} skipped: candidate cache full",
                    r.height
                );
                self.proposed = true;
                return Ok(());
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        block::{Block, MintingTx},
        ledger::{mempool_tag_gate_tests as native, Ledger},
        transaction::PICOCREDITS_PER_CREDIT,
        wallet::{Wallet, WalletRead},
    };
    use bth_ct1_archive::{CoinbaseRecord, LedgerAnchor, SettledRecord, WalletInput};
    use std::sync::mpsc::Sender;

    /// A single-member committee on a confidential fork of a native chain. The
    /// producer has no mining threads; tests deliver mints through `found`.
    struct Fixture {
        dir: tempfile::TempDir,
        ledger: ConfidentialLedger,
        committee: Committee,
        key: identity::Keypair,
        round: Round,
        producer: Producer,
        found: Sender<MintedMintingTx>,
        wallet: Wallet,
        blocks: Vec<Block>,
    }

    /// `rewards` native blocks precede the fork, each paying `wallet`.
    fn fixture(rewards: usize) -> Fixture {
        let network = Network::Testnet;
        let (dir, original, wallet, blocks) = native::chain(rewards);
        let tip = original.get_chain_state().unwrap().tip_hash;
        drop(original);
        let ledger =
            ConfidentialLedger::fork(dir.path(), &dir.path().join("ct"), network, tip).unwrap();

        let key = identity::Keypair::generate_ed25519();
        let config = dir.path().join("committee.json");
        let committee = serde_json::json!({
            "anchor_height": rewards, "anchor_hash": hex::encode(tip), "threshold": 1,
            "members": [format!("/ip4/127.0.0.1/tcp/1/p2p/{}", key.public().to_peer_id())]
        });
        fs::write(&config, committee.to_string()).unwrap();
        let committee = Committee::load(&config, network).unwrap();
        let round = {
            let mut journal = Journal::open(&dir.path().join("key"), &key, &ledger).unwrap();
            journal.finish_recovery(&committee).unwrap();
            Round::new(&committee, id(&key), &journal, &ledger).unwrap()
        };

        let options = MiningOptions {
            payout: Some(wallet.default_address()),
            threads: 0,
        };
        let mut producer = Producer::start(options, &ledger).unwrap().unwrap();
        let (found, results) = std::sync::mpsc::channel();
        producer.results = results;
        Fixture {
            dir,
            ledger,
            committee,
            key,
            round,
            producer,
            found,
            wallet,
            blocks,
        }
    }

    fn id(key: &identity::Keypair) -> Hash {
        key.public().try_into_ed25519().unwrap().to_bytes()
    }

    impl Fixture {
        /// A valid mint for the ledger's current tip.
        fn mint(&self) -> MintedMintingTx {
            let work = Producer::work(&self.ledger).unwrap();
            let mut minting_tx = MintingTx::new(
                work.height,
                crate::block::calculate_block_reward(work.height, work.total_minted),
                &self.wallet.default_address(),
                work.prev_block_hash,
                work.difficulty,
                work.min_timestamp,
            );
            while !minting_tx.verify_pow() {
                minting_tx.nonce += 1;
            }
            MintedMintingTx {
                pow_priority: minting_tx.pow_priority(),
                minting_tx,
                work_version: self
                    .producer
                    .worker
                    .as_ref()
                    .unwrap()
                    .current_work_version(),
            }
        }

        fn propose(&mut self) {
            self.producer
                .propose(&self.ledger, &mut self.round)
                .unwrap();
        }

        /// Set the deadline out of reach, so only a payment can release a mint.
        fn hold(&mut self) {
            self.producer.propose_empty_at = Instant::now() + Duration::from_secs(3600);
        }

        fn is_holding(&self) -> bool {
            self.producer.ready.is_some()
                && !self.producer.proposed
                && self.round.ids().is_empty()
                && self.ledger.pending_ids().unwrap().is_empty()
        }

        /// A signed confidential payment spending one of the wallet's rewards.
        fn confidential_payment(&self) -> Vec<u8> {
            let state = self.ledger.state().unwrap();
            let original = Ledger::open(self.dir.path()).unwrap();
            let rewards = &self.blocks[..bth_ct1_archive::MIN_FUNDING_RECORDS];
            let input = native::coinbase(&original, &rewards[4]);
            let records: Vec<_> = rewards
                .iter()
                .map(|block| {
                    SettledRecord::Reward(CoinbaseRecord {
                        block: block.hash(),
                        height: block.height(),
                        amount: block.minting_tx.reward,
                        target_key: block.minting_tx.target_key,
                        public_key: block.minting_tx.public_key,
                    })
                })
                .collect();
            let anchor = LedgerAnchor {
                network: u32::from_le_bytes(Network::Testnet.magic_bytes()),
                genesis: original.get_block(0).unwrap().hash(),
                tip: state.tip_hash,
                height: state.height,
                epoch: 0,
                gross_issuance: state.total_mined,
            };
            let address = self.wallet.quantum_safe_address();
            let input = WalletInput {
                outpoint: (rewards[4].hash(), 0),
                opening: bth_ct_opening_reference::Opening {
                    amount: input.output.amount,
                    blinding: [0; 32],
                    memo: None,
                },
                spend_key: original.recover_input(&self.wallet, &input).unwrap(),
                ring: rewards.iter().map(|block| (block.hash(), 0)).collect(),
            };
            bth_ct1_archive::sign_wallet_payment(
                anchor,
                &records,
                vec![input],
                &address,
                PICOCREDITS_PER_CREDIT,
                &address,
            )
            .unwrap()
            .wire
        }

        /// The only proposal, which the ledger validated when it was admitted.
        fn proposal(&self) -> CandidateBlock {
            assert!(self.producer.proposed && self.producer.ready.is_none());
            let ids = self.ledger.pending_ids().unwrap();
            assert_eq!(self.round.ids(), ids.iter().copied().collect());
            let [id] = ids[..] else {
                panic!("expected one proposal")
            };
            CandidateBlock::decode(&self.ledger.pending_body(id).unwrap()).unwrap()
        }
    }

    #[test]
    fn empty_proposal_is_held_until_its_deadline() {
        let before = Instant::now();
        let mut f = fixture(0);
        let deadline = f.producer.propose_empty_at;
        assert!(deadline >= before + EMPTY_PROPOSAL_WINDOW);
        assert!(deadline <= Instant::now() + EMPTY_PROPOSAL_WINDOW);
        f.hold();
        f.found.send(f.mint()).unwrap();
        for _ in 0..3 {
            f.propose();
            assert!(f.is_holding());
        }
        f.producer.propose_empty_at = Instant::now();
        f.propose();
        let block = f.proposal();
        assert!(block.transfers.is_empty() && block.native.transactions.is_empty());
    }

    #[test]
    fn full_candidate_cache_skips_the_mined_proposal() {
        let mut f = fixture(0);
        f.producer.propose_empty_at = Instant::now();
        f.round.fill_candidates();
        let candidates = f.round.ids();
        f.found.send(f.mint()).unwrap();
        f.propose();
        assert!(f.producer.proposed && f.producer.ready.is_none());
        assert_eq!(f.round.ids(), candidates);
        assert!(f.ledger.pending_ids().unwrap().is_empty());
    }

    #[test]
    fn native_payment_releases_the_held_mint_early() {
        let mut f = fixture(31);
        f.hold();
        f.found.send(f.mint()).unwrap();
        f.propose();
        assert!(f.is_holding());

        let original = Ledger::open(f.dir.path()).unwrap();
        let input = native::coinbase(&original, &f.blocks[2]);
        let payment =
            native::stock_spend(&original, &f.wallet, &input, 10 * PICOCREDITS_PER_CREDIT);
        f.ledger
            .submit_transfer(bincode::serialize(&payment).unwrap())
            .unwrap();
        f.propose();
        let block = f.proposal();
        assert_eq!(block.native.transactions.len(), 1);
        assert_eq!(block.native.transactions[0].hash(), payment.hash());
    }

    #[test]
    fn confidential_payment_releases_the_held_mint_early() {
        let mut f = fixture(31);
        f.hold();
        f.found.send(f.mint()).unwrap();
        f.propose();
        assert!(f.is_holding());

        let wire = f.confidential_payment();
        f.ledger.submit_transfer(wire.clone()).unwrap();
        f.propose();
        assert_eq!(f.proposal().transfers, [wire]);
    }

    #[test]
    fn new_parent_drops_the_held_mint_and_restarts_the_window() {
        let mut f = fixture(0);
        f.hold();
        let stale = f.mint();
        f.found.send(f.mint()).unwrap();
        f.propose();
        assert!(f.is_holding());

        // Finalize another producer's block at this height.
        let settled = f.ledger.mined_candidate(f.mint().minting_tx).unwrap();
        let settled = f
            .round
            .admit(&f.ledger, &settled.encode().unwrap(), None)
            .unwrap();
        {
            let path = f.dir.path().join("key");
            let mut journal = Journal::open(&path, &f.key, &f.ledger).unwrap();
            while !f.round.commit(&f.committee, &f.ledger).unwrap() {
                f.round.drive(&f.committee, &f.key, &mut journal).unwrap();
            }
            f.round = Round::new(&f.committee, id(&f.key), &journal, &f.ledger).unwrap();
        }
        assert_eq!(f.round.parent, settled);

        // The old deadline has passed, and a late result for the old parent is
        // waiting. Neither may produce a proposal on the new parent.
        f.producer.propose_empty_at = Instant::now();
        f.found.send(stale).unwrap();
        let before = Instant::now();
        f.propose();
        assert!(f.producer.ready.is_none() && !f.producer.proposed);
        assert!(f.round.ids().is_empty());
        assert_eq!(f.producer.parent, settled);
        assert!(f.producer.propose_empty_at >= before + EMPTY_PROPOSAL_WINDOW);

        f.hold();
        f.found.send(f.mint()).unwrap();
        f.propose();
        assert!(f.is_holding());
        f.producer.propose_empty_at = Instant::now();
        f.propose();
        assert_eq!(f.proposal().native.header.prev_block_hash, settled);
    }
}
