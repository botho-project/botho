# Botho Documentation

Welcome to the Botho documentation. Botho is a privacy-preserving, mined cryptocurrency built on proven cryptographic foundations.

## Quick Links

### Getting Started
| Document | Description |
|----------|-------------|
| [Getting Started](getting-started.md) | Build, install, and run your first node |
| [FAQ](FAQ.md) | Frequently asked questions |
| [Glossary](glossary.md) | Technical terms explained |

### Understanding Botho
| Document | Description |
|----------|-------------|
| [Why Botho?](concepts/comparison.md) | Comparison with Bitcoin, Monero, Zcash |
| [Architecture](concepts/architecture.md) | System design and component overview |
| [Transaction Types](concepts/transactions.md) | Minting and Private (CLSAG) transactions |
| [Privacy](concepts/privacy.md) | Privacy features and cryptography |
| [Tokenomics](concepts/tokenomics.md) | Supply, emission, fees, and economics |
| [Progressive Fees](concepts/progressive-fees.md) | Provenance-based taxation that defeats Sybil attacks |
| [Monetary Policy](concepts/monetary-policy.md) | Difficulty adjustment, epochs, and fork upgrades |
| [Security](concepts/security.md) | Security model and best practices |

### Running a Node
| Document | Description |
|----------|-------------|
| [Configuration](operations/configuration.md) | Complete configuration reference |
| [Minting](minting.md) | Mining setup and economics |
| [Deployment](operations/deployment.md) | Production deployment (systemd, Docker) |
| [Monitoring](operations/monitoring.md) | Metrics, alerting, and dashboards |
| [Troubleshooting](operations/troubleshooting.md) | Common issues and solutions |
| [Full Testnet Showcase](operations/testnet-showcase-punchlist.md) | Readiness review, privacy findings, and demonstration acceptance gates |

### Backup & Recovery
| Document | Description |
|----------|-------------|
| [Backup](operations/backup.md) | Wallet backup procedures |
| [Disaster Recovery](operations/disaster-recovery.md) | Recovery procedures and runbooks |
| [Seed Node Backup](operations/seed-node-backup.md) | Seed node specific backup |

### For Developers
| Document | Description |
|----------|-------------|
| [API Reference](api.md) | JSON-RPC and WebSocket API |
| [Developer Guide](developer-guide.md) | Build applications with Botho |
| [Testing Guide](testing.md) | Run and write tests |

### Ecosystem
| Document | Description |
|----------|-------------|
| [Exchange Integration](exchange-integration.md) | List BTH on your exchange |
| [Merchant Guide](merchant-guide.md) | Accept BTH payments |

### Design & Research
| Document | Description |
|----------|-------------|
| [Design Documents](design/README.md) | Proposals and roadmaps |
| [Network Privacy](design/traffic-privacy-roadmap.md) | Traffic analysis resistance design |
| [Research](research/README.md) | Analysis and comparisons |
| [Decisions](decisions/README.md) | Architecture Decision Records |

### Protocol Specification
| Document | Description |
|----------|-------------|
| [Specification](specification/README.md) | Protocol specification index — historical snapshots + current-protocol pointers |

### Architecture Deep Dives
| Document | Description |
|----------|-------------|
| [Component Overview](architecture/README.md) | Architecture component index |
| [Consensus](architecture/consensus.md) | SCP implementation details |
| [Cryptography](architecture/crypto.md) | Key hierarchy and signatures |
| [Network](architecture/network.md) | P2P protocol and discovery |
| [Wallet](architecture/wallet.md) | Key storage and scanning |

### Bridge (Experimental)
| Document | Description |
|----------|-------------|
| [Bridge Architecture](bridge/architecture.md) | Cross-chain bridge design |
| [Bridge Security](bridge/security.md) | Hot wallet security |

### Security
| Document | Description |
|----------|-------------|
| [Threat Model](security/threat-model.md) | Adversary model and mitigations |

---

## What is Botho?

Botho combines:

- **Proof-of-Work Minting**: RandomX (CPU-egalitarian) minting with usage-scaled difficulty, decoupled from consensus
- **Two Transaction Types**: Minting (block rewards) and Private (CLSAG ring signatures)
- **Hybrid Post-Quantum Security**: ML-KEM stealth addresses, CLSAG ring signatures
- **Confidential Amounts**: Pedersen commitments with Bulletproofs range proofs (ratified design — in development, #904; amounts are public on the current testnet)
- **Byzantine Fault Tolerance**: Stellar Consensus Protocol (SCP) for consensus
- **Progressive Fees**: Cluster-based taxation that discourages wealth concentration
- **Network Privacy**: Onion Gossip for transaction origin hiding (phase 1 implemented; see `docs/security/onion-gossip-phase1-audit.md`)

The native currency unit is **BTH** (1 BTH = 1,000,000,000,000 picocredits).

## Quick Start

```bash
# Build
cargo build --release

# Initialize wallet
botho init

# Run node
botho run

# Run with minting
botho run --mint
```

## Commands

| Command | Description |
|---------|-------------|
| `botho init` | Create wallet with 24-word mnemonic |
| `botho init --recover` | Recover wallet from existing mnemonic |
| `botho run` | Sync blockchain and scan wallet |
| `botho run --mint` | Run with minting enabled |
| `botho status` | Show sync status, balance, minting stats |
| `botho balance` | Show wallet balance |
| `botho address` | Show receiving address |
| `botho send <addr> <amt>` | Send BTH |
| `botho pending` | Manage signed withdrawals waiting for ledger confirmation |
| `botho ledger` | Back up and verify full ledger databases |
| `botho snapshot` | Manage UTXO snapshots for fast initial sync |
| `botho operator` | Operator tooling (read-only dashboard links, signing keys) |

## Documentation Structure

```
docs/
├── getting-started.md      # First steps
├── FAQ.md                  # Common questions
├── glossary.md             # Term definitions
├── api.md                  # API reference
├── developer-guide.md      # Building with Botho
├── testing.md              # Testing guide
├── minting.md              # Mining setup
├── merchant-guide.md       # Accept payments
├── exchange-integration.md # Exchange listing
├── CRYPTO_COVERAGE_BASELINE.md # Crypto test-coverage baseline
├── consensus-regression-tests.md # SCP and block-validation regression tests
├── ledger-rpc-integration-tests.md # Ledger and JSON-RPC integration tests
├── protocol-integration-tests.md # End-to-end protocol integration tests
│
├── concepts/               # Core concepts (what/why)
│   ├── architecture.md
│   ├── privacy.md
│   ├── transactions.md
│   ├── tokenomics.md
│   ├── monetary-policy.md
│   ├── progressive-fees.md
│   ├── security.md
│   ├── comparison.md
│   ├── bridge.md
│   └── pq-migration.md     # (deprecated)
│
├── operations/             # Running nodes (how)
│   ├── configuration.md
│   ├── deployment.md
│   ├── bounded-testnet-minting.md
│   ├── mainnet-readiness.md
│   ├── monitoring.md
│   ├── backup.md
│   ├── seed-node-backup.md
│   ├── disaster-recovery.md
│   ├── troubleshooting.md
│   ├── memory-budget.md
│   ├── sustained-memory-qualification.md
│   ├── phase2_performance.md
│   ├── adversarial-fee-tests.md
│   ├── stress-wallet-adapter.md
│   ├── testnet-showcase-punchlist.md
│   ├── testnet-stress-controller.md
│   ├── testnet-stress-program.md
│   ├── testnet-relaunch-2026-12-23.md
│   ├── protocol-obfuscation.md
│   ├── reproducible-builds.md
│   ├── self-hosted-operator-dashboard.md
│   └── runbooks/
│
├── architecture/           # Component deep-dives
├── benchmarks/             # Performance benchmarks
├── design/                 # Proposals and roadmaps
├── primer/                 # "Botho from the Basics" primer
├── research/               # Analysis and comparisons
├── specification/          # Formal protocol spec
├── decisions/              # Architecture Decision Records
│   ├── README.md           # ADR index and template
│   └── 0001-*.md           # Individual decisions
├── security/               # Threat model
└── bridge/                 # Cross-chain bridge
```

## Project Status

Botho is in active development. See the main [README](../README.md) for current status.

## Contributing

See [CONTRIBUTING.md](../CONTRIBUTING.md) for contribution guidelines.

## License

See the [LICENSE](../LICENSE) file for details.
