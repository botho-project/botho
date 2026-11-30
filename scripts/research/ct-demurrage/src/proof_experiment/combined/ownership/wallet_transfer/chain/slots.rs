//! Five-second inclusion trial for the inactive, single-transfer block fixture.
use super::*;
use std::{
    env, fs,
    io::{self, Read},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

const SLOT: Duration = Duration::from_secs(5);

struct Candidate {
    height: u64,
    txid: [u8; 32],
    block: Vec<u8>,
    delta: Delta,
    fee: u64,
    inputs: usize,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// The driver's HTTP receiver forwards one length-prefixed transaction per
// announced parent. Proof verification runs on a separate thread so a late
// proof cannot delay an empty block.
fn receive(
    parents: Receiver<Parent>,
    candidates: Sender<Candidate>,
    start: Instant,
) -> Result<(), String> {
    let mut input = io::stdin().lock();
    for parent in parents {
        let mut size = [0; 4];
        input.read_exact(&mut size).map_err(|e| e.to_string())?;
        let size = u32::from_le_bytes(size) as usize;
        if size > wire::MAX_TX {
            return Err("fixture transaction exceeds limit".into());
        }
        let mut tx = vec![0; size];
        input.read_exact(&mut tx).map_err(|e| e.to_string())?;
        let received = start.elapsed().as_micros();
        let block = block_bytes(&parent, &[&tx])?;
        let delta = Delta::verify(&parent, &block)?;
        let verified = start.elapsed().as_micros();
        let body = wire::unpack(&tx, &parent)?.0;
        let txid = transaction_id(&tx);
        println!(
            "CT_SLOT PROOF {} {} {} {received} {verified}",
            parent.height,
            hex(&txid),
            size
        );
        candidates
            .send(Candidate {
                height: parent.height,
                txid,
                block,
                delta,
                fee: body.fee,
                inputs: body.inputs.len(),
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn available_candidate(
    candidates: &Receiver<Candidate>,
    height: u64,
    deadline: Instant,
) -> Fallible<Option<Candidate>> {
    while Instant::now() < deadline {
        match candidates.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(candidate) if candidate.height == height => return Ok(Some(candidate)),
            Ok(candidate) if candidate.height < height => continue,
            Ok(_) => return Err("unexpected future fixture height".into()),
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => return Err("proof receiver stopped".into()),
        }
    }
    Ok(None)
}

#[test]
#[ignore = "interactive browser and native exact-height slot trial"]
fn timed_browser_inclusion() -> Fallible<()> {
    let path = std::path::PathBuf::from(env::var("CT_CHAIN_DIR")?);
    let funding = fs::read(path.join("funding.bin"))?;
    let db = path.join("db");
    fs::create_dir(&db)?;
    let journal = Journal::open(&db)?;
    let mut parent = journal.initialize(&funding)?;
    let anchor = parent.id;
    let opening = trials::balances(&parent)?;
    let _generators = bp();
    let (send_parent, parents) = mpsc::channel();
    let (send_candidate, candidates) = mpsc::channel();
    let start = Instant::now();
    let receiver = thread::spawn(move || receive(parents, send_candidate, start));
    let mut fee = 0;
    let mut inputs = 0;
    for slot in 1..=2 {
        let height = parent.height;
        let deadline = start + SLOT * slot;
        send_parent.send(journal.restore(&anchor)?)?;
        println!(
            "CT_SLOT OPEN {height} {} {}",
            hex(&parent.id),
            start.elapsed().as_micros()
        );
        let mut included = None;
        if let Some(candidate) = available_candidate(&candidates, height, deadline)? {
            let mut txn = journal.env.write_txn()?;
            journal.stage(&mut txn, &parent, &candidate.block, &candidate.delta)?;
            let staged = Instant::now();
            if staged < deadline {
                println!(
                    "CT_SLOT STAGED {height} {}",
                    staged.duration_since(start).as_micros()
                );
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                txn.commit()?;
                candidate.delta.apply(&mut parent);
                included = Some(hex(&candidate.txid));
                fee = u128::from(candidate.fee);
                inputs = candidate.inputs;
            }
        }
        if included.is_none() {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            journal.append(&mut parent, &[])?;
        }
        println!(
            "CT_SLOT CLOSE {height} {} {} {}",
            hex(&parent.id),
            included.as_deref().unwrap_or("-"),
            start.elapsed().as_micros()
        );
        if included.is_some() {
            break;
        }
    }
    drop(send_parent);
    receiver.join().map_err(|_| "fixture receiver panicked")??;
    drop(journal);
    let restored = Journal::open(&db)?.restore(&anchor)?;
    let closing = trials::balances(&restored)?;
    assert_eq!(restored.id, parent.id);
    assert_eq!(restored.spent.len(), inputs);
    assert_eq!(opening[2..], closing[2..]);
    assert_eq!(opening[0] - closing[0], closing[1] - opening[1] + fee);
    println!(
        "CT_SLOT RESTORED {} {} {inputs} {fee} {}",
        restored.height,
        hex(&restored.id),
        closing[1] - opening[1]
    );
    Ok(())
}
