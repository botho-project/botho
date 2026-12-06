//! The bridge binds wallet operations to the network selected for the binary.
use botho_mobile::{wallet_network_id, MobileWallet, MobileWalletError};
use bth_address_codec::{decode_address, encode_address, Network};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};

async fn status_node(network: &'static str) -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (observed, calls) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut socket = BufReader::new(socket);
            let mut length = 0;
            loop {
                let mut header = String::new();
                if socket.read_line(&mut header).await.unwrap() == 0 {
                    return;
                }
                if header == "\r\n" {
                    break;
                }
                if let Some(n) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            let method = request["method"].as_str().unwrap();
            observed.send(method.into()).unwrap();
            let result = match method {
                "node_getStatus" => json!({"network":network,"chainHeight":0}),
                _ => Value::Null,
            };
            let reply = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",reply.len());
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    (url, calls)
}

#[tokio::test]
async fn restored_wallet_uses_its_build_network_for_addresses_and_rpc() {
    let wallet = MobileWallet::new();
    let phrase = [vec!["abandon"; 23], vec!["art"]].concat().join(" ");
    let own = wallet.unlock_with_mnemonic(phrase).await.unwrap();
    let (address, network) = decode_address(&own.display).unwrap();
    let (expected, other) = if cfg!(feature = "mainnet") {
        (Network::Mainnet, Network::Testnet)
    } else {
        (Network::Testnet, Network::Mainnet)
    };
    assert_eq!(network, expected);
    assert_eq!(wallet_network_id(), expected.chain_id());

    let (url, mut calls) = status_node(other.chain_id()).await;
    wallet.set_node_url(url).await;
    assert_eq!(
        wallet.get_node_status().await.unwrap().network,
        other.chain_id()
    );
    assert_eq!(calls.recv().await.unwrap(), "node_getStatus");

    let foreign = encode_address(&address, other).unwrap();
    assert!(matches!(
        wallet.send_transaction(foreign, 1).await,
        Err(MobileWalletError::InvalidAddress)
    ));
    assert!(calls.try_recv().is_err());

    let err = wallet.get_balance().await.unwrap_err().to_string();
    assert!(err.contains(other.chain_id()) && err.contains(expected.chain_id()));
    assert!(wallet.get_transaction_history(10, 0).await.is_err());
    assert!(wallet.send_transaction(own.display, 1).await.is_err());
    for _ in 0..3 {
        assert_eq!(calls.recv().await.unwrap(), "node_getStatus");
    }
    assert!(wallet.request_faucet().await.is_err());
    if expected == Network::Testnet {
        assert_eq!(calls.recv().await.unwrap(), "node_getStatus");
    }
    assert!(calls.try_recv().is_err());

    wallet.set_node_url(String::new()).await;
    assert!(wallet.get_node_status().await.is_err());
}
