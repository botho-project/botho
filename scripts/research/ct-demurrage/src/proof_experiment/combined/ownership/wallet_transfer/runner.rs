use super::*;
use std::{env, fs, path::PathBuf, time::Instant};

// The external runner supplies a new private directory. Results contain only
// public fixture data.
#[test]
#[ignore = "explicit local transfer and timing run"]
fn wallet_proof_files() {
    let path = PathBuf::from(env::var_os("CT_WALLET_DIR").expect("CT_WALLET_DIR"));
    let mode = env::var("CT_WALLET_MODE").unwrap();
    let bank_file = path.join("parent.bin");
    if mode == "bank" {
        assert!(!bank_file.exists());
        fs::write(bank_file, bank()).unwrap();
        return;
    }
    let snapshot = fs::read(bank_file).unwrap();
    let start = Instant::now();
    let _ = bp();
    println!("WARM us={}", start.elapsed().as_micros());
    match mode.as_str() {
        "send" => {
            let n = env::var("CT_WALLET_SAMPLES")
                .unwrap_or_else(|_| "3".into())
                .parse::<u64>()
                .unwrap();
            assert!((1..=10).contains(&n));
            for sample in 0..n {
                let height = HEIGHT + sample;
                for count in [1, 4, 16] {
                    let target = path.join(format!("{count}-{height}.tx"));
                    assert!(!target.exists());
                    let start = Instant::now();
                    let tx = emit(&snapshot, count, height).unwrap();
                    let send_us = start.elapsed().as_micros();
                    let start = Instant::now();
                    validate(&snapshot, &tx, height).unwrap();
                    let verify_us = start.elapsed().as_micros();
                    let (sum, fee) = reconcile(&snapshot, &tx, height).unwrap();
                    assert!(validate(&snapshot, &tx, height + 1).is_err());
                    fs::write(target, &tx).unwrap();
                    println!("WALLET n={count} height={height} bytes={} send_us={send_us} verify_us={verify_us} received={sum} fee={fee}",tx.len());
                }
            }
        }
        "verify" => {
            let mut validated = 0;
            for entry in fs::read_dir(&path).unwrap() {
                let file = entry.unwrap().path();
                if file.extension().and_then(|s| s.to_str()) != Some("tx") {
                    continue;
                }
                let stem = file.file_stem().unwrap().to_str().unwrap();
                let height = stem.rsplit('-').next().unwrap().parse::<u64>().unwrap();
                let tx = fs::read(&file).unwrap();
                validate(&snapshot, &tx, height).unwrap();
                assert!(validate(&snapshot, &tx, height + 1).is_err());
                let (sum, fee) = reconcile(&snapshot, &tx, height).unwrap();
                println!("CROSS file={stem} received={sum} fee={fee}");
                validated += 1;
            }
            assert!(validated > 0);
        }
        _ => panic!("unknown operation"),
    }
}

#[test]
#[ignore = "writes a detached proof for an independently measured ledger checkpoint"]
fn detached_domestic_proof_files() {
    let dir = PathBuf::from(env::var_os("CT_WALLET_DIR").unwrap());
    let digest = |name| -> [u8; 32] {
        fs::read(dir.join(name))
            .unwrap()
            .try_into()
            .expect("32-byte checkpoint field")
    };
    let number = |name: &str| {
        fs::read_to_string(dir.join(name))
            .unwrap()
            .trim()
            .to_string()
    };
    let created: u64 = number("created").parse().unwrap();
    let issued = number("issuance").parse().unwrap();
    let anchor = LedgerAnchor {
        network: u32::from_le_bytes(
            fs::read(dir.join("network"))
                .unwrap()
                .try_into()
                .expect("network magic"),
        ),
        genesis: digest("genesis"),
        height: number("height").parse().unwrap(),
        tip: digest("tip"),
        epoch: created / ORIGIN_EPOCH_BLOCKS,
        gross_issuance: issued,
    };
    let path = dir.join("funding.bin");
    let funding = if path.exists() {
        fs::read(path).unwrap()
    } else {
        let mut prefix = NATIVE_MAGIC.to_vec();
        prefix.extend(created.to_le_bytes());
        let data = bank_with(
            Terms {
                network: anchor.network,
                genesis: anchor.genesis,
                created,
                issued,
                funding_root: None,
            },
            prefix,
        );
        fs::write(path, &data).unwrap();
        data
    };
    let root = hash(&[&funding]);
    let parent = Parent::at_ledger(&funding, root, anchor).unwrap();
    let tx = signed_for(&parent, 1, 1, 2).unwrap();
    let valid = archive::verify_at_ledger(anchor, &funding, root, &tx).unwrap();
    fs::write(dir.join("transfer.bin"), &tx).unwrap();
    fs::write(dir.join("image.bin"), valid.key_images[0]).unwrap();
    println!(
        "parent_height={} gross_issuance={} factor_in={} factor_out={} fee={}",
        anchor.height,
        issued,
        parent.terms.factor(1_000_000),
        parent.terms.factor(950_000),
        valid.fee
    );
    // Adjacent issuance amounts commonly map to the same integer factors.
    // The exact total must still bind the proof.
    let wrong = LedgerAnchor {
        gross_issuance: issued + 1,
        ..anchor
    };
    assert!(archive::verify_at_ledger(wrong, &funding, root, &tx).is_err());
    assert!(archive::verify_at_ledger(
        LedgerAnchor {
            tip: [0x6a; 32],
            ..anchor
        },
        &funding,
        root,
        &tx
    )
    .is_err());
}

#[test]
fn detached_domestic_proof_binds_funding_epoch_and_exact_parent_state() {
    let created = ORIGIN_EPOCH_BLOCKS + 1;
    let anchor = LedgerAnchor {
        network: u32::from_le_bytes(*b"BTHT"),
        genesis: [0x45; 32],
        height: created + 100,
        tip: [0x28; 32],
        epoch: 1,
        gross_issuance: 5_050_000_000_000_000,
    };
    let mut prefix = NATIVE_MAGIC.to_vec();
    prefix.extend(created.to_le_bytes());
    let funding = bank_with(
        Terms {
            network: anchor.network,
            genesis: anchor.genesis,
            created,
            issued: anchor.gross_issuance,
            funding_root: None,
        },
        prefix,
    );
    let root = hash(&[&funding]);
    let parent = Parent::at_ledger(&funding, root, anchor).unwrap();
    let tx = signed_for(&parent, 1, 1, 2).unwrap();
    let checked = archive::verify_at_ledger(anchor, &funding, root, &tx).unwrap();
    assert_eq!(checked.key_images.len(), 1);
    assert_eq!(checked.outputs, 1);
    for wrong in [
        LedgerAnchor { epoch: 0, ..anchor },
        LedgerAnchor {
            gross_issuance: anchor.gross_issuance + 1,
            ..anchor
        },
        LedgerAnchor {
            height: created,
            ..anchor
        },
        LedgerAnchor {
            height: u64::MAX,
            ..anchor
        },
        LedgerAnchor {
            genesis: GENESIS,
            ..anchor
        },
    ] {
        assert!(archive::verify_at_ledger(wrong, &funding, root, &tx).is_err());
    }
    assert!(archive::verify_at_ledger(anchor, &funding, [0; 32], &tx).is_err());
    let legacy = bank();
    assert!(archive::verify_at_ledger(anchor, &legacy, hash(&[&legacy]), &tx).is_err());
}
