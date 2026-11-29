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

pub(super) async fn serve(listener: TcpListener, ledger: Arc<ConfidentialLedger>) -> Result<()> {
    let connections = Arc::new(Semaphore::new(16));
    let workers = Arc::new(Semaphore::new(2));
    loop {
        let permit = Arc::clone(&connections).acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let ledger = Arc::clone(&ledger);
        let workers = Arc::clone(&workers);
        tokio::spawn(async move {
            let _permit = permit;
            let service =
                service_fn(move |req| handle(req, Arc::clone(&ledger), Arc::clone(&workers)));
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
                        match dispatch(r, &ledger) {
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
fn dispatch(request: JsonRpcRequest, l: &ConfidentialLedger) -> Result<Value> {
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
        "node_getStatus" => {
            let state = l.state()?;
            Ok(
                json!({"height":state.height,"tip":hex::encode(state.tip_hash),"pending":l.pool_ids(state.tip_hash)?.len()+l.native_ids(state.tip_hash)?.len()}),
            )
        }
        _ => bail!("unknown confidential wallet RPC method"),
    }
}
