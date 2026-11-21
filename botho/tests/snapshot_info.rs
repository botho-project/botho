use botho::ledger::Ledger;
use std::{fs::File, process::Command};
use tempfile::tempdir;

#[test]
fn snapshot_info_exit_status_reports_integrity() {
    let dir = tempdir().unwrap();
    let ledger = Ledger::open(dir.path()).unwrap();
    let mut snapshot = ledger.create_snapshot().unwrap();
    let path = dir.path().join("test.snapshot");
    let inspect = || {
        Command::new(env!("CARGO_BIN_EXE_botho"))
            .args(["--testnet", "snapshot", "info"])
            .arg(&path)
            .output()
            .unwrap()
    };

    snapshot.write_to(File::create(&path).unwrap()).unwrap();
    let valid = inspect();
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(String::from_utf8_lossy(&valid.stdout).contains("Verifying integrity... OK"));

    snapshot.commitment[0] ^= 1;
    snapshot.write_to(File::create(&path).unwrap()).unwrap();
    let damaged = inspect();
    assert!(!damaged.status.success());
    assert!(String::from_utf8_lossy(&damaged.stderr).contains("snapshot commitment mismatch"));
}
