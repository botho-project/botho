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
