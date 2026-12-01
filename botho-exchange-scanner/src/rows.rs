//! Decode a confirmed page from the scanner's configured node.
use anyhow::{ensure, Context as _, Result};
use botho_exchange_scanner::scanner::RpcOutput;
use bth_transaction_clsag::lottery_v2::{
    base_target, crypto_output_index, LotteryContext, OutputDerivation,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outpoint<'a> {
    tx_hash: &'a str,
    output_index: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    tx_hash: &'a str,
    output_index: u32,
    public_key: &'a str,
    target_key: &'a str,
    amount_commitment: &'a str,
    kem_ciphertext: Option<&'a str>,
    #[serde(default)]
    coinbase: bool,
    #[serde(default)]
    lottery: bool,
    lottery_context: Option<LotteryContext>,
    crypto_output_index: Option<u32>,
    #[serde(borrow)]
    ledger_outpoint: Option<Outpoint<'a>>,
    winner_outpoint: Option<&'a str>,
}

fn hash32(value: &str) -> Result<[u8; 32]> {
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(value, &mut bytes)?;
    Ok(bytes)
}

impl Row<'_> {
    fn receipt(self, height: u64, payouts_only: bool) -> Result<Option<RpcOutput>> {
        ensure!(
            self.lottery || self.lottery_context.is_none(),
            "unexpected payout context"
        );
        if self.lottery != payouts_only {
            return Ok(None);
        }
        let derivation = if self.lottery {
            let Some(wire) = self.lottery_context else {
                // Legacy payouts alias a winning output and cannot be spent independently.
                ensure!(
                    self.winner_outpoint.is_none() && self.crypto_output_index.is_none(),
                    "missing V2 lottery context"
                );
                return Ok(None);
            };
            let context = wire.derivation().context("invalid V2 lottery context")?;
            ensure!(
                !self.coinbase
                    && wire.height == height
                    && wire.ordinal.checked_add(1) == Some(self.output_index)
                    && self.crypto_output_index == Some(context.base_index),
                "payout position differs from its derivation context"
            );
            let id = self
                .ledger_outpoint
                .context("missing payout ledger outpoint")?;
            ensure!(
                id.tx_hash == self.tx_hash && id.output_index == self.output_index,
                "payout outpoint mismatch"
            );
            base_target(&hash32(self.target_key)?, &context)
                .map_err(|_| anyhow::anyhow!("invalid payout target"))?;
            OutputDerivation::LotteryV2 { context }
        } else {
            let index =
                crypto_output_index(self.output_index, self.coinbase, self.crypto_output_index)
                    .context("inconsistent ordinary or coinbase derivation index")?;
            OutputDerivation::Direct { index }
        };
        hash32(self.tx_hash)?;
        hash32(self.public_key)?;
        hash32(self.target_key)?;
        if let Some(ciphertext) = self.kem_ciphertext {
            ensure!(
                ciphertext.len() == 2 * bth_transaction_clsag::lottery_v2::KEM_BYTES
                    && ciphertext.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid ML-KEM ciphertext"
            );
        }
        let raw = hex::decode(self.amount_commitment)?;
        let bytes: [u8; 8] = raw
            .try_into()
            .ok()
            .context("invalid transparent output amount")?;
        Ok(Some(RpcOutput {
            tx_hash: self.tx_hash.to_owned(),
            output_index: self.output_index,
            public_key: self.public_key.to_owned(),
            target_key: self.target_key.to_owned(),
            amount: u64::from_le_bytes(bytes),
            block_height: height,
            kem_ciphertext: self.kem_ciphertext.map(str::to_owned),
            derivation,
        }))
    }
}

pub(super) fn decode_page(
    blocks: &[Value],
    start: u64,
    end: u64,
    payouts_only: bool,
) -> Result<Vec<RpcOutput>> {
    ensure!(
        start <= end && (end - start).checked_add(1) == Some(u64::try_from(blocks.len())?),
        "chain_getOutputs did not return the requested block count"
    );
    let mut outputs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (expected, block) in (start..=end).zip(blocks) {
        ensure!(
            block["height"].as_u64() == Some(expected),
            "missing or unordered block at {expected}"
        );
        let rows = block["outputs"].as_array().context("missing output list")?;
        for raw in rows {
            if let Some(receipt) = Row::deserialize(raw)?.receipt(expected, payouts_only)? {
                ensure!(
                    seen.insert((hash32(&receipt.tx_hash)?, receipt.output_index)),
                    "duplicate receipt identifier in confirmed block range"
                );
                outputs.push(receipt);
            }
        }
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
    use serde_json::json;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../botho/tests/fixtures/rpc-lottery-rows.json"
        ))
        .unwrap()
    }

    fn payout() -> Value {
        let mut row = fixture()["v2"].clone();
        // The RPC golden fixes the envelope with placeholder points and ciphertext.
        let mut scalar = [0; 32];
        scalar[0] = 9;
        let key = RistrettoPublic::from(&RistrettoPrivate::try_from(scalar.as_slice()).unwrap());
        row["targetKey"] = json!(hex::encode(key.to_bytes()));
        row["kemCiphertext"] = Value::Null;
        row
    }

    #[test]
    fn reports_the_award_identity_and_uses_its_original_index_for_scanning() {
        let row = payout();
        let page = [json!({"height":3,"outputs":[fixture()["v1"],row]})];
        assert!(decode_page(&page, 3, 3, false).unwrap().is_empty());
        let receipts = decode_page(&page, 3, 3, true).unwrap();
        assert_eq!(receipts.len(), 1);
        let record = &receipts[0];
        assert_eq!(record.output_index, 1);
        assert_eq!(record.tx_hash, row["txHash"].as_str().unwrap());
        assert_eq!(record.amount, 77);
        assert_eq!(record.target_key, row["targetKey"].as_str().unwrap());
        let OutputDerivation::LotteryV2 { context } = &record.derivation else {
            panic!("expected a V2 award");
        };
        assert_eq!(context.base_index, 2);
        let base = base_target(&hash32(&record.target_key).unwrap(), context).unwrap();
        assert_ne!(hex::encode(base), record.target_key);
    }

    #[test]
    fn hybrid_mining_reward_uses_index_zero_and_retains_the_rpc_receipt_id() {
        use botho_exchange_scanner::ExchangeScanner;
        use bth_account_keys::AccountKey;
        use bth_crypto_pq::MlKem768KeyPair;
        use bth_transaction_clsag::TxOutput;
        use rand_core::SeedableRng;

        let account = AccountKey::random(&mut rand::rngs::StdRng::seed_from_u64(42));
        let kem = MlKem768KeyPair::from_seed(&[0x14; 32]);
        let reward = TxOutput::new_hybrid(
            5000,
            &account.subaddress(3),
            kem.public_key(),
            0,
            None,
            Default::default(),
        );
        let scanner = ExchangeScanner::new(
            *account.view_private_key(),
            RistrettoPublic::from(account.spend_private_key()),
            0,
            3,
        )
        .unwrap()
        .with_kem_keypair(kem);
        let mut row = json!({
            "coinbase": true, "txHash": hex::encode([7; 32]), "outputIndex": u32::MAX,
            "targetKey": hex::encode(reward.target_key), "publicKey": hex::encode(reward.public_key),
            "kemCiphertext": hex::encode(reward.kem_ciphertext.unwrap()), "amountCommitment": hex::encode(5000u64.to_le_bytes()),
        });
        for explicit in [None, Some(0)] {
            if let Some(index) = explicit {
                row["cryptoOutputIndex"] = json!(index);
            }
            let blocks = [json!({"height": 3, "outputs": [row]})];
            let outputs = decode_page(&blocks, 3, 3, false).unwrap();
            let deposits = scanner.scan_outputs(&outputs, 12);
            assert_eq!(deposits.len(), 1);
            let deposit = &deposits[0];
            assert_eq!(
                deposit.deposit_id(),
                format!("{}:{}", hex::encode([7; 32]), u32::MAX)
            );
            assert_eq!(
                (
                    deposit.amount,
                    deposit.subaddress_index,
                    deposit.confirmations
                ),
                (5000, 3, 10)
            );
            assert!(!deposit.lottery_payout);
            assert!(decode_page(&blocks, 3, 3, true).unwrap().is_empty());
        }
        let repeated = [json!({"height": 3, "outputs": [row, row]})];
        assert!(decode_page(&repeated, 3, 3, false).is_err());
        row["cryptoOutputIndex"] = json!(9);
        assert!(decode_page(&[json!({"height": 3, "outputs": [row]})], 3, 3, false).is_err());
    }

    #[test]
    fn a_watch_key_tracks_a_hybrid_award_that_wins_again() {
        use botho_exchange_scanner::ExchangeScanner;
        use bth_account_keys::AccountKey;
        use bth_crypto_pq::MlKem768KeyPair;
        use bth_transaction_clsag::{
            lottery_v2::{self, Context, Domain, Outpoint, Source},
            TxOutput,
        };
        use rand_core::SeedableRng;

        let account = AccountKey::random(&mut rand::rngs::StdRng::seed_from_u64(23));
        let kem = MlKem768KeyPair::from_seed(&[0x21; 32]);
        let payment = TxOutput::new_hybrid(
            1000,
            &account.subaddress(7),
            kem.public_key(),
            11,
            None,
            Default::default(),
        );
        let watcher = ExchangeScanner::new(
            *account.view_private_key(),
            RistrettoPublic::from(account.spend_private_key()),
            0,
            10,
        )
        .unwrap()
        .with_kem_keypair(kem);
        let mut winner = Source {
            outpoint: Outpoint {
                hash: [4; 32],
                index: 11,
            },
            target: payment.target_key,
            context: Context {
                base_index: 11,
                tweak: [0; 32],
            },
        };
        for h in [100, 101] {
            let domain = Domain {
                genesis: [1; 32],
                parent: [2; 32],
                height: h,
                ordinary_root: [3; 32],
                manifest: [4; 32],
                ordinal: 2,
                amount: 77,
            };
            let next = lottery_v2::derive(&winner, &domain).unwrap();
            let id = Outpoint {
                hash: [h as u8; 32],
                index: 3,
            };
            let row = json!({"txHash":hex::encode(id.hash),"outputIndex":id.index,
                "ledgerOutpoint":{"txHash":hex::encode(id.hash),"outputIndex":id.index},
                "targetKey":hex::encode(next.target),"publicKey":hex::encode(payment.public_key),
                "amountCommitment":hex::encode(77u64.to_le_bytes()),"lottery":true,
                "kemCiphertext":hex::encode(payment.kem_ciphertext.as_ref().unwrap()),
                "cryptoOutputIndex":11,"winnerOutpoint":format!("{}:{}",hex::encode(winner.outpoint.hash),winner.outpoint.index),
                "lotteryContext":{"version":2,"baseIndex":11,"tweak":hex::encode(next.context.tweak),
                                  "height":h,"ordinal":2}});
            let page = [json!({"height":h,"outputs":[row]})];
            let rows = decode_page(&page, h, h, true).unwrap();
            let receipts = watcher.scan_outputs(&rows, h + 2);
            let [receipt] = receipts.as_slice() else {
                panic!("expected one owned payout")
            };
            assert!(receipt.lottery_payout);
            assert_eq!(receipt.subaddress_index, 7);
            assert_eq!(receipt.output_index, 3);
            assert_eq!(receipt.amount, 77);
            assert_eq!(receipt.confirmations, 3);
            assert_eq!(receipt.target_key, hex::encode(next.target));
            winner = Source {
                outpoint: id,
                target: next.target,
                context: next.context,
            };
        }
    }

    #[test]
    fn incomplete_or_inconsistent_payout_pages_cannot_advance_progress() {
        let row = payout();
        let page = [json!({"height":3,"outputs":[row]})];
        assert!(decode_page(&page, 2, 3, true).is_err());
        assert!(decode_page(&page, 2, 2, true).is_err());
        for (path, value) in [
            ("/lotteryContext/height", json!(4)),
            ("/lotteryContext/version", json!(1)),
            ("/lotteryContext/ordinal", json!(1)),
            ("/cryptoOutputIndex", json!(1)),
            ("/ledgerOutpoint/outputIndex", json!(2)),
            ("/lotteryContext", Value::Null),
        ] {
            let mut changed = row.clone();
            *changed.pointer_mut(path).unwrap() = value;
            let page = [json!({"height":3,"outputs":[changed]})];
            assert!(decode_page(&page, 3, 3, true).is_err(), "{path}");
        }
    }
}
