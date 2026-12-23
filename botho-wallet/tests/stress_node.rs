//! Offline signer against the production loopback RPC, mempool and ledger.
//! Fixture PoW is trivial; public consensus/network performance is not
//! asserted.
#![cfg(all(unix, feature = "pq"))]
use botho::{
    block::{Block, BlockHeader, BlockLotterySummary, MintingTx},
    consensus::{BlockBuilder, ConsensusConfig, LotteryFeeConfig},
    ledger::Ledger,
    mempool::Mempool,
    rpc::{RpcState, WsBroadcaster},
    transaction::PICOCREDITS_PER_CREDIT,
};
use botho_wallet::stress::{execute, Request};
use bth_account_keys::PublicAddress;
use bth_transaction_types::constants::Network;
use serde_json::{json, Value};
use std::{
    os::unix::fs::PermissionsExt,
    sync::Arc,
    time::{Duration, SystemTime},
};
/// One JSON-RPC call; `chain_getOutputs` is paged across the node's
/// 1000-block per-call cap (#1656) the way the stress controller and wallets
/// do, so `[0, height]` fetches stay complete on long fixture chains.
async fn rpc(url: &str, method: &str, params: Value) -> Value {
    if method != "chain_getOutputs" {
        return rpc_once(url, method, params).await;
    }
    let end = params["end_height"].as_u64().unwrap();
    let mut next = params["start_height"].as_u64().unwrap();
    let mut blocks = Vec::new();
    while next <= end {
        let page = rpc_once(
            url,
            method,
            json!({"start_height": next, "end_height": end}),
        )
        .await;
        let page = page.as_array().unwrap().clone();
        let Some(last) = page.last().map(|b| b["height"].as_u64().unwrap()) else {
            break;
        };
        assert!(
            last >= next,
            "chain_getOutputs page from {next} ended at {last}"
        );
        blocks.extend(page);
        next = last + 1;
    }
    Value::Array(blocks)
}

async fn rpc_once(url: &str, method: &str, params: Value) -> Value {
    let body: Value = reqwest::Client::new()
        .post(url)
        .json(&json!({"jsonrpc":"2.0",
        "id":1,"method":method,"params":params}))
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap_or_else(|error| panic!("{method}: {error}"))
        .json()
        .await
        .unwrap();
    assert!(body.get("error").is_none(), "{method}: {body}");
    body["result"].clone()
}
fn adapter(value: Value) -> Value {
    execute(serde_json::from_value::<Request>(value).unwrap()).unwrap()
}

/// JSON-RPC call that returns the error object instead of panicking.
async fn rpc_result(url: &str, method: &str, params: Value) -> Result<Value, Value> {
    let body: Value = reqwest::Client::new()
        .post(url)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    match body.get("error") {
        Some(error) => Err(error.clone()),
        None => Ok(body["result"].clone()),
    }
}

/// What [`prepare_priced`] did.
struct Priced {
    /// The settled adapter response (its `artifact` is the settled draft).
    prepared: Value,
    /// Underpaying drafts the node rejected before the fee settled.
    rejected: usize,
}

/// Sign with the offline adapter, quote each draft with RPC `estimateFee`
/// (`tx_hex`), and re-sign at the quoted `resignFee` until the fee settles,
/// as the stress controller does (#2001). Each underpaying draft is first
/// submitted and must be refused as `Fee too low`, so a pass proves both
/// sides: the estimated fee is accepted, an underpaid spend is not.
/// `sign(request)` runs the adapter (callers add their own retries).
async fn prepare_priced(url: &str, request: Value, mut sign: impl FnMut(Value) -> Value) -> Priced {
    let base = std::path::PathBuf::from(request["artifact"].as_str().unwrap());
    let height = request["height"].as_u64().unwrap();
    let parent = rpc_once(url, "getBlockByHeight", json!({"height":height})).await;
    let mut min_fee = 0u64;
    let mut rejected = 0;
    for pass in 0..botho_wallet::fee_estimation::MAX_FEE_PASSES {
        let mut request = request.clone();
        let artifact = base.with_extension(format!("pass{pass}.bin"));
        request["artifact"] = json!(artifact);
        if min_fee > 0 {
            request["min_fee"] = json!(min_fee);
        }
        let prepared = sign(request);
        let tx_hex = hex::encode(std::fs::read(&artifact).unwrap());
        let quote = rpc_once(url, "estimateFee", json!({"tx_hex": tx_hex})).await;
        assert_eq!(quote["pricingContext"]["height"], height);
        assert_eq!(quote["pricingContext"]["blockHash"], parent["hash"]);
        assert_eq!(quote["inclusionHeight"], height + 1);
        let fee = prepared["fee"].as_u64().unwrap();
        assert_eq!(quote["txFee"].as_u64(), Some(fee));
        assert!(quote["minimumFee"].as_u64().unwrap() >= bth_transaction_clsag::MIN_TX_FEE);
        assert!(
            quote["relayFeeFloor"].as_u64() >= quote["consensusFeeFloor"].as_u64(),
            "{quote}"
        );
        let quote: botho_wallet::fee_estimation::DraftFeeQuote =
            serde_json::from_value(quote).unwrap();
        match botho_wallet::fee_estimation::next_fee_pass(fee, &quote) {
            None => return Priced { prepared, rejected },
            Some(next) => {
                if fee < quote.minimum_fee {
                    let error = rpc_result(url, "tx_submit", json!({"tx_hex": tx_hex}))
                        .await
                        .expect_err("an underpaying draft must be refused");
                    assert!(
                        error["message"].as_str().unwrap().contains("Fee too low"),
                        "{error}"
                    );
                    rejected += 1;
                }
                min_fee = next;
            }
        }
    }
    panic!(
        "fee did not settle after {} passes",
        botho_wallet::fee_estimation::MAX_FEE_PASSES
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receive_prepare_submit_restore_and_respend() {
    // The real 720-block lottery maturity fixture needs headroom on CI runners.
    tokio::time::timeout(Duration::from_secs(480),async {
        let dir=tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let a=dir.path().join("a.mnemonic"); let b=dir.path().join("b.mnemonic");
        let address_a=adapter(json!({"operation":"generate","wallet":a}))["address"].clone();
        let address_b=adapter(json!({"operation":"generate","wallet":b}))["address"].clone();
        let faucet_keys=botho_wallet::WalletKeys::generate().unwrap();
        let faucet_wallet=botho::wallet::Wallet::from_mnemonic(faucet_keys.mnemonic_phrase()).unwrap();
        let sink=botho_wallet::WalletKeys::generate().unwrap();
        let ledger=Ledger::open(&dir.path().join("ledger")).unwrap();
        ledger.set_difficulty(TRIVIAL_DIFFICULTY).unwrap();
        let state=Arc::new(RpcState::new(ledger,Mempool::new(),Network::Testnet,None,None,
            vec!["*".to_owned()],Arc::new(WsBroadcaster::new(100))).with_faucet(
                botho::rpc::FaucetState::new(botho::config::FaucetConfig {enabled:true,
                    amount:1_000_000_000_000, ..Default::default()}),faucet_wallet));
        // Use the production 720-block lottery maturity threshold. The first
        // 21 sink coinbases are eligible when the grant is mined at height
        // 741, while the faucet's height-100 coinbase is still outside the
        // draw, so the grant block carries real V2 (independently keyed)
        // payouts (#1450 shape, restored by P3 #1640). Neither payment wallet
        // has an old output, so lottery receipts cannot change the transfer
        // accounting below.
        assert_eq!(LotteryFeeConfig::default().draw_config.min_utxo_age, 720,
            "run this fixture without a lottery-age environment override");
        for height in 1..=FUNDING_HEIGHT {
            let address=if height==100 {faucet_keys.public_address()} else {sink.public_address()};
            mine_block(&state,&address,vec![]);
        }
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap(); drop(listener);
        let server_state=state.clone();
        let server=tokio::spawn(async move {botho::rpc::start_rpc_server(addr,server_state).await.unwrap()});
        let url=format!("http://{addr}/rpc");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let grant=rpc(&url,"faucet_request",json!({"address":address_a})).await;
        let grant_hash: [u8;32]=hex::decode(grant["txHash"].as_str().unwrap()).unwrap().try_into().unwrap();
        let grant_tx=state.mempool.read().unwrap().get(&grant_hash).unwrap().clone();
        mine_block(&state,&sink.public_address(),vec![grant_tx]);
        assert_eq!(!state.ledger.read().unwrap().get_tip().unwrap().lottery_outputs.is_empty(),
            LOTTERY_REACHED,
            "funding block lottery payouts must match the fixture's lottery-reaching mode");
        state.mempool.write().unwrap().remove_tx(&grant_hash);
        for _ in 0..SPEND_AGE_BLOCKS {mine_block(&state,&sink.public_address(),vec![]);}
        let mut fees=0u64;
        for (round,sender,recipient) in [(0,&a,&address_b),(1,&b,&address_a)] {
            let height=state.ledger.read().unwrap().get_chain_state().unwrap().height;
            let blocks=rpc(&url,"chain_getOutputs",json!({"start_height":0,"end_height":height})).await;
            let scan=adapter(json!({"operation":"scan","wallet":sender,"blocks":blocks}));
            let owned=scan["owned"].as_array().unwrap(); assert!(!owned.is_empty());
            if round == 0 {
                // Synthetic owned alias: a payout needs its V2 derivation
                // context (#1286) to be spendable, and this RPC output shape
                // does not carry one, so do not pretend it is independently
                // scannable. Retain the real grant's recovery context to
                // exercise the offline signer's explicit boundary.
                let mut aliased_blocks = blocks.clone();
                let original = blocks.as_array().unwrap().iter()
                    .flat_map(|block| block["outputs"].as_array().unwrap())
                    .find(|out| out["txHash"] == hex::encode(grant_hash) && out["outputIndex"] == 0)
                    .unwrap();
                let mut alias = original.clone();
                alias["lottery"] = json!(true);
                alias["txHash"] = json!("aa".repeat(32));
                aliased_blocks.as_array_mut().unwrap().last_mut().unwrap()["outputs"]
                    .as_array_mut().unwrap().push(alias);
                let alias_scan = adapter(json!({"operation":"scan","wallet":sender,"blocks":aliased_blocks}));
                let payout = alias_scan["owned"].as_array().unwrap().iter()
                    .find(|output| output["utxo"]["lottery"] == true).expect("synthetic owned alias retained");
                let rejected = dir.path().join("unsupported-payout.bin");
                let request = serde_json::from_value(json!({"operation":"prepare","wallet":sender,
                    "blocks":aliased_blocks,"height":height,"selected":[payout["id"]],"spent":[],"reserved":[],
                    "recipient":recipient,"allowed_recipients":[address_a,address_b],
                    "amount":10_000_000_000u64,"base_rate":1,"artifact":rejected})).unwrap();
                assert!(botho_wallet::stress::execute(request).unwrap_err().to_string().contains("not canonical"));
                assert!(!rejected.exists());
            }
            if round == 0 {
                use botho_wallet::{decoy_selection::age_similarity_band, ring_builder::prepare_rpc_decoy_pool, rpc_pool::BlockOutputs};
                let real_age = height - owned[0]["utxo"]["created_at"].as_u64().unwrap();
                let (min_age, max_age) = age_similarity_band(real_age);
                let window: Vec<BlockOutputs> = serde_json::from_value::<Vec<BlockOutputs>>(blocks.clone()).unwrap()
                    .into_iter().filter(|block| (min_age..=max_age).contains(&(height-block.height))).collect();
                if LOTTERY_REACHED {
                    assert!(window.iter().flat_map(|b| &b.outputs).any(|out| out.lottery),
                        "RPC must preserve real payout discriminator inside the input age window");
                }
                let pool = prepare_rpc_decoy_pool(&window, &[]);
                assert!(pool.len() >= bth_transaction_clsag::MIN_RING_SIZE);
                let ledger = state.ledger.read().unwrap();
                for member in pool {
                    let canonical = ledger.get_utxo_by_target_key(&member.target_key).unwrap().unwrap();
                    assert_eq!(member, bth_transaction_clsag::RingMember::from_output(&canonical.output),
                        "RPC decoys must match canonical ledger output after payout creation");
                }
            }
            let images:Vec<_>=owned.iter().map(|u|u["key_image"].clone()).collect();
            let spent=rpc(&url,"chain_areKeyImagesSpent",json!({"keyImages":images})).await;
            let restored=dir.path().join(format!("restore-{round}.mnemonic"));
            std::fs::copy(sender,&restored).unwrap();
            let check=adapter(json!({"operation":"restore_check","wallet":restored,
                "blocks":blocks,"expected_address":scan["address"]}));
            assert_eq!(check,scan);
            let artifact=dir.path().join(format!("payment-{round}.bin"));
            let prepared=prepare_priced(&url,json!({"operation":"prepare","wallet":restored,"blocks":blocks,
                "height":height,"selected":[owned[0]["id"]],"spent":spent,"reserved":[],
                "recipient":recipient,"allowed_recipients":[address_a,address_b],
                "amount":if round==0 {30_000_000_000u64} else {10_000_000_000u64},"base_rate":1,"artifact":artifact}),
                adapter).await.prepared;
            let artifact=prepared["artifact"].as_str().unwrap().to_owned();
            let bytes=std::fs::read(&artifact).unwrap();
            let inspected=adapter(json!({"operation":"inspect","artifact":artifact}));
            assert_eq!(inspected["hash"],prepared["hash"]);
            let tx:botho::transaction::Transaction=bincode::deserialize(&bytes).unwrap();
            // Preparing has not submitted anything.
            let before=rpc(&url,"getTransactionStatus",json!({"hash":prepared["hash"]})).await;
            assert_eq!(before["status"],"unknown");
            let submitted=rpc(&url,"tx_submit",json!({"tx_hex":hex::encode(bytes)})).await;
            assert_eq!(submitted["txHash"],prepared["hash"]);
            fees+=prepared["fee"].as_u64().unwrap();
            mine_block(&state,&sink.public_address(),vec![tx.clone()]);
            state.mempool.write().unwrap().remove_tx(&tx.hash());
            let receipt=rpc(&url,"getTransactionStatus",json!({"hash":prepared["hash"]})).await;
            assert_eq!(receipt["confirmed"],true);
            let spent_after=rpc(&url,"chain_areKeyImagesSpent",json!({"keyImages":prepared["key_images"]})).await;
            assert!(spent_after.as_array().unwrap().iter().all(|s|s["spent"]==true));
            let new_height=state.ledger.read().unwrap().get_chain_state().unwrap().height;
            let all=rpc(&url,"chain_getOutputs",json!({"start_height":0,"end_height":new_height})).await;
            let last=rpc(&url,"chain_getOutputs",json!({"start_height":height+1,"end_height":new_height})).await;
            let mut balance=0u64;
            for wallet in [&a,&b] {
                let full=adapter(json!({"operation":"scan","wallet":wallet,"blocks":all}));
                let previous=adapter(json!({"operation":"scan","wallet":wallet,"blocks":blocks}));
                let incremental=adapter(json!({"operation":"scan","wallet":wallet,"blocks":last}));
                let mut merged=previous["owned"].as_array().unwrap().clone();
                merged.extend(incremental["owned"].as_array().unwrap().clone());
                assert_eq!(json!(merged),full["owned"]);
                let all_images:Vec<_>=merged.iter().map(|u|u["key_image"].clone()).collect();
                let spent=rpc(&url,"chain_areKeyImagesSpent",json!({"keyImages":all_images})).await;
                for (o,s) in merged.iter().zip(spent.as_array().unwrap()) {
                    if s["spent"]==false {balance+=o["utxo"]["amount"].as_u64().unwrap();}
                }
            }
            // Coinbase reward after lottery diversion is read from the scanner.
            let initial=adapter(json!({"operation":"scan","wallet":a,"blocks":blocks}));
            let opening=initial["owned"][0]["utxo"]["amount"].as_u64().unwrap();
            assert_eq!(balance+fees,opening,"exact accounting after round {round}");
            if round==0 {for _ in 0..SPEND_AGE_BLOCKS {mine_block(&state,&sink.public_address(),vec![]);}}
        }
        server.abort();
    }).await.expect("fixture exceeded eight minute deadline");
}
/// Where the V2 payout rows' derivation context comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextSource {
    /// `chain_getOutputs` serves `lotteryContext`/`winnerOutpoint` itself
    /// (#1286 P4, #1641).
    Rpc,
    /// The test reads each payout's committed context from the node's own
    /// ledger and checks it against the served row in the frozen #1641
    /// shape: since P4 the row carries the fields, so this asserts that they
    /// equal the ledger's (and attaches any missing one).
    #[cfg_attr(not(feature = "test-fixtures"), allow(dead_code))]
    Ledger,
}

/// #1642 (P5) end-to-end, on real V2 blocks from the production producer
/// (P3, #1640): the signer's wallet wins a V2 lottery payout on a local node,
/// discovers it under a key image distinct from the winning source's,
/// prepares a spend the ledger accepts, and then spends the source too.
///
/// The payout's context is cross-checked against the ledger
/// (`ContextSource::Ledger`): every field `chain_getOutputs` serves (P4,
/// #1641) must equal the committed one. Needs `--features test-fixtures` for
/// the ledger read. Kept separate
/// from `receive_prepare_submit_restore_and_respend`, so the two do not
/// duplicate each other.
#[cfg(feature = "test-fixtures")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_payout_win_discover_spend_and_source_still_spendable() {
    v2_payout_round_trip(ContextSource::Ledger).await;
}

/// The same round trip with contexts served by the node's RPC alone
/// (#1286 P4, #1641): `chain_getOutputs` payout rows carry
/// `lotteryContext`/`winnerOutpoint`/`cryptoOutputIndex`, so the wallet needs
/// no ledger access. Runs without `test-fixtures`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_payout_round_trip_from_rpc_contexts_alone() {
    v2_payout_round_trip(ContextSource::Rpc).await;
}

/// Attach each V2 payout row's committed derivation context (read from the
/// ledger) in the frozen #1641 wire shape. If a row already carries it (P4),
/// the served fields must equal the ledger's.
#[cfg(feature = "test-fixtures")]
fn attach_ledger_contexts(ledger: &Ledger, blocks: &mut Value) {
    for block in blocks.as_array_mut().unwrap() {
        let height = block["height"].as_u64().unwrap();
        let mut sealed = None;
        for row in block["outputs"].as_array_mut().unwrap() {
            if row["lottery"] != true {
                continue;
            }
            let sealed = sealed.get_or_insert_with(|| ledger.get_block(height).unwrap());
            let tx_hash: [u8; 32] = hex::decode(row["ledgerOutpoint"]["txHash"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            let index = row["ledgerOutpoint"]["outputIndex"].as_u64().unwrap() as u32;
            assert_eq!(
                tx_hash,
                sealed.hash(),
                "payout ids live under the block hash"
            );
            let ordinal = index - 1;
            let (_, context) = ledger
                .fixture_derivation_context(&botho::transaction::UtxoId::new(tx_hash, index))
                .unwrap();
            assert_ne!(
                context.tweak, [0; 32],
                "a V2 payout carries a nonzero tweak"
            );
            let award = &sealed.lottery_outputs[ordinal as usize];
            assert_eq!(hex::encode(award.target_key), row["targetKey"]);
            let expected = [
                (
                    "lotteryContext",
                    json!({"version":2,"baseIndex":context.base_index,
                        "tweak":hex::encode(context.tweak),"ordinal":ordinal,"height":height}),
                ),
                (
                    "winnerOutpoint",
                    json!(format!(
                        "{}:{}",
                        hex::encode(award.winner_tx_hash),
                        award.winner_output_index
                    )),
                ),
                ("cryptoOutputIndex", json!(context.base_index)),
            ];
            for (field, value) in expected {
                match row.get(field) {
                    Some(served) => assert_eq!(served, &value, "served {field} != ledger"),
                    None => row[field] = value,
                }
            }
        }
    }
}

async fn v2_payout_round_trip(source: ContextSource) {
    tokio::time::timeout(Duration::from_secs(900), async {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let a = dir.path().join("a.mnemonic");
        let b = dir.path().join("b.mnemonic");
        adapter(json!({"operation":"generate","wallet":a}));
        let address_b = adapter(json!({"operation":"generate","wallet":b}))["address"].clone();
        let phrase = std::fs::read_to_string(&a).unwrap();
        let winner = botho_wallet::WalletKeys::from_mnemonic(phrase.trim()).unwrap();
        let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
        ledger.set_difficulty(TRIVIAL_DIFFICULTY).unwrap();
        assert_eq!(
            LotteryFeeConfig::default().draw_config.min_utxo_age,
            720,
            "run this fixture without a lottery-age environment override"
        );
        let state = Arc::new(RpcState::new(
            ledger,
            Mempool::new(),
            Network::Testnet,
            None,
            None,
            vec!["*".to_owned()],
            Arc::new(WsBroadcaster::new(100)),
        ));
        // Wallet A mints every block, so every lottery candidate (and so
        // every winner) is A's.
        for _ in 1..=FUNDING_HEIGHT {
            mine_block(&state, &winner.public_address(), vec![]);
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let server_state = state.clone();
        let server = tokio::spawn(async move {
            botho::rpc::start_rpc_server(addr, server_state)
                .await
                .unwrap()
        });
        let url = format!("http://{addr}/rpc");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let height = || {
            state
                .ledger
                .read()
                .unwrap()
                .get_chain_state()
                .unwrap()
                .height
        };
        let outputs = |end: u64| {
            let (url, state) = (url.clone(), state.clone());
            async move {
                #[allow(unused_mut)]
                let mut blocks = rpc(
                    &url,
                    "chain_getOutputs",
                    json!({"start_height":0,"end_height":end}),
                )
                .await;
                if source == ContextSource::Ledger {
                    #[cfg(feature = "test-fixtures")]
                    attach_ledger_contexts(&state.ledger.read().unwrap(), &mut blocks);
                    #[cfg(not(feature = "test-fixtures"))]
                    unreachable!("ContextSource::Ledger needs --features test-fixtures");
                }
                let _ = &state;
                blocks
            }
        };
        let target_hex = |owned: &Value| {
            hex::encode(
                owned["utxo"]["target_key"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b.as_u64().unwrap() as u8)
                    .collect::<Vec<_>>(),
            )
        };

        // Prepare (trying the highest fee rate the program bound allows when
        // `max_fee`), submit, mine and confirm one spend of `owned`.
        let spend = |owned: Value,
                     blocks: Value,
                     amount: u64,
                     max_fee: bool,
                     label: &'static str| {
            let url = url.clone();
            let state = state.clone();
            let (a, address_b, dir, winner) = (
                a.clone(),
                address_b.clone(),
                dir.path().to_owned(),
                winner.public_address(),
            );
            async move {
                let height = state
                    .ledger
                    .read()
                    .unwrap()
                    .get_chain_state()
                    .unwrap()
                    .height;
                let spent = rpc(
                    &url,
                    "chain_areKeyImagesSpent",
                    json!({"keyImages":[owned["key_image"]]}),
                )
                .await;
                let artifact = dir.join(format!("{label}.bin"));
                let mut rate = if max_fee { 1u64 << 40 } else { 1 };
                // The random-offset age window (#1692) is redrawn per prepare.
                // An input near the chain's genesis edge (the oldest coinbase,
                // a genesis-era lottery source) can draw a window that runs
                // past genesis and holds fewer than 19 outputs; the CLI has no
                // nearest-age fill, so a redraw is how it recovers.
                let mut redraws = 0;
                let request = json!({"operation":"prepare","wallet":a,"blocks":blocks,
                    "height":height,"selected":[owned["id"]],"spent":spent,"reserved":[],
                    "recipient":address_b,"allowed_recipients":[address_b],"amount":amount,
                    "base_rate":rate,"fee_multiplier":if max_fee {4} else {1},
                    "artifact":artifact});
                // Priced against the node's 10.0.0 floor (#2001): sign, quote
                // the draft, re-sign at the quote.
                let priced = prepare_priced(&url, request, |mut request| loop {
                    request["base_rate"] = json!(rate);
                    match execute(serde_json::from_value::<Request>(request.clone()).unwrap()) {
                        Ok(prepared) => break prepared,
                        Err(error) if rate > 1 && error.to_string().contains("bound") => rate /= 2,
                        Err(error)
                            if redraws < 32
                                && error.to_string().contains("Not enough age-similar decoy") =>
                        {
                            redraws += 1
                        }
                        Err(error) => panic!("{label} prepare: {error:#}"),
                    }
                })
                .await;
                let mut prepared = priced.prepared;
                prepared["rejected_underpaid"] = json!(priced.rejected);
                let bytes = std::fs::read(prepared["artifact"].as_str().unwrap()).unwrap();
                let tx: botho::transaction::Transaction = bincode::deserialize(&bytes).unwrap();
                let submitted = rpc(&url, "tx_submit", json!({"tx_hex":hex::encode(bytes)})).await;
                assert_eq!(submitted["txHash"], prepared["hash"]);
                mine_block(&state, &winner, vec![tx.clone()]);
                state.mempool.write().unwrap().remove_tx(&tx.hash());
                let receipt = rpc(
                    &url,
                    "getTransactionStatus",
                    json!({"hash":prepared["hash"]}),
                )
                .await;
                assert_eq!(
                    receipt["confirmed"], true,
                    "the ledger accepts the {label} spend"
                );
                prepared
            }
        };

        // Fund the lottery pool: a near-maximum-fee spend of A's oldest
        // coinbase is mined into the first block that can draw payouts.
        let blocks = outputs(height()).await;
        let scan = adapter(json!({"operation":"scan","wallet":a,"blocks":blocks}));
        let funding = scan["owned"][0].clone();
        let funding_target = target_hex(&funding);
        let funded = spend(funding, blocks, 10_000_000_000, true, "funding").await;
        assert!(
            funded["fee"].as_u64().unwrap() > 1_000_000_000,
            "pool funding fee: {funded}"
        );
        // Age the payouts past the decoy floor with a full age-similar band:
        // at ±5% (#1692) a window holds 19 one-output blocks from age ~200;
        // 400 leaves margin.
        for _ in 0..400 {
            mine_block(&state, &winner.public_address(), vec![]);
        }

        // Discover: the largest V2 payout whose source A still holds.
        let blocks = outputs(height()).await;
        let rows: Vec<Value> = blocks
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|block| block["outputs"].as_array().unwrap().clone())
            .collect();
        let mut payouts: Vec<&Value> = rows.iter().filter(|row| row["lottery"] == true).collect();
        assert!(
            !payouts.is_empty(),
            "the funded chain must draw a lottery payout"
        );
        payouts.sort_by_key(|row| {
            std::cmp::Reverse(u64::from_le_bytes(
                hex::decode(row["amountCommitment"].as_str().unwrap())
                    .unwrap()
                    .try_into()
                    .unwrap(),
            ))
        });
        let source_of = |payout: &Value| -> Value {
            let winner_outpoint = payout["winnerOutpoint"].as_str().unwrap_or_else(|| {
                panic!("V2 payout rows carry winnerOutpoint (P4, #1641): {payout}")
            });
            rows.iter()
                .find(|row| {
                    format!(
                        "{}:{}",
                        row["ledgerOutpoint"]["txHash"].as_str().unwrap_or_default(),
                        row["ledgerOutpoint"]["outputIndex"]
                    ) == winner_outpoint
                })
                .expect("winner outpoint resolves to a served row")
                .clone()
        };
        let payout_row = payouts
            .into_iter()
            .find(|payout| source_of(payout)["targetKey"] != json!(funding_target))
            .expect("a payout won by an unspent source")
            .clone();
        let source_row = source_of(&payout_row);
        assert!(
            payout_row["lotteryContext"].is_object(),
            "V2 payout rows must carry lotteryContext (P4, #1641): {payout_row}"
        );
        assert_eq!(payout_row["lotteryContext"]["version"], 2);
        assert_eq!(
            payout_row["cryptoOutputIndex"],
            payout_row["lotteryContext"]["baseIndex"]
        );
        assert_ne!(source_row["targetKey"], payout_row["targetKey"]);
        let payout_amount = u64::from_le_bytes(
            hex::decode(payout_row["amountCommitment"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        );
        let fee_floor = bth_transaction_clsag::MIN_TX_FEE;
        assert!(
            payout_amount > 2 * fee_floor + 1_000_000,
            "payout {payout_amount} cannot fund its own spend fee"
        );

        let scan = adapter(json!({"operation":"scan","wallet":a,"blocks":blocks}));
        let owned = scan["owned"].as_array().unwrap();
        let by_target = |row: &Value| {
            owned
                .iter()
                .find(|o| json!(target_hex(o)) == row["targetKey"])
                .cloned()
        };
        let payout = by_target(&payout_row).expect("the signer discovers its payout");
        let source = by_target(&source_row).expect("the signer owns the winning source");
        assert!(payout["utxo"]["lottery_context"].is_object());
        assert_ne!(
            payout["key_image"], source["key_image"],
            "payout and source spend under distinct key images"
        );

        // Spend the payout on its own, then the source: both are accepted.
        let paid = spend(
            payout.clone(),
            blocks,
            payout_amount - 2 * fee_floor,
            false,
            "payout",
        )
        .await;
        assert_eq!(paid["key_images"], json!([payout["key_image"]]));
        let blocks = outputs(height()).await;
        let respent = spend(source.clone(), blocks.clone(), 10_000_000_000, false, "source").await;
        assert_eq!(respent["key_images"], json!([source["key_image"]]));
        // #1935: with complete history, the offline signer prices the Protocol
        // 10.0.0 class-exit and ring-floor terms locally (including
        // `FEE_HEADROOM_BLOCKS` inclusion headroom), so `respent` prices above
        // `MIN_TX_FEE` and settles on pass 0 without an underpaying draft.
        assert_eq!(paid["rejected_underpaid"], json!(0), "{paid}");
        assert_eq!(respent["rejected_underpaid"], json!(0), "{respent}");
        assert!(
            respent["fee"].as_u64().unwrap() > bth_transaction_clsag::MIN_TX_FEE,
            "full-history source spend must price the 10.0.0 exit charge on pass 0: {respent}"
        );

        // #2001: when the offline signer sees only a bounded/partial block
        // slice (`1..=20`, omitting block 741 where `funding`'s cluster grew to
        // ~96.55 BTH), its local pass-0 estimate underpays the node's ring
        // floor on `funding`; `prepare_priced` verifies the underpaying draft is
        // refused as `Fee too low` and re-signs at the node's `resignFee`.
        let blocks = outputs(height()).await;
        let sliced_blocks = Value::Array(
            blocks
                .as_array()
                .unwrap()
                .iter()
                .filter(|block| {
                    let h = block["height"].as_u64().unwrap();
                    (1..=20).contains(&h)
                })
                .cloned()
                .collect(),
        );
        let sliced_scan = adapter(json!({"operation":"scan","wallet":a,"blocks":sliced_blocks}));
        let sliced_input = sliced_scan["owned"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| {
                let key = target_hex(o);
                key != funding_target && json!(key) != source_row["targetKey"]
            })
            .expect("an unspent early coinbase in 2..=20")
            .clone();
        let repriced = spend(
            sliced_input.clone(),
            sliced_blocks,
            10_000_000_000,
            false,
            "sliced",
        )
        .await;
        eprintln!(
            "#2001/#1935 sliced spend fee {} after {} refused draft(s); full-history source fee {}",
            repriced["fee"], repriced["rejected_underpaid"], respent["fee"]
        );
        assert!(
            repriced["rejected_underpaid"].as_u64().unwrap() >= 1
                && repriced["fee"].as_u64().unwrap() > respent["fee"].as_u64().unwrap(),
            "partial-history draft must underpay `funding`'s 2-hop ring floor, be refused, and re-sign: {repriced}"
        );
        let spent = rpc(
            &url,
            "chain_areKeyImagesSpent",
            json!({"keyImages":[payout["key_image"], source["key_image"], sliced_input["key_image"]]}),
        )
        .await;
        assert!(spent.as_array().unwrap().iter().all(|s| s["spent"] == true));
        server.abort();
    })
    .await
    .expect("fixture exceeded fifteen minute deadline");
}

/// Whether the fixture chain reaches the first lottery-paying block. P2
/// (#1652) set this `false` while storage refused V1 payouts; P3 (#1640)
/// restores `true` now that the V2 producer/validator are live.
const LOTTERY_REACHED: bool = true;
/// Last pre-grant funding height: the grant block at 741 is the first one
/// whose draw has mature (720-block) candidates.
const FUNDING_HEIGHT: u64 = 740;
/// Blocks mined on top of a received output before it is spent. The fixture
/// chain carries one decoy-eligible output per block, and a ±5% random-offset
/// age window (#1692) spans `2 × floor(age / 20)` blocks, so it holds the 19
/// decoys a ring needs once the input is about 200 blocks old.
const SPEND_AGE_BLOCKS: u64 = 240;
const TEST_BLOCK_REWARD: u64 = 50 * PICOCREDITS_PER_CREDIT;
const TRIVIAL_DIFFICULTY: u64 = u64::MAX;
/// Create a minting transaction for testing with trivial PoW.
fn create_mock_minting_tx(
    height: u64,
    reward: u64,
    minter_address: &PublicAddress,
    prev_block_hash: [u8; 32],
) -> MintingTx {
    let timestamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let mut minting_tx = MintingTx::new(
        height,
        reward,
        minter_address,
        prev_block_hash,
        TRIVIAL_DIFFICULTY,
        timestamp,
    );

    for nonce in 0..100_000 {
        minting_tx.nonce = nonce;
        if minting_tx.verify_pow() {
            break;
        }
    }

    minting_tx
}

/// Seal the block's V2 body (lottery draw, independently keyed payouts,
/// summary, body root) with the production producer, mirroring
/// `commands/run.rs::apply_lottery_to_block`.
fn apply_lottery_to_block(block: Block, ledger: &Ledger) -> Block {
    // Protocol 7.0.0 (#1640): the production V2 producer (the ledger's
    // `seal_block`) draws, derives independently keyed payouts and sets the
    // body root. The one shared V2 mining path; no lottery-free fallback.
    BlockBuilder::apply_lottery(block, ledger).expect("seal V2 block body")
}

/// Mine a single block crediting `minter_address` and append it to the ledger.
fn mine_block(
    rpc: &RpcState,
    minter_address: &PublicAddress,
    transactions: Vec<botho::transaction::Transaction>,
) {
    let ledger = rpc.ledger.read().unwrap();
    let state = ledger.get_chain_state().expect("Failed to get chain state");
    let prev_block = ledger.get_tip().expect("Failed to get tip");
    let prev_hash = prev_block.hash();
    let height = state.height + 1;

    let mut minting_tx =
        create_mock_minting_tx(height, TEST_BLOCK_REWARD, minter_address, prev_hash);
    // Protocol 8.0.0 (#1848): strictly after the median time past. The
    // fixture chain mines ~750 blocks as fast as it can, so stamp an hour in
    // the past (at least MTP + 1) rather than `max(now, MTP + 1)`, which would
    // run ahead of the 60 s future bound. The timestamp is not in the PoW
    // preimage.
    minting_tx.timestamp = minting_tx
        .timestamp
        .saturating_sub(3_600)
        .max(state.next_min_timestamp());

    let block = Block {
        header: BlockHeader {
            version: 1,
            prev_block_hash: prev_hash,
            tx_root: Block::compute_tx_root(&transactions),
            timestamp: minting_tx.timestamp,
            height: minting_tx.block_height,
            difficulty: minting_tx.difficulty,
            nonce: minting_tx.nonce,
            minter_view_key: minting_tx.minter_view_key,
            minter_spend_key: minting_tx.minter_spend_key,
        },
        minting_tx,
        transactions,
        lottery_outputs: Vec::new(),
        lottery_summary: BlockLotterySummary::default(),
    };

    let block = apply_lottery_to_block(block, &ledger);
    ledger
        .add_block(&block)
        .expect("Failed to add funding block");
    drop(ledger);

    // The fixture mines blocks directly and uses fixed 20-second slots. Publish
    // each committed sample so the RPC can quote a draft at the current tip.
    let config = ConsensusConfig::fixed_timing(20);
    rpc.mempool.write().unwrap().record_committed_fee(
        &block.header,
        config.slot_duration.as_secs(),
        block.transactions.len(),
        config.max_txs_per_slot,
        config.is_at_min_block_time(config.slot_duration),
    );
}
