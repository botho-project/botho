//! The backup reader must use compatible LMDB locks while a writer is open.
use botho::ledger::Ledger;
use std::process::{Command, Output};
use tempfile::tempdir;

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_botho"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn live_backup_round_trips_without_overwriting_or_initializing() {
    let source = tempdir().unwrap();
    let restored = tempdir().unwrap();
    let ledger = Ledger::open(source.path()).unwrap();
    let tip = ledger.get_chain_state().unwrap().tip_hash;

    let source_path = source.path().to_str().unwrap();
    let restored_path = restored.path().to_str().unwrap();
    let target = restored.path().join("data.mdb");
    let output = target.to_str().unwrap();
    let verify = ["ledger", "verify", "--source", restored_path];
    assert!(!run(&verify).status.success());
    assert!(!target.exists());

    let backup = [
        "ledger",
        "backup",
        "--source",
        source_path,
        "--output",
        output,
    ];
    let copied = run(&backup);
    assert!(
        copied.status.success(),
        "{}",
        String::from_utf8_lossy(&copied.stderr)
    );
    let verified = run(&verify);
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    assert_eq!(
        String::from_utf8(verified.stdout).unwrap().trim(),
        format!("height=0 tip_hash={}", hex::encode(tip))
    );

    let original = std::fs::read(&target).unwrap();
    assert!(!run(&backup).status.success());
    assert_eq!(std::fs::read(&target).unwrap(), original);
    assert_eq!(ledger.get_chain_state().unwrap().tip_hash, tip);
}
