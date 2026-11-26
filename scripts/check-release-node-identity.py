#!/usr/bin/env python3
"""Check the packaged node's embedded revision on the restored testnet ledger."""

import argparse
import http.client
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import time


def identity(port):
    request = {"jsonrpc": "2.0", "id": 1, "method": "node_getIdentity", "params": {}}
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        conn.request("POST", "/rpc", json.dumps(request), {"Content-Type": "application/json"})
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f"node_getIdentity returned HTTP {response.status}")
        message = json.load(response)
        if not isinstance(message, dict) or message.get("id") != 1 or "error" in message:
            raise ValueError("invalid node_getIdentity response")
        if not isinstance(message.get("result"), dict):
            raise ValueError("invalid node_getIdentity response")
        return message["result"]
    finally:
        conn.close()


def verify(binary, config_dir, commit, tip):
    # The node stores its ledger next to the config. Reuse the snapshot restored
    # by check-release-runtime, with a temporary key and only loopback listeners.
    config = config_dir / "identity.toml"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        config.write_text(f'''network_type = "testnet"
[network]
listen_address = "127.0.0.1"
rpc_port = {port}
gossip_port = 0
metrics_port = 0
fallback_seeds = false
bootstrap_peers = []
[network.dns_seeds]
enabled = false
[network.quorum]
mode = "explicit"
threshold = 1
members = []
[minting]
enabled = false
[faucet]
enabled = false
[telemetry]
enabled = false
''', encoding="utf-8")

    log = config_dir / "identity.log"
    env = dict(os.environ, HOME=str(config_dir), USERPROFILE=str(config_dir), RUST_LOG="info",
               TOKIO_WORKER_THREADS="2", RAYON_NUM_THREADS="2")
    with log.open("wb") as output, subprocess.Popen(
        [str(binary), "--testnet", "--config", str(config), "run"], env=env,
        stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
    ) as node:
        try:
            deadline = time.monotonic() + 75
            while time.monotonic() < deadline:
                if node.poll() is not None:
                    raise ValueError(f"packaged node exited with status {node.returncode} before identity check")
                try:
                    result = identity(port)
                    break
                except (ConnectionError, socket.timeout):
                    time.sleep(0.2)
            else:
                raise ValueError("timed out waiting for the packaged node's identity")

            # A concurrent listener on a recycled port cannot satisfy this check
            # with a different node's response. Each run generates a fresh key.
            peer = re.search(rb"Local peer ID: ([A-Za-z0-9]+)", log.read_bytes())
            if peer is None or result.get("peerId") != peer.group(1).decode("ascii"):
                raise ValueError("RPC peer ID differs from the packaged process's startup log")
            for field, expected in (("network", "botho-testnet"), ("chainHeight", 8),
                                    ("tipHash", tip), ("gitCommit", commit)):
                if result.get(field) != expected:
                    raise ValueError(f"{field}: expected {expected}, got {result.get(field)!r}")
            print(f"Packaged node reports {commit} on {result['network']} at height 8")
        finally:
            if node.poll() is None:
                node.terminate()
                try:
                    node.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    node.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("node", type=Path)
    parser.add_argument("restored", type=Path)
    parser.add_argument("commit")
    parser.add_argument("tip")
    args = parser.parse_args()
    try:
        verify(args.node.resolve(), args.restored.resolve(), args.commit, args.tip)
    except (OSError, ValueError, http.client.HTTPException) as exc:
        parser.exit(1, f"Packaged node identity check failed: {exc}\n")
