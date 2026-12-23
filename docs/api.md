# RPC API Reference

Botho provides a JSON-RPC 2.0 API for thin wallets, web interfaces, and programmatic access to node functionality.

## Connection

The RPC server listens on port `7101` by default.

```bash
# HTTP endpoint
http://localhost:7101/

# WebSocket endpoint (for real-time events)
ws://localhost:7101/ws
```

### Public testnet endpoint

The seed node exposes a CORS-enabled, read-only JSON-RPC endpoint for the
public testnet. This is the endpoint the web wallet and ledger browser use:

```bash
# HTTPS JSON-RPC (read-only, CORS-enabled for browser fetch())
https://seed.botho.io/rpc

# WebSocket (real-time block/tx events)
wss://seed.botho.io/rpc/ws
```

Example:

```bash
curl -s -X POST https://seed.botho.io/rpc \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","method":"node_getStatus","params":{},"id":1}'
```

CORS for this endpoint is terminated at nginx (see
`infra/seed/seed-nginx.conf`). nginx is the single CORS authority: it hides the
upstream node's `Access-Control-Allow-Origin` header and emits a single `*`
value. Both the wildcard `add_header` and the `proxy_hide_header` directives
must be present in the deployed config — otherwise browsers reject responses
that carry two `Access-Control-Allow-Origin` values.

> Note: `faucet_request` / `faucet_getStatus` are only served by a node with the
> faucet enabled (the separate `faucet.botho.io` deployment), not by the seed
> node.

## Request Format

All requests use JSON-RPC 2.0:

```json
{
  "jsonrpc": "2.0",
  "method": "method_name",
  "params": { ... },
  "id": 1
}
```

## Response Format

Success:
```json
{
  "jsonrpc": "2.0",
  "result": { ... },
  "id": 1
}
```

Error:
```json
{
  "jsonrpc": "2.0",
  "error": {
    "code": -32000,
    "message": "Error description"
  },
  "id": 1
}
```

---

## Observability Endpoints

These endpoints use HTTP GET requests (not JSON-RPC) and are designed for infrastructure monitoring, load balancers, and Prometheus integration. They require no authentication.

### `GET /health`

Returns the health status of the node as JSON.

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `status` | string | Health status: "healthy", "degraded", or "unhealthy" |
| `version` | string | Node version |
| `block_height` | integer | Current blockchain height |
| `peer_count` | integer | Number of connected peers |
| `synced` | boolean | Whether the node is synced with the network |

**Status Values:**
- `healthy`: Node is fully operational with peers connected
- `degraded`: Node is functional but has no peers (may be isolated)
- `unhealthy`: Node has critical issues (e.g., storage errors)

**Example:**
```bash
curl http://localhost:7101/health
```

**Response:**
```json
{
  "status": "healthy",
  "version": "0.1.0",
  "block_height": 12345,
  "peer_count": 8,
  "synced": true
}
```

---

### `GET /ready`

Readiness probe for load balancers. Returns 200 if the node is ready to accept requests, or 503 if not ready.

**Response Codes:**
| Code | Meaning |
|------|---------|
| 200 | Node is ready (synced and healthy/degraded) |
| 503 | Node is not ready (unhealthy or not synced) |

**Response Body:**
```json
{
  "ready": true
}
```

**Example:**
```bash
curl -w "%{http_code}" http://localhost:7101/ready
```

**Use Case:** Kubernetes readinessProbe or AWS ALB health checks.

---

### `GET /metrics`

Prometheus-format metrics endpoint for monitoring and alerting.

**Content-Type:** `text/plain; version=0.0.4; charset=utf-8`

**Available Metrics:**
| Metric | Type | Description |
|--------|------|-------------|
| `botho_block_height` | Gauge | Current blockchain height |
| `botho_peer_count` | Gauge | Number of connected peers |
| `botho_mempool_size` | Gauge | Number of transactions in mempool |
| `botho_rpc_requests_total` | Counter | Total RPC requests (labeled by method) |
| `botho_rpc_errors_total` | Counter | Total RPC errors (labeled by method) |

**Example:**
```bash
curl http://localhost:7101/metrics
```

**Response:**
```
# HELP botho_block_height Current blockchain height
# TYPE botho_block_height gauge
botho_block_height 12345
# HELP botho_peer_count Number of connected peers
# TYPE botho_peer_count gauge
botho_peer_count 8
# HELP botho_mempool_size Number of transactions in mempool
# TYPE botho_mempool_size gauge
botho_mempool_size 42
# HELP botho_rpc_requests_total Total RPC requests
# TYPE botho_rpc_requests_total counter
botho_rpc_requests_total{method="node_getStatus"} 156
botho_rpc_requests_total{method="getChainInfo"} 89
```

**Prometheus Configuration:**
```yaml
scrape_configs:
  - job_name: 'botho'
    static_configs:
      - targets: ['localhost:7101']
    metrics_path: '/metrics'
```

---

## Node Methods

### `node_getStatus`

Get overall node status.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `version` | string | Node version (e.g., "0.1.0") |
| `network` | string | Network identifier |
| `uptimeSeconds` | integer | Node uptime in seconds |
| `syncStatus` | string | Sync status ("synced", "syncing") |
| `chainHeight` | integer | Current blockchain height |
| `tipHash` | string | Hash of the latest block (hex) |
| `peerCount` | integer | Number of connected peers |
| `mempoolSize` | integer | Number of pending transactions |
| `mintingActive` | boolean | Whether minting is enabled |
| `quorumMode` | string | Configured quorum mode (`"recommended"` or `"explicit"`) |
| `quorumSize` | integer\|null | Installed SCP quorum size `n` including self (`null` before first gate evaluation) |
| `quorumThreshold` | integer\|null | Installed SCP quorum threshold `t` (`null` before first gate evaluation) |
| `quorumByzantineTolerance` | integer\|null | Byzantine faults `f` tolerated by the installed `t`-of-`n` set (`null` before first gate evaluation) |
| `quorumFaultTolerant` | boolean | `true` iff the installed quorum tolerates `f >= 1` Byzantine fault |
| `quorumDegenerate` | boolean | Complement of `quorumFaultTolerant` (`f == 0`) |
| `quorumForkSafe` | boolean | `true` iff fleet-wide quorum intersection is verified (`Explicit` roster passing `2t > n`, solo `1-of-1`, or `Recommended` full-mesh clique verified against all admitted peers' SCP quorum sets; `false` when `Recommended` peers are unobserved or refused) |
| `quorumFleetIntersection` | string\|null | Fleet quorum-intersection verdict: `"verified"`, `"unverified"`, or `"refused"` (`null` before first gate evaluation) |
| `quorumFleetPeersObserved` | integer\|null | Admitted quorum peers whose SCP-advertised `QuorumSet` has been observed (`null` before first gate evaluation) |
| `quorumFleetPeersExpected` | integer\|null | Total admitted quorum peers in the candidate set (`null` before first gate evaluation) |
| `quorumGateIntersectionRefused` | boolean\|null | `true` when the latest candidate failed local or fleet quorum-intersection checks and was refused (`null` before first gate evaluation) |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"node_getStatus","params":{},"id":1}'
```

---

## Chain Methods

### `getChainInfo`

Get blockchain information including supply metrics.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `height` | integer | Current block height |
| `tipHash` | string | Hash of the latest block (hex) |
| `difficulty` | integer | Current mining difficulty |
| `totalMined` | integer | Gross emission (all BTH ever minted), in picocredits |
| `totalFeesBurned` | integer | Cumulative transaction fees burned, in picocredits |
| `circulatingSupply` | integer | Net supply (totalMined - totalFeesBurned), in picocredits |
| `mempoolSize` | integer | Pending transaction count |
| `mempoolFees` | integer | Total fees in mempool |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"getChainInfo","params":{},"id":1}'
```

---

### `getSupplyInfo`

Get circulating supply information. Useful for exchanges and block explorers to accurately report BTH supply.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `height` | integer | Current block height |
| `totalMined` | integer | Gross emission (all BTH ever minted), in picocredits |
| `totalFeesBurned` | integer | Cumulative transaction fees burned, in picocredits |
| `circulatingSupply` | integer | Net supply (totalMined - totalFeesBurned), in picocredits |

**Note:** All values are in picocredits (1 BTH = 1,000,000,000,000 picocredits). Collected transaction fees are split 80% into the redistribution lottery (uniform draw) and 20% burned; only the burned 20% (`totalFeesBurned`) is removed from circulation, which is why circulating supply = totalMined - totalFeesBurned.

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"getSupplyInfo","params":{},"id":1}'
```

**Response:**
```json
{
  "jsonrpc": "2.0",
  "result": {
    "height": 12345,
    "totalMined": 50000000000000000,
    "totalFeesBurned": 123456789000,
    "circulatingSupply": 49999876543211000
  },
  "id": 1
}
```

---

### `getBlockByHeight`

Get a block by its height.

**Parameters:**
| Name | Type | Required | Description |
|------|------|----------|-------------|
| `height` | integer | Yes | Block height to retrieve |

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `height` | integer | Block height |
| `hash` | string | Block hash (hex) |
| `prevHash` | string | Previous block hash (hex) |
| `timestamp` | integer | Unix timestamp |
| `difficulty` | integer | Block difficulty |
| `nonce` | integer | Mining nonce |
| `txCount` | integer | Number of transactions |
| `mintingReward` | integer | Block reward |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"getBlockByHeight","params":{"height":100},"id":1}'
```

---

### `getMempoolInfo`

Get mempool information.

The optional boolean `includeSpendImages` requests the current set of pending key images.

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `size` | integer | Number of transactions |
| `totalFees` | integer | Sum of all fees |
| `txHashes` | string[] | Transaction hashes (up to 100) |
| `pendingKeyImages` | string[] | Hex-encoded pending key images when `includeSpendImages` is true |

---

### `chain_getOutputs`

Get transaction outputs for a range of blocks. Used by thin wallets to scan for owned outputs.

**Parameters:**
| Name | Type | Required | Description |
|------|------|----------|-------------|
| `start_height` | integer | Yes | Start block height |
| `end_height` | integer | No | End block height (default: start + 100) |
| `includeSpendImages` | boolean | No | Include each block's confirmed transaction key images in a `spentKeyImages` array |

**Range cap (#1656):** one call serves at most **1000 blocks**
(`MAX_GET_OUTPUTS_BLOCKS`). A longer range is clamped to
`[start_height, start_height + 999]` rather than rejected. The result is dense
(every block from `start_height` up to the last served height has an entry,
even an empty one), so to fetch a whole range resume at the last returned
`height + 1` until you reach `end_height` or receive an empty array (past the
tip). A client that treats one clamped page as the full range silently misses
every later output.

**Response:** Array of blocks, each containing:
| Field | Type | Description |
|-------|------|-------------|
| `height` | integer | Block height |
| `outputs` | array | Transaction outputs in this block |

Each output contains:
| Field | Type | Description |
|-------|------|-------------|
| `txHash` | string | Transaction hash (hex) |
| `outputIndex` | integer | Output index within transaction |
| `targetKey` | string | Stealth address target key (hex) |
| `publicKey` | string | One-time public key (hex) |
| `amountCommitment` | string | Amount commitment (hex) |

---

## Transaction Methods

### `tx_submit` / `sendRawTransaction`

Submit a signed transaction to the network.

**Parameters:**
| Name | Type | Required | Description |
|------|------|----------|-------------|
| `tx_hex` | string | Yes | Serialized transaction (hex-encoded bincode) |

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `txHash` | string | Transaction hash (hex) |

**Errors:**
| Code | Message |
|------|---------|
| -32602 | Missing tx_hex parameter |
| -32602 | Invalid hex encoding |
| -32602 | Invalid transaction (deserialization failed) |
| -32000 | Failed to add transaction (validation error) |

---

### `fee_getRate`

Returns the relay’s current base rate, fee bounds and smoothed block fullness.
After the relay processes its first committed block, `pricingContext` contains
the block height, block hash, effective slot duration in seconds and
`historyBlocks`. All four fields come from the same rate update. Before the
first block, `pricingContext` is null.

`historyBlocks` counts consecutive block samples, up to 512. A relay restored
from a UTXO snapshot starts with the retained block bodies. When this count is
below `min(height, 512)`, its current quote can differ from that of an archival
relay at the same tip.

### `estimateFee` / `tx_estimateFee`

Pass `tx_hex` (or `txHex`) with the serialized draft to quote its consensus
and relay floors. The response includes `inclusionHeight`, `relayFeeBase`
and the same `pricingContext` fields as `fee_getRate`. The quoted parent is
one block below `inclusionHeight`. At genesis the inclusion height is 1 and
the pricing context is null. A relay catching up to its ledger returns RPC
error `-32005` if it cannot quote one committed block after two short retries.
A wallet can request the quote again before deciding whether to sign or submit.

An amount-only request gives a size-based preview with the relay's latest
pricing context.

**Parameters:**
| Name | Type | Required | Default | Description |
|------|------|----------|---------|-------------|
| `amount` | integer | No | 0 | Transaction amount in picocredits |
| `private` | boolean | No | true | Whether transaction uses privacy features |
| `memos` | integer | No | 0 | Number of encrypted memos |

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `minimumFee` | integer | Minimum acceptable fee |
| `feeRateBps` | integer | Fee rate in basis points |
| `recommendedFee` | integer | Recommended fee for normal priority |
| `highPriorityFee` | integer | Fee for high priority confirmation |
| `params` | object | Echo of input parameters |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"estimateFee","params":{"amount":1000000,"private":true},"id":1}'
```

---

## Wallet Methods

### `wallet_getBalance`

Get wallet balance (requires node to have wallet configured).

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `confirmed` | integer | Confirmed balance |
| `pending` | integer | Pending balance |
| `total` | integer | Total balance |
| `utxoCount` | integer | Number of unspent outputs |

**Note:** For thin wallets, sync locally using `chain_getOutputs` instead.

---

### `wallet_getAddress`

Get wallet public keys.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `viewKey` | string | Public view key (hex) |
| `spendKey` | string | Public spend key (hex) |
| `hasWallet` | boolean | Whether wallet is configured |

---

## Minting Methods

### `minting_getStatus`

Get minting (mining) status.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `active` | boolean | Whether minting is running |
| `threads` | integer | Number of minting threads |
| `hashrate` | float | Current hash rate (H/s) |
| `totalHashes` | integer | Total hashes computed |
| `blocksFound` | integer | Blocks found by this node |
| `currentDifficulty` | integer | Current network difficulty |
| `uptimeSeconds` | integer | Minting uptime |

---

## Network Methods

### `network_getInfo`

Get network statistics.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `peerCount` | integer | Total connected peers |
| `inboundCount` | integer | Inbound connections |
| `outboundCount` | integer | Outbound connections |
| `bytesSent` | integer | Total bytes sent |
| `bytesReceived` | integer | Total bytes received |
| `uptimeSeconds` | integer | Network uptime |

---

### `network_getPeers`

Get connected peer information.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `peers` | array | List of connected peers |

---

## WebSocket API

Connect to `ws://localhost:7101/ws` for real-time event streaming.

### Subscribing to Events

Send a subscribe message:
```json
{
  "type": "subscribe",
  "events": ["blocks", "transactions", "mempool", "peers", "minting"]
}
```

The server confirms:
```json
{
  "type": "subscribed",
  "events": ["blocks", "transactions"]
}
```

### Unsubscribing

```json
{
  "type": "unsubscribe",
  "events": ["transactions"]
}
```

### Ping/Pong

Keep the connection alive:
```json
{"type": "ping"}
```

Response:
```json
{"type": "pong"}
```

### Event Types

#### `block` - New Block

```json
{
  "type": "event",
  "event": "block",
  "data": {
    "height": 12345,
    "hash": "abc123...",
    "timestamp": 1704067200,
    "tx_count": 5,
    "difficulty": 1000000
  }
}
```

#### `transaction` - New Transaction

```json
{
  "type": "event",
  "event": "transaction",
  "data": {
    "hash": "def456...",
    "fee": 1000,
    "in_block": null
  }
}
```

`in_block` is `null` for mempool transactions, or the block height if confirmed.

#### `mempool` - Mempool Update

```json
{
  "type": "event",
  "event": "mempool",
  "data": {
    "size": 42,
    "total_fees": 50000
  }
}
```

#### `peers` - Peer Status Change

```json
{
  "type": "event",
  "event": "peers",
  "data": {
    "peer_count": 8,
    "event": {
      "connected": { "peer_id": "12D3KooW..." }
    }
  }
}
```

Event types: `connected`, `disconnected`, `count_changed`

#### `minting` - Minting Status Update

```json
{
  "type": "event",
  "event": "minting",
  "data": {
    "active": true,
    "hashrate": 125000.5,
    "blocks_found": 3
  }
}
```

---

## Entropy Proof Methods (Phase 2)

These methods support Phase 2 entropy-weighted decay. Entropy proofs allow transactions to qualify for decay credit by demonstrating sufficient entropy increase.

### `entropy_estimateFee`

Estimate the additional fee for including an entropy proof in a transaction.

**Parameters:**
| Name | Type | Required | Default | Description |
|------|------|----------|---------|-------------|
| `cluster_count` | integer | No | 3 | Number of clusters involved (affects proof size) |
| `amount` | integer | No | 0 | Transaction amount in picocredits |
| `cluster_wealth` | integer | No | 0 | Sender's cluster wealth for progressive fee |

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `proofSizeEstimate` | integer | Estimated proof size in bytes |
| `additionalFee` | integer | Additional fee for entropy proof |
| `baseFee` | integer | Base transaction fee without proof |
| `totalFeeWithProof` | integer | Total fee including entropy proof |
| `feeRatePerByte` | integer | Current fee rate per byte |
| `clusterFactor` | integer | Cluster wealth multiplier (1000 = 1x) |
| `clusterFactorDisplay` | string | Human-readable factor (e.g., "1.00x") |
| `decayCreditEligible` | boolean | Whether proof qualifies for decay credit |
| `effectiveDecayRate` | integer | Expected decay rate with proof (ppm) |
| `entropyProofRequired` | boolean | Whether proof is required at current height |
| `entropyProofMandatory` | boolean | Whether proof is consensus-mandatory |
| `currentBlockHeight` | integer | Current chain height |
| `requiredHeight` | integer | Height when proofs become required |
| `mandatoryHeight` | integer | Height when proofs become mandatory |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"entropy_estimateFee","params":{"cluster_count":3,"amount":1000000000},"id":1}'
```

---

### `entropy_getStatus`

Get current entropy proof requirements and configuration.

**Parameters:** None

**Response:**
| Field | Type | Description |
|-------|------|-------------|
| `phase` | string | Current phase: "optional", "required", or "mandatory" |
| `entropyProofRequired` | boolean | Whether proofs are required for decay credit |
| `entropyProofMandatory` | boolean | Whether proofs are consensus-mandatory |
| `currentBlockHeight` | integer | Current chain height |
| `requiredHeight` | integer | Height when proofs become required |
| `mandatoryHeight` | integer | Height when proofs become mandatory |
| `blocksUntilRequired` | integer | Blocks until required phase (null if passed) |
| `blocksUntilMandatory` | integer | Blocks until mandatory phase (null if passed) |
| `decayRates.withValidProof` | integer | Decay rate with valid proof (ppm) |
| `decayRates.withoutProof` | integer | Decay rate without proof (ppm) |
| `estimatedProofSize` | integer | Typical proof size in bytes |

**Example:**
```bash
curl -X POST http://localhost:7101/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"entropy_getStatus","params":{},"id":1}'
```

**Response:**
```json
{
  "jsonrpc": "2.0",
  "result": {
    "phase": "optional",
    "entropyProofRequired": false,
    "entropyProofMandatory": false,
    "currentBlockHeight": 12345,
    "requiredHeight": 500000,
    "mandatoryHeight": 1000000,
    "blocksUntilRequired": 487655,
    "blocksUntilMandatory": 987655,
    "decayRates": {
      "withValidProof": 50000,
      "withValidProofDisplay": "5.00%",
      "withoutProof": 5000,
      "withoutProofDisplay": "0.50%"
    },
    "estimatedProofSize": 1100
  },
  "id": 1
}
```

---

### Entropy Proof Fields in Transaction Responses

The `getTransaction` and `getTransactionStatus` methods include entropy proof information:

**Additional fields in `getTransaction` response:**
| Field | Type | Description |
|-------|------|-------------|
| `entropyProof` | object/null | Entropy proof data (null if not provided) |
| `entropyValidationResult` | string | "valid", "not_provided", "no_decay_credit", or "invalid" |
| `effectiveDecayRate` | integer | Computed decay rate based on proof (ppm) |
| `entropyProofRequired` | boolean | Whether proof was required at tx block height |

**Additional fields in `getTransactionStatus` response:**
| Field | Type | Description |
|-------|------|-------------|
| `entropyValidationResult` | string | Entropy proof validation status |
| `entropyProofRequired` | boolean | Whether proof is required at current height |

### Entropy Validation Results

| Result | Description | Decay Credit |
|--------|-------------|--------------|
| `valid` | Proof provided and verified | Full (5%) |
| `not_provided` | No proof, transition period | Minimal (0.5%) |
| `no_decay_credit` | No proof, after required height | None (0%) |
| `invalid` | Proof provided but failed verification | None (0%) |

---

## Error Codes

| Code | Meaning |
|------|---------|
| -32700 | Parse error (invalid JSON) |
| -32600 | Invalid request |
| -32601 | Method not found |
| -32602 | Invalid params |
| -32603 | Internal error |
| -32000 | Application error (see message) |

---

## CORS

The RPC server supports CORS for browser-based clients. Configure allowed origins in `config.toml`:

```toml
[rpc]
cors_origins = ["http://localhost", "http://127.0.0.1", "https://botho.io"]
```

Use `"*"` to allow all origins (not recommended for production).

### Confidential wallet funding context

The local CT1 committee RPC method `wallet_scanFunding` takes a starting
`height` (at least 1), transaction `offset` (initially 0), and inclusive
`through` height from a pinned status response. It returns up to 32 block
fragments within a 3 MiB payload budget. Each contains the block hash, parent,
height, offset, mining or settled output records, public spent key images,
and `nextOffset`. Continue at that offset in the same block if present,
otherwise at offset 0 of the next block. Clients check the links from the
selected network's genesis through the pinned tip. The method requires
archival blocks and the local node authenticates each body against its
commitment. Page requests are independent of wallet keys and ownership.
For a mining reward, `amount` is the full mint in picocredits. Add it to
gross epoch issuance. To find the amount available to spend, subtract the
lottery emission share at the reward's creation height.

For automatic `ct1-send` funding, `--max-fee` is an inclusive limit on
the total network fee. If a funded combination costs more, the wallet
continues through its mature outputs. It can combine smaller outputs from
the same epoch. The search considers a largest-first set and a second set
for outputs that could not join the first. Each input gets one age window.
The wallet requests the selected rings from the node and checks the final
fee again before approval. An explicit `--rings` file fixes the input set,
and the same ceiling applies.

An explicitly configured CT1 committee node serves `wallet_getFundingContext` on
its local wallet RPC. Pass the `parent` hash from that endpoint’s
`node_getStatus` and an `outpoints` array of objects with a hexadecimal
32-byte `id` and a numeric `index`. Supply the entire public funding ring,
including its decoys. The supported range is 20 to 320 distinct outpoints.

One ledger read returns the network magic, genesis hash, parent hash and
height, origin epoch, gross epoch issuance and funding records in request
order. Amounts and gross issuance are decimal strings in picocredits. Mining
reward records report the spendable miner payout in `amount` and include
the public and target keys and the optional KEM
ciphertext. Settled payment records include the canonical encoded output.
The node verifies the records' provenance, maturity and common origin epoch.
A stale parent, unknown outpoint or invalid ring returns an RPC error.
After a parent change the wallet must fetch a fresh context, recompute the fee
and construct a proof for the new inclusion height.

`wallet_submitAtParent` accepts `parent` and `tx_hex`. A successful intake
returns `status: accepted` and `txHash`. A previously confirmed copy receives
the same hash even after the chain advances. If the node has advanced and has
no confirmed copy, it returns `status: parentChanged`. Wallets can use this
explicit response to reprice the transaction and request fresh approval.
Transport failures leave the submission outcome unknown.

The funding context also reports the static committee identifier. New standalone
wallets include that identifier as `committee` in `wallet_submitAtParent` and
`wallet_getInclusion`. The validator checks the identifier against its bound
ledger before admission or lookup. Older callers may omit this field.

After acceptance, `wallet_getInclusion` takes `txHash`, `parent` and
`parentHeight` for the signed proof. It returns `undecided` while that
parent is the accepted tip. Once its child is certified, the node checks the
committed block body and transaction index and returns `confirmed` or
`expired` with the parent, height and block hash. A missing certificate or
inconsistent index returns an error. After expiry, a wallet can construct a
fresh payment for review.

A wallet can independently verify this decision through two public reads.
`wallet_getDecisionProof` accepts `committee`, `parent`, and `parentHeight`.
Its `pending` status leaves the payment unresolved. A `finalized` result
supplies the child header, hex-encoded quorum certificate, native body root
and confidential batch length in bytes. `wallet_getDecisionPage` takes
`committee`, `height` and a byte `offset` aligned to 32 KiB. It returns
the hex-encoded bytes at that offset, up to 32 KiB. Clients authenticate
the complete batch using the signed header before deciding inclusion or
expiry. Both reads omit the wallet's transaction ID.

An archive operator can serve these two methods from a certified ledger
with `botho-ct1-ledger --network mainnet --ledger PATH serve-receipts --listen 127.0.0.1:17110`.
