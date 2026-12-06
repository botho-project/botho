//! Local wallet JSON-RPC for the explicitly selected confidential ledger.
use super::*;
use crate::rpc::{JsonRpcRequest, JsonRpcResponse};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response,
};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use std::{convert::Infallible, sync::Arc};
use tokio::{net::TcpListener, sync::Semaphore};

pub async fn serve_receipts(
    ledger: ConfidentialLedger,
    listen: std::net::SocketAddr,
) -> Result<()> {
    ensure!(listen.ip().is_loopback(), "receipt RPC requires loopback");
    let listener = TcpListener::bind(listen).await?;
    println!(
        "{}",
        json!({"wallet_rpc":listener.local_addr()?.to_string()})
    );
    serve(listener, Arc::new(ledger), true).await
}

pub(super) async fn serve(
    listener: TcpListener,
    ledger: Arc<ConfidentialLedger>,
    receipts_only: bool,
) -> Result<()> {
    let connections = Arc::new(Semaphore::new(16));
    let workers = Arc::new(Semaphore::new(2));
    loop {
        let permit = Arc::clone(&connections).acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let ledger = Arc::clone(&ledger);
        let workers = Arc::clone(&workers);
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |req| {
                handle(
                    req,
                    Arc::clone(&ledger),
                    Arc::clone(&workers),
                    receipts_only,
                )
            });
            let connection = http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(Duration::from_secs(30), connection).await;
        });
    }
}
async fn handle(
    req: Request<Incoming>,
    ledger: Arc<ConfidentialLedger>,
    workers: Arc<Semaphore>,
    receipts_only: bool,
) -> std::result::Result<Response<Full<Bytes>>, Infallible> {
    let error = |message| JsonRpcResponse::error(Value::Null, -32600, message);
    // The endpoint accepts local wallet clients. Check Host as well as the
    // listener so a browser cannot submit through a rebound hostname.
    let local = req
        .headers()
        .get("host")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<hyper::http::uri::Authority>().ok())
        .is_some_and(|a| {
            matches!(a.host(), "localhost" | "127.0.0.1" | "[::1]")
                || a.host()
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
    let reply = if !local
        || req.headers().contains_key("origin")
        || req.method() != Method::POST
        || req.uri().path() != "/"
    {
        error("use a local wallet JSON-RPC POST")
    } else if let Ok(permit) = workers.try_acquire_owned() {
        match Limited::new(
            req.into_body(),
            2 * ConfidentialLedger::MAX_TRANSFER_BYTES + 4096,
        )
        .collect()
        .await
        {
            Ok(body) => match serde_json::from_slice::<JsonRpcRequest>(&body.to_bytes()) {
                Ok(r) if r.jsonrpc == "2.0" => {
                    let id = r.id.clone();
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        match dispatch(r, &ledger, receipts_only) {
                            Ok(result) => JsonRpcResponse::success(id.clone(), result),
                            Err(e) => JsonRpcResponse::error(id, -32000, &e.to_string()),
                        }
                    })
                    .await
                    .unwrap_or_else(|_| error("wallet RPC worker unavailable"))
                }
                _ => error("invalid JSON-RPC request"),
            },
            Err(_) => error("wallet request exceeds the body limit"),
        }
    } else {
        JsonRpcResponse::error(Value::Null, -32000, "wallet RPC busy")
    };
    Ok(Response::builder()
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&reply).expect("serializable RPC response"),
        )))
        .expect("static response headers"))
}
fn dispatch(request: JsonRpcRequest, l: &ConfidentialLedger, receipts_only: bool) -> Result<Value> {
    if receipts_only {
        ensure!(
            matches!(
                request.method.as_str(),
                "wallet_getDecisionProof" | "wallet_getDecisionPage"
            ),
            "receipt archive only serves decision proofs"
        );
    }
    match request.method.as_str() {
        "tx_submit" | "sendRawTransaction" => {
            let s = request
                .params
                .get("tx_hex")
                .and_then(Value::as_str)
                .context("missing tx_hex")?;
            ensure!(
                s.len() <= 2 * ConfidentialLedger::MAX_TRANSFER_BYTES,
                "oversized confidential transfer"
            );
            Ok(json!({"txHash":hex::encode(l.submit_transfer(hex::decode(s)?)?)}))
        }
        "wallet_submitAtParent" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Submit {
                parent: String,
                tx_hex: String,
                committee: Option<String>,
            }
            let args: Submit = serde_json::from_value(request.params)?;
            check_committee(l, args.committee.as_deref())?;
            ensure!(
                args.tx_hex.len() <= 2 * ConfidentialLedger::MAX_TRANSFER_BYTES,
                "oversized confidential transfer"
            );
            let mut parent = [0; 32];
            hex::decode_to_slice(&args.parent, &mut parent)?;
            Ok(
                match l.submit_for_parent(parent, hex::decode(args.tx_hex)?)? {
                    Some(id) => json!({"status":"accepted","txHash":hex::encode(id)}),
                    None => json!({"status":"parentChanged"}),
                },
            )
        }
        "wallet_getDecisionProof" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Query {
                committee: String,
                parent: String,
                parent_height: u64,
            }
            let q: Query = serde_json::from_value(request.params)?;
            check_committee(l, Some(&q.committee))?;
            let mut parent = [0; 32];
            hex::decode_to_slice(q.parent, &mut parent)?;
            Ok(serde_json::to_value(
                l.wallet_decision_proof(parent, q.parent_height)?,
            )?)
        }
        "wallet_getDecisionPage" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Page {
                committee: String,
                height: u64,
                offset: usize,
            }
            let q: Page = serde_json::from_value(request.params)?;
            check_committee(l, Some(&q.committee))?;
            Ok(Value::String(l.wallet_decision_page(q.height, q.offset)?))
        }
        "wallet_getInclusion" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Inclusion {
                tx_hash: String,
                parent: String,
                parent_height: u64,
                committee: Option<String>,
            }
            let q: Inclusion = serde_json::from_value(request.params)?;
            check_committee(l, q.committee.as_deref())?;
            let mut id = [0; 32];
            let mut parent = [0; 32];
            hex::decode_to_slice(q.tx_hash, &mut id)?;
            hex::decode_to_slice(q.parent, &mut parent)?;
            l.wallet_inclusion(id, parent, q.parent_height)
        }
        "tx_getStatus" => {
            let mut id = [0; 32];
            hex::decode_to_slice(
                request
                    .params
                    .get("tx_hash")
                    .and_then(Value::as_str)
                    .context("missing tx_hash")?,
                &mut id,
            )?;
            l.transfer_status(id)
        }
        "wallet_scanFunding" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Page {
                through: u64,
                height: u64,
                offset: usize,
            }
            let q: Page = serde_json::from_value(request.params)?;
            l.wallet_scan_funding(q.height, q.offset, q.through)
        }
        "wallet_getFundingContext" => funding_context(request.params, l),
        "node_getStatus" => {
            let state = l.state()?;
            Ok(
                json!({"height":state.height,"tip":hex::encode(state.tip_hash),"pending":l.pool_ids(state.tip_hash)?.len()+l.native_ids(state.tip_hash)?.len()}),
            )
        }
        _ => bail!("unknown confidential wallet RPC method"),
    }
}

fn check_committee(ledger: &ConfidentialLedger, expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        let mut id = [0; 32];
        hex::decode_to_slice(expected, &mut id)?;
        ensure!(
            ledger.wallet_committee()? == id,
            "different confidential validator committee"
        );
    }
    Ok(())
}

/// The wallet requests its entire public ring together. Private openings and
/// key images stay in the wallet. Large integer amounts use decimal strings.
fn funding_context(params: Value, ledger: &ConfidentialLedger) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Outpoint {
        id: String,
        index: u32,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        parent: String,
        outpoints: Vec<Outpoint>,
    }
    fn hash(s: &str) -> Result<[u8; 32]> {
        let mut value = [0; 32];
        hex::decode_to_slice(s, &mut value)?;
        Ok(value)
    }
    let q: Query = serde_json::from_value(params)?;
    ensure!(
        (bth_ct1_archive::MIN_FUNDING_RECORDS..=bth_ct1_archive::MAX_FUNDING_RECORDS)
            .contains(&q.outpoints.len()),
        "invalid funding ring set size"
    );
    let refs = q
        .outpoints
        .iter()
        .map(|o| Ok((hash(&o.id)?, o.index)))
        .collect::<Result<Vec<_>>>()?;
    let (anchor, records, total_mined) = ledger.funding_context(hash(&q.parent)?, &refs)?;
    let records: Vec<_> = records
        .into_iter()
        .map(|row| match row.record {
            bth_ct1_archive::SettledRecord::Reward(r) => json!({
                "kind":"reward", "id":hex::encode(r.block), "index":0, "createdAt":r.height,
                "amount":r.amount.to_string(), "publicKey":hex::encode(r.public_key),
                "targetKey":hex::encode(r.target_key),
            "kemCiphertext":row.reward_kem_ciphertext.map(hex::encode),
            }),
            bth_ct1_archive::SettledRecord::Payment {
                txid,
                index,
                created,
                bytes,
            } => json!({
                "kind":"payment", "id":hex::encode(txid), "index":index, "createdAt":created,
                "output":hex::encode(bytes),
            }),
        })
        .collect();
    Ok(json!({
        "networkMagic":anchor.network, "genesis":hex::encode(anchor.genesis), "committee":hex::encode(ledger.wallet_committee()?),
        "parent":hex::encode(anchor.tip), "height":anchor.height, "originEpoch":anchor.epoch,
        "grossIssuance":anchor.gross_issuance.to_string(), "totalMined":total_mined.to_string(), "records":records,
    }))
}

#[cfg(test)]
mod review_replay;
