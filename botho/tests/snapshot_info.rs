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

#[test]
fn snapshot_load_checks_operator_checkpoint_before_creating_ledger() {
    let dir = tempdir().unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        "network_type = \"testnet\"\n[network]\n[minting]\nenabled = false\n",
    )
    .unwrap();
    let args = |block: &str, state: &str| {
        Command::new(env!("CARGO_BIN_EXE_botho"))
            .args(["--testnet", "--config"])
            .arg(&config)
            .args(["snapshot", "load", "--input"])
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/testnet-height-8.snapshot"
            ))
            .args(["--verify-hash", block, "--verify-commitment", state])
            .output()
            .unwrap()
    };
    let tip = "de83ea58356149f01c8767f4423c75c326d8bf72b4034c9b9a624717f04a6d34";
    let commitment = "96cf8536e6a517e370b1ffa610f808ab6cde82239a690f7818f6dfb00f0d1aca";
    for (block, state, message) in [
        (tip, tip, "differs from the trusted checkpoint"),
        (commitment, commitment, "Block hash mismatch"),
        (tip, "abcd", "64 hex digits"),
    ] {
        let result = args(block, state);
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(message), "{error}");
        assert!(!dir.path().join("ledger").exists());
    }
    let restored = args(tip, commitment);
    assert!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stderr)
    );
    let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
    assert_eq!(
        hex::encode(ledger.create_snapshot().unwrap().commitment),
        commitment
    );
}
