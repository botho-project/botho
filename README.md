# Botho

*"Motho ke motho ka batho"* — A person is a person through other people.

**A global currency designed for privacy, fairness, and the long term.**

## The Name

**Botho** (pronounced BOH-toh) comes from the Sesotho and Setswana languages of Southern Africa, meaning *humanity*, *humaneness*, or *ubuntu*. It is a national principle of Botswana and a core philosophy across many African cultures.

The opening proverb—*"Motho ke motho ka batho"*—translates to "a person is a person through other people." It expresses the idea that our humanity is defined by our relationships and responsibilities to one another, not by individual accumulation.

In currency design, this philosophy rejects the "number go up" mentality. Instead, Botho asks: *how can money serve community rather than concentrate power?*

## Why Botho?

The world needs a digital currency that works for everyone—not just early adopters and whales. Botho is built on three principles that set it apart:

### Privacy as a Human Right

Every transaction is private by default. No surveillance, no tracking, no exceptions.

- **Stealth addresses** ensure recipients can't be linked across transactions
- **Confidential amounts** hide transaction values from observers *(ratified design — in development; see status note below)*
- **Post-quantum ready** with ML-KEM-768 stealth addresses and hash-based minting attribution

> **Implementation status**: Confidential amounts (Pedersen commitments +
> Bulletproofs) are the ratified design ([ADR 0006](./docs/decisions/0006-pq-architecture-ratification.md), tracked in
> [#904](https://github.com/botho-project/botho/issues/904)). On the current
> testnet, transaction amounts are public; recipient privacy (stealth
> addresses) and sender privacy (ring signatures) are live.

Unlike "transparent by default" cryptocurrencies, Botho treats financial privacy the way cash does—as the baseline, not a premium feature.

### Network-Level Privacy

Cryptographic privacy isn't enough if network surveillance reveals who's transacting. Most privacy coins (including Monero and Zcash) broadcast transactions directly—allowing observers to identify originators by watching who broadcasts first.

Botho implements **Onion Gossip**—defense-in-depth at the network layer:

- **3-hop onion routing** hides transaction origin from network observers
- **Every node is a relay**—no special relay class, everyone participates equally
- **Dual-path routing**—fast path for consensus, private path for transactions
- **Protocol obfuscation**—traffic can look like video calls (WebRTC framing)

This means even a well-resourced adversary monitoring network traffic cannot determine who originated a transaction.

### Anti-Hoarding Economics

Most cryptocurrencies reward early accumulators and punish late adopters. Botho inverts this with **progressive transaction fees** based on wealth concentration. Fees are size-based, multiplied by a cluster factor that grows with the wealth of the coins' origin cluster:

| Wealth Level | Fee Multiplier |
|:--|:--|
| Widely circulated coins | 1x (base rate) |
| Mid-size clusters (~100K BTH) | ~3.5x |
| Whale clusters | up to 6x |

The system tracks coin *ancestry*, not identities. Coins that circulate through the economy pay less; coins that sit in whale wallets pay more. This is Sybil-resistant—splitting your wallet doesn't help because fees are based on where coins came from, not where they are now. **Cluster demurrage** adds a small spend-time holding charge on concentrated clusters, reaching idle wealth that a consumption tax cannot (well-circulated coins pay zero).

Fees are not simply burned. Each block, collected fees are split **80% into a redistribution lottery** (paid back out to four outputs per block, drawn uniformly from recently created outputs) and **20% burned** (deflationary). A height-scheduled fraction of the block reward is also routed into that pool. This turns wealth-concentration charges into a payout flow rather than pure destruction.

> **Status: redistribution is not demonstrated.** These mechanisms are specified and implemented as described, but they are not shown to measurably reduce inequality at production parameters. A code-faithful simulation (#1790, re-run under the node's lottery-candidate rule in #1808) measured the mechanism's effect on the Gini coefficient at −0.028 to +0.003 against a 0.05 design bar, and even at 1000x the transaction rate no case clears the bar at both 10 and 20 years. Lottery ticket-splitting is currently profitable (#1761, #1682). A redesign is under study (#1801); no constant has changed. See [Tokenomics](docs/concepts/tokenomics.md#redistribution-status) and [Cluster-Tilted Redistribution](docs/design/cluster-tilted-redistribution.md).

### Sustainable Security

Bitcoin's security budget will eventually depend entirely on transaction fees. Botho ensures permanent security through **perpetual tail emission**:

- Initial reward: 50 BTH per block
- ~1-year halving schedule (5 halvings over ~5 years)
- Perpetual tail emission at a 2.5% gross annual rate (designed as 2% net of an assumed 0.5% fee burn; realized net inflation is ~2.1–2.53%, decision pending #1788 (the 0.5% burn the tail is calibrated for would need ~4,800 tx/s; see `experiments/results/emission_sweep.md`, #1699)); the per-block tail reward is recomputed each block from cumulative issuance (~2.4 BTH/block at the ~611M Phase-1 supply, growing as supply grows)

This guarantees minters are always incentivized to secure the network, without relying on ever-increasing transaction volume.

## Technical Foundation

Botho combines proven cryptographic building blocks in a novel architecture:

| Component | Technology | Benefit |
|:--|:--|:--|
| Consensus | Stellar Consensus Protocol (SCP) | 3-5 second finality, Byzantine fault tolerance |
| Minting | RandomX proof-of-work (issuance only) | CPU-egalitarian rewards, decoupled from consensus |
| Privacy | CryptoNote stealth addresses | Unlinkable transactions |
| Quantum safety | ML-KEM-768 stealth addresses; PoW-preimage minting attribution | Future-proof recipient privacy and hash-based (quantum-sound) reward binding |
| Fee system | Cluster-tagged progressive fees | Wealth-scaled fees without identity |
| Network privacy | Onion Gossip | Transaction origin hidden from observers |

### Transaction Types

Botho has two transaction types:

| Type | Sender | Recipient | Amount | Use Case |
|:--|:--|:--|:--|:--|
| **Minting** | Known (minter) | Hidden (ML-KEM) | Public | Block rewards |
| **Private** | Hidden (CLSAG ring=20) | Hidden (ML-KEM) | Hidden (CT — in development, see status note above) | All transfers |

Fees are calculated as: `fee = fee_per_byte × tx_size × cluster_factor × output_penalty`

The cluster factor (1x to 6x) is a progressive multiplier aimed at wealth concentration; the output penalty (quadratic in output count, capped at 100x) raises the cost of many-output transactions. It does not make lottery ticket-splitting unprofitable: at the implemented fee floor, splitting is profitable (#1761, #1682).

**Why this architecture?**

We use ML-KEM-768 (post-quantum) for stealth addresses and CLSAG (classical) for ring signatures because:

1. **Recipient privacy is permanent** — transactions are recorded forever on-chain. A quantum attacker in 2045 could retroactively link recipients from 2025 transactions if we used classical ECDH. ML-KEM protects against this.

2. **Sender privacy is ephemeral** — the value of knowing "who sent this" diminishes over time as the economic context becomes historical. Classical CLSAG is sufficient.

3. **Size matters** — Post-quantum ring signatures would be ~50x larger than CLSAG, making blockchain growth unsustainable for desktop nodes. See [ADR-0001](./docs/decisions/0001-deprecate-lion-ring-signatures.md).

4. **Amount hiding is quantum-safe by design** — Pedersen commitments have information-theoretic hiding. A quantum computer can't reveal amounts. (Confidential amounts are in development — see the status note above.)

### Fast Finality

Unlike Bitcoin's probabilistic finality (wait 6 blocks = 60 minutes to be "sure"), Botho transactions are final in seconds. The SCP quorum reaches consensus, and that's it—no reorgs, no double-spend risk.

### Block Parameters

| Parameter | Value |
|:--|:--|
| Slot interval | 20 seconds (SCP consensus cycle) |
| Dynamic block time | 3-40 seconds (adapts to network load; 3s only at very high load, 20+ tx/s) |
| Monetary baseline | 5 seconds (for emission calculations) |
| Difficulty adjustment | Every block, from observed block time (0.5x–2x per step) |
| Phase 1 supply | ~611 million BTH (~5 years of halvings) |
| Tail emission | Supply-dependent, ~2.4 BTH/block gross at the ~611M tail-onset supply (2.5% gross/yr; realized net ~2.1–2.53%, decision pending #1788) |
| Native unit | BTH (12 decimal places; 1 BTH = 10¹² picocredits) |

Block timing adapts to network activity: busy networks produce faster blocks (5s under high load, down to 3s at very high load), idle networks produce slower blocks (40s). This creates natural inflation dampening—less activity means less emission.

## Philosophy in Practice

The Botho philosophy manifests in every design decision:

- **Decentralized consensus** — decisions require community agreement
- **Privacy** — respecting individual dignity
- **Progressive fees** — prioritizing circulation over accumulation
- **Tail emission** — sustainable security for future generations

## Getting Started

### Install

The fastest path is a tagged release binary. The release workflow produces
**reproducible** builds for Linux, macOS (Intel + Apple Silicon), and
Windows — every binary is hash-pinned, and any third party can rebuild
from source and verify the checksums match.

- **Download**: [GitHub Releases](https://github.com/botho-project/botho/releases) — pick the archive for your platform
- **Verify**: see [docs/operations/reproducible-builds.md](./docs/operations/reproducible-builds.md) for the rebuild-and-compare flow

### Build from source

Release builds use the Rust compiler selected by rustup from the checked-out
revision. Install `cmake` and `pkg-config` before building.
[Build requirements](./BUILD.md) · [macOS dependencies](./Brewfile)

```bash
git clone https://github.com/botho-project/botho.git
cd botho
cargo build --release
```

### Run a Node

```bash
# Initialize wallet (generates 24-word mnemonic)
./target/release/botho init

# Start node
./target/release/botho run

# Start node with minting
./target/release/botho run --mint
```

### CLI Commands

| Command | Description |
|:--|:--|
| `botho init` | Create wallet with recovery phrase |
| `botho run` | Start node and sync blockchain |
| `botho run --mint` | Start node with minting enabled |
| `botho status` | Show sync and wallet status |
| `botho balance` | Show wallet balance |
| `botho address` | Show receiving address |
| `botho send <addr> <amt>` | Send BTH |
| `botho pending` | Manage signed withdrawals waiting for ledger confirmation |
| `botho ledger` | Back up and verify full ledger databases |
| `botho snapshot` | Manage UTXO snapshots for fast initial sync |
| `botho operator` | Operator tooling (read-only dashboard links, signing keys) |

### Web Wallet

Visit [botho.io](https://botho.io) to use the web wallet without running a node.

## Documentation

| Document | Description |
|:--|:--|
| [Getting Started](./docs/getting-started.md) | Build, install, and run your first node |
| [FAQ](./docs/FAQ.md) | Frequently asked questions |
| [Why Botho?](./docs/concepts/comparison.md) | Comparison with Bitcoin, Monero, Zcash |
| [Architecture](./docs/concepts/architecture.md) | System design and component overview |
| [Tokenomics](./docs/concepts/tokenomics.md) | Emission schedule, fees, and supply |
| [Monetary Policy](./docs/concepts/monetary-policy.md) | Difficulty adjustment, epochs, and upgrades |
| [Minting](./docs/minting.md) | Mining setup and economics |
| [Privacy](./docs/concepts/privacy.md) | Privacy features and cryptography |
| [Network Privacy](./docs/design/traffic-privacy-roadmap.md) | Traffic analysis resistance design |
| [Configuration](./docs/operations/configuration.md) | Node configuration options |
| [API Reference](./docs/api.md) | JSON-RPC and WebSocket API |
| [Developer Guide](./docs/developer-guide.md) | Build applications with Botho |
| [Testing](./docs/testing.md) | Run and write tests |
| [Troubleshooting](./docs/operations/troubleshooting.md) | Common issues and solutions |
| [Glossary](./docs/glossary.md) | Technical terms explained |

## Project Status

Botho is **pre-mainnet** and under active development. The protocol design is
stable, the node runs end-to-end, and ongoing work is on hardening and
testnet validation before any mainnet launch.

Current focus areas:

- Core node implementation with SCP consensus
- Stealth address transaction privacy
- Network-level privacy (Onion Gossip)
- Progressive fee mechanism
- Web and desktop wallet applications

### Security Audits

Botho is audited internally on a rolling cycle. The most recent cycle (cycle
8, 2026-07-12) covered the operator-signed quorum-curation write path,
consensus deltas, and the BaaS status link, with no Critical or High
findings. Dedicated audits also cover the BTH↔Ethereum wBTH bridge
(2026-07-13) and the MetaMask Snap's key handling (2026-07-20). All audit
reports live in [`audits/`](./audits/).

### Origins

Botho is derived from [MobileCoin](https://github.com/mobilecoinfoundation/mobilecoin), with significant simplifications. We removed SGX enclaves, Fog, and mobile-specific infrastructure to focus on a clean, auditable implementation for desktop and server environments.

## Repository Structure

| Directory | Description |
|:--|:--|
| [botho](./botho) | Main node binary with RPC server |
| [botho-wallet](./botho-wallet) | CLI wallet implementation |
| [botho-exchange-scanner](./botho-exchange-scanner) | Client-side deposit detection for exchanges |
| [bridge](./bridge) | BTH bridge core and bridge service |
| [cluster-tax](./cluster-tax) | Progressive fee mechanism and monetary policy |
| [consensus/scp](./consensus/scp) | Stellar Consensus Protocol implementation |
| [consensus/quorum-sim](./consensus/quorum-sim) | Quorum-health analyzer and SCP simulator for the curated federation (`bth-quorum-sim`) |
| [contracts](./contracts) | Ethereum and Solana bridge contracts |
| [core](./core) | Core shared types |
| [common](./common) | Shared API-boundary types, errors, and logging |
| [util](./util) | Small utility crates (serialization, test helpers, logging macros) |
| [crypto](./crypto) | Cryptographic primitives (ring signatures, keys) |
| [account-keys](./account-keys) | Account keys, subaddresses, and public address derivation |
| [address-codec](./address-codec) | Shared base58 codec for address strings |
| [transaction](./transaction) | Private transaction construction and signing |
| [botho/src/ledger](./botho/src/ledger) | Blockchain state and LMDB storage (inside the `botho` crate) |
| [gossip](./gossip) | libp2p networking and peer discovery |
| [infra](./infra) | Deployment and monitoring infrastructure |
| [mobile](./mobile) | Mobile app and Rust bridge |
| [web](./web) | Web wallet, landing page, and UI components |
| [whitepaper](./whitepaper) | Whitepaper and executive summary LaTeX sources |
| [experiments](./experiments) | Economic simulation outputs and findings |
| [formal](./formal) | Lean 4 formal specifications and proofs of protocol kernels |
| [formal-aeneas](./formal-aeneas) | Aeneas Rust-to-Lean extraction pipeline for production kernels |
| [formal-drt](./formal-drt) | Differential randomized testing harness pairing Lean models with Rust |
| [fuzz](./fuzz) | Fuzz targets for crypto and deserialization code |
| [discover](./discover) | CLI for discovering network topology and generating node configs |
| [tests](./tests) | End-to-end test suites |
| [docs](./docs) | Guides, design notes, decisions, and operations runbooks |
| [audits](./audits) | Internal security audit reports |
| [hooks](./hooks) | Optional git pre-commit and pre-push hooks |
| [vendor](./vendor) | Vendored, patched third-party crates |
| [scripts](./scripts) | Bridge, testnet, and stress-test drivers |
| [tools](./tools) | Repository setup scripts, including git hook installation |

## Links

- **Website**: [botho.io](https://botho.io)
- **Documentation**: [botho.io/docs](https://botho.io/docs)

## License

See the [LICENSE](./LICENSE) file for details.

## Cryptography Notice

This software includes cryptographic components. Check your local laws regarding the use of cryptographic software before downloading or using.
