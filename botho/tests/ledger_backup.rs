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

    for (expected, accept) in [
        (hex::encode_upper(tip), true),
        ("00".repeat(32), false),
        ("f".into(), false),
    ] {
        let mut pinned = verify.to_vec();
        pinned.extend(["--verify-hash", &expected]);
        assert_eq!(run(&pinned).status.success(), accept);
    }

    let original = std::fs::read(&target).unwrap();
    assert!(!run(&backup).status.success());
    assert_eq!(std::fs::read(&target).unwrap(), original);
    assert_eq!(ledger.get_chain_state().unwrap().tip_hash, tip);
}

#[test]
fn unreadable_monetary_state_cannot_be_verified_or_published() {
    use heed::{types::Bytes, Database, EnvOpenOptions};
    let source = tempdir().unwrap();
    drop(Ledger::open(source.path()).unwrap());
    let data = source.path().join("data.mdb");
    // This stopped test ledger has a valid header and tip, but an interrupted
    // metadata restore left it without the gross issuance counter.
    {
        let env = unsafe { EnvOpenOptions::new().max_dbs(16).open(source.path()) }.unwrap();
        let mut txn = env.write_txn().unwrap();
        let meta: Database<Bytes, Bytes> = env.open_database(&txn, Some("meta")).unwrap().unwrap();
        assert!(meta.delete(&mut txn, b"total_mined").unwrap());
        txn.commit().unwrap();
        env.prepare_for_closing().wait();
    }
    let before = std::fs::read(&data).unwrap();
    let path = source.path().to_str().unwrap();
    let output_dir = tempdir().unwrap();
    let output = output_dir.path().join("data.mdb");
    for args in [
        vec!["ledger", "verify", "--source", path],
        vec![
            "ledger",
            "backup",
            "--source",
            path,
            "--output",
            output.to_str().unwrap(),
        ],
    ] {
        let result = run(&args);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("missing total_mined"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert!(!output.exists());
    assert_eq!(std::fs::read(data).unwrap(), before);
}
