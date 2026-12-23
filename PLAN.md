# Botho - Work In Progress & Roadmap

## Current Status: Pre-Mainnet — Launch Gates Remain Open

The node and the 72-hour campaign template both specify protocol **10.0.0**.
The campaign harness and validator rejoin fix merged in November.
[Node protocol](botho/src/network/discovery.rs) ·
[Campaign template](scripts/stress/x-series-plan.json) ·
[Campaign harness](https://github.com/botho-project/botho/pull/2038) ·
[Validator rejoin fix](https://github.com/botho-project/botho/pull/2039)

From November 23 to 26, the five-validator qualification fleet completed the
72-hour protocol 10 workload at `afca399a`. All 21,880 scheduled payments
reconciled with zero accounting difference. The controller graded fee coverage
incomplete. Dynamic activation, quote recovery and fee-priority selection under
contention still need qualification on a release candidate. The 12-hour benchmark
at 810 offers per hour is tracked separately in [#1568](https://github.com/botho-project/botho/issues/1568).
[November campaign evidence](docs/operations/testnet-stress-evidence/2026-11-26-x2-endurance.json) ·
[Mainnet readiness checklist](docs/operations/mainnet-readiness.md)

The core launch gates are **confidential amounts and their economics
specification** (#902/#904), plus **external security review and remediation**
(#616). Universal ML-KEM output support has shipped, but the active CLSAG
transaction format still publishes output and pseudo-input amounts. Existing
ring signatures and internal clean audits do not close those launch gates.

Bridge activation has additional gates: the external bridge audit (#830),
mainnet custody configuration/ceremony (#1019), and completed threshold
federation round trips with live evidence (#868). Optional hosting and DeFi
venue launches have separate acceptance criteria; see the checklist.

The July five-blocker list is historical: regional seed expansion (#613),
the cumulative-wealth decision (#605), CLI transaction port (#614, following
#610), and release engineering (#615, followed by #640) are closed. Their
completion is not evidence that the eventual launch candidate or mainnet
infrastructure has been verified. External engagement (#616) remains open.

**Historical roadmap below:** preserved task checkboxes and audit notes record
prior planning snapshots, not current acceptance evidence. Reconcile them
with source, issue dispositions and the readiness checklist before scheduling
work; do not treat an old unchecked item as a newly discovered blocker.

---

## Task Dependencies

```
Rate limiting ──────────────┐
Observability ──────────────┼──→ External Audit
E2E tests ──────────────────┘
Compact blocks ─────────────────→ PQ Ring Signatures
Observability ──────────────────→ Multiple Seed Nodes
Performance benchmarks ─────────→ v0.2.0 Release
```

## Definition of Done

| Priority | Response Time | Requirements |
|----------|---------------|--------------|
| **Critical** | Blocks release. Fix within 24h | All tests pass, code review |
| **High** | Blocks next minor version | Full code review, no regressions |
| **Medium** | Complete within 30 days | May defer with justification |
| **Low** | Backlog | Complete when convenient |

---

## Security Hardening (Audit-Driven)

### Critical Priority (Block Release) ✓ ALL COMPLETE

1. **Wallet Mnemonic Security** ✓ COMPLETE
   - [x] Zeroize `WalletKeys.mnemonic_phrase` in `botho-wallet/src/keys.rs` (uses `Zeroizing<String>`)
   - [x] Redesign Tauri wallet to keep mnemonics in Rust only (session-based architecture)
   - [x] Add test mnemonic detection for production builds (`validate_not_test_mnemonic()`)
   - [x] Deprecated legacy APIs that exposed mnemonics to JavaScript
   - [ ] Use `mlock`/`VirtualLock` to prevent mnemonic swapping to disk (MEDIUM — defense in depth)
   - [ ] Add secure enclave support (iOS Keychain, Android Keystore) for mobile (v0.2.0)

2. **Dependency Vulnerability** ✓ COMPLETE
   - [x] Update `reqwest` to 0.12.x (now 0.12.28, uses ring 0.17.x)
   - [x] Migrate `ethers` to `alloy` for bridge service
   - [x] Eliminate `ring 0.16.20` from dependency tree (only 0.17.14 remains)

### High Priority (Before Production)

3. **Consensus Robustness** ✓ REVIEWED — NO PRODUCTION ISSUES
   - [x] SCP `unwrap()`/`panic!()` reviewed — all in `#[cfg(test)]` code only
   - [ ] Add duplicate node detection in `QuorumSet::is_valid()` (MEDIUM — defense in depth)

4. **Unsafe Code Cleanup** ✓ COMPLETE
   - [x] LRU cache iterator has proper `// SAFETY:` documentation (`common/src/lru.rs:271-280`)
   - [x] Add `#![deny(unsafe_code)]` to crypto crates (10/10 crates complete)
   - Note: LRU unsafe is sound with documented invariants; consider `lru` crate in future

5. **Rate Limiting & DoS Protection** ✓ COMPLETE
   - [x] Wallet decryption rate limiting with exponential backoff (`botho-wallet/src/storage.rs` DecryptionRateLimiter)
   - [x] Per-peer rate limiting on gossipsub messages (`network/discovery.rs`)
   - [x] Per-IP connection rate limiting, max 10/IP (`network/connection_limiter.rs`)
   - [x] RPC rate limiting per API key (`rpc/auth.rs`)
   - [x] PoW challenge for new peer connections (`docs/design/pow-connection-challenge.md` — Implemented)

6. **Code Hygiene** — MEDIUM PRIORITY (moved from HIGH)
   - [ ] Migrate ~905 `println!` statements to `tracing` spans
   - [x] SCP unwraps reviewed — all in test code, acceptable
   - [ ] Add `#![deny(clippy::print_stdout)]` to all library crates

### Medium Priority (30 Days)

7. **Transaction Validation**
   - [ ] Add within-tx key image collision check
   - [x] Cluster wealth tracking: fee enforcement now uses the ledger's global `cluster_wealth_db` (2026-06-11; was per-tx output value, defeating Sybil/split resistance)
   - [ ] Add dust threshold for minimum output amounts

8. **Dependency Hygiene**
   - [ ] Create `deny.toml` for automated security scanning
   - [ ] Fix yanked dependencies (futures-util, block-buffer)
   - [ ] Update `clap` to fix unsound `anstream`

9. **Documentation & Standards**
   - [x] Standardize unit naming — unified all amounts to a single base unit (picocredits) end-to-end in #694/#712
   - [ ] Clarify block timing (60s vs 5-40s dynamic)
   - [ ] Document LION rejection sampling margin justification

---

## Infrastructure & Operations

### Performance & Benchmarking (Required for v0.2.0)

- [ ] Define TPS targets (current: unmeasured, target: 100+ tx/s at ring-20)
- [ ] Add `criterion` benchmarks for:
  - [ ] CLSAG signing/verification
  - [ ] LION signing/verification
  - [ ] Block validation
  - [ ] Mempool insertion/eviction
- [ ] Add benchmark regression CI step (fail if >10% regression)
- [ ] Profile memory usage under load (target: <4GB for full node)
- [ ] Measure initial sync time (baseline for compact block work)
- [ ] Add `perf` flamegraph generation script

### Observability Stack (Required for Production)

- [ ] Add Prometheus metrics endpoint (`:9090/metrics`)
  - Peer count, mempool size, block height, TPS, validation latency
  - Consensus round duration, nomination count
- [ ] Add OpenTelemetry tracing for consensus messages
- [ ] Define alert thresholds:
  - Peer count < 3: CRITICAL
  - Block height stale > 10 min: CRITICAL
  - Mempool > 900: WARNING
  - Validation latency > 500ms: WARNING
- [ ] Create Grafana dashboard (commit to `monitoring/`)
- [ ] Add `/health` and `/ready` endpoints for load balancers

### E2E & Integration Testing (Required for v0.2.0)

- [ ] Add `botho-testnet` binary for local multi-node simulation
- [ ] Create integration tests:
  - [ ] 5-node network achieves consensus within 2 minutes
  - [ ] Transaction propagates to all nodes within 5 seconds
  - [ ] Node crash during consensus, network continues
  - [ ] Node rejoins after crash, syncs correctly
- [ ] Create chaos tests:
  - [ ] Network partition (split-brain), heals correctly
  - [ ] 50% packet loss, consensus still progresses
- [ ] Create load tests:
  - [ ] Sustained 50 tx/s for 1 hour, no memory leak
  - [ ] Mempool stress: 10,000 pending transactions
- [ ] Document test scenarios in `tests/e2e/README.md`

### Upgrade & Migration Strategy (Required for v0.2.0)

- [ ] Define hard fork vs soft fork policy
- [ ] Implement version negotiation in P2P handshake
- [ ] Add upgrade notification via gossipsub announcement topic
- [ ] Document rollback procedures for failed upgrades
- [ ] Add feature flags for staged rollouts
- [ ] Define backward compatibility guarantees (N-1 version support)
- [ ] Create `UPGRADING.md` migration guide template

### Reproducible Builds (Required for v1.0.0)

- [ ] Add deterministic build script (`scripts/build-release.sh`)
- [ ] Document build environment (Rust version, OS, compiler flags)
- [ ] Add binary hash verification in release notes
- [ ] Set up reproducible-builds.org verification
- [ ] Consider GPG signing of release binaries

---

## Remaining Work

### Medium Priority

1. **Web Dashboard Polish**
   - [x] Wallet page: Balance, transaction history, send modal
   - [x] Minting page: Minting controls with SCP visualization
   - [x] Network page: Interactive SCP consensus visualization
   - [x] Ledger page: Block explorer (desktop wallet)
   - [x] BIP39 mnemonic generation with optional password encryption
   - [ ] Real-time updates via WebSocket/SSE
   - [ ] Mobile responsiveness improvements

2. **Transaction Size Limits** ✓ COMPLETE
   - MAX_TRANSACTION_SIZE (100KB), MAX_BLOCK_SIZE (20MB), MAX_SCP_MESSAGE_SIZE (1MB)
   - Size checked before deserialization in gossip handler
   - gossipsub max_transmit_size configured at libp2p level

3. **Add Memo Field to TxOutput** ✓ COMPLETE
   - Botho's TxOutput now supports encrypted memos
   - Memo fee system is wired into mempool validation
   - Tasks:
     - [x] Add `e_memo: Option<EncryptedMemo>` to `TxOutput` in `botho/src/transaction.rs`
     - [x] Define `EncryptedMemo` type (66 bytes: 2-byte type + 64-byte encrypted payload)
     - [x] Update serialization/deserialization (bincode-compatible)
     - [x] Add memo creation helpers (`MemoPayload::destination()`, `encrypt()`)
     - [x] Wire memo counting into mempool validation
     - [x] Add `--memo` flag to `botho send` CLI
   - Implementation notes:
     - Uses AES-256-CTR encryption with HKDF-SHA512 key derivation
     - Shared secret: `create_shared_secret(recipient_view_key, tx_private_key)`
     - Recipient decrypts using: `create_shared_secret(output_public_key, view_private_key)`
     - Compatible with existing fee system in `bth-cluster-tax`

4. **Wallet PQ Integration** ✓ COMPLETE
   - [x] Full PQ transaction building (UTXO selection, dual signing)
   - [x] Stealth address output scanning with proper key recovery
   - [x] `pq_tx_submit` RPC endpoint for quantum-private transactions
   - [x] Extended OwnedUtxo with target_key, public_key, subaddress_index
   - [ ] Show transaction type in history (future enhancement)
   - Implementation notes:
     - `TransactionBuilder::build_pq_transfer()` creates QuantumPrivateTransaction
     - Dual signatures: Schnorr + ML-DSA-65 for each input
     - Bridge mode: Classical UTXOs derive PQ secrets via HKDF
     - `WalletScanner` uses proper stealth address detection

5. **PQ Security Hardening** ✓ COMPLETE
   - [x] Unified Schnorr implementations (consistent `b"botho-tx-v1"` domain separator)
   - [x] Classical/PQ layer binding (ephemeral key derived from random + shared_secret)
   - [x] BIP39 passphrase support for PQ key derivation (PBKDF2-HMAC-SHA512)
   - Implementation notes:
     - `quantum_private_validate.rs` now uses `verify_schnorrkel` instead of custom verification
     - `QuantumPrivateTxOutput::new()` binds layers via HKDF: `k = HKDF(random || pq_shared_secret)`
     - `QuantumSafeAccountKey::from_mnemonic_with_passphrase()` uses proper 64-byte BIP39 seed

### Lower Priority

6. **Dependency Modernization**
   - [ ] `slog` → `tracing` (botho/ migrated, inherited crates remain)
   - [x] `lmdb-rkv` removed (unused inherited crates deleted, botho uses `heed`)

7. **Fee Estimation API** ✓ COMPLETE
   - [x] `estimateFee` / `tx_estimateFee` RPC method implemented
   - [x] Returns: minimumFee, feeRateBps, recommendedFee, highPriorityFee
   - [x] `botho send` shows fee breakdown (type, rate, memo surcharge)

---

## Documentation

### Critical: Parameter Inconsistencies ✓ FIXED

- [x] **Sync minting.md with current monetary policy**
  - Fixed block time (20s → 60s)
  - Fixed total supply (~18M → ~100M BTH)
  - Fixed tail emission (0.6 → ~4.76 BTH/block)
  - Fixed halving period (4y → 2y)
  - Fixed fee destination (to minter → burned)
- [x] Fixed desktop wallet minting page (20s → 60s block time)
- [x] Fixed getting-started.md (Rust version 1.70 → 1.83, correct git URL)
- [x] Fixed configuration.md (added RPC port, CORS, correct ports)

### New Documentation Created

- [x] `docs/api.md` — Complete JSON-RPC and WebSocket API reference
- [x] `docs/operations/troubleshooting.md` — Common issues and solutions
- [x] Updated `docs/README.md` and main `README.md` with new doc links

### Tier 1: Clarity & Onboarding ✓ COMPLETE

- [x] Create `docs/FAQ.md` — Frequently asked questions for newcomers
- [x] Create `docs/concepts/comparison.md` — Why Botho vs Monero, Zcash, Bitcoin
- [x] Create `docs/glossary.md` — Define technical terms (stealth address, ring signature, SCP, cluster tags, etc.)

### Tier 2: Developer Experience ✓ COMPLETE

- [x] Create `docs/developer-guide.md` — Build your first app on Botho (JS, Python, Rust examples)
- [x] Add RPC examples to `docs/api.md` — curl examples included
- [x] Create `docs/testing.md` — How to run and write tests

### Tier 3: Operations & Security ✓ COMPLETE

- [x] Create `docs/operations/deployment.md` — systemd, Docker, nginx, monitoring, HA setup
- [x] Create `docs/concepts/security.md` — Key management, threat model, best practices
- [x] Create `docs/operations/backup.md` — Wallet backup and recovery procedures

### Tier 4: Ecosystem Growth ✓ COMPLETE

- [x] Create `docs/exchange-integration.md` — Exchange listing guide with deposit/withdrawal handling
- [x] Create `docs/merchant-guide.md` — Merchant acceptance guide for e-commerce and POS

### Structural Improvements

- [x] Docs landing page on botho.io with navigation
- [ ] Add "Concepts" section — visual explainers for stealth addresses, ring sigs, SCP
- [ ] Add diagrams — transaction flow, fee calculation, consensus visualization
- [ ] Version docs to match releases

---

## Post-Quantum: Future Phases

### Phase 8: Lattice Ring Signatures (Research) — FEASIBILITY CONFIRMED

**Status:** Research confirms PQ ring signatures are viable for Botho. Awaiting mature implementations.

#### Feasibility Analysis (Dec 2024)

We analyzed the impact of integrating lattice-based ring signatures. Key findings:

**Transaction Size Comparison:**

| Transaction Type | Output | Input (ring-11) | Typical Tx (2-in, 2-out) |
|-----------------|--------|-----------------|--------------------------|
| Classical (current) | 72 B | ~1 KB | ~2.1 KB |
| PQ no-ring (current) | 1,160 B | 3,409 B | ~9.1 KB |
| PQ + Lion ring-11 | 1,160 B | ~12 KB | **~26 KB** |

**Blockchain Growth at Bitcoin-Scale (50% PQ mix):**

| Year | Tx/Day | Chain Size | Storage Cost |
|------|--------|------------|--------------|
| Y5 | 50K | 285 GB | $1.48/year |
| Y10 | 400K | 3.1 TB | $7.13/year |
| Y15 | 500K | 9.3 TB | $10.23/year |

**Verdict:** 15x larger than Bitcoin but economically negligible. Storage costs ~$10/year.

**SCP Consensus Impact:** None. SCP messages contain 41-byte tx hashes, not full transactions.
Validation overhead is 3x slower but uses only 13% of 5-second slot budget.

**Bandwidth Considerations:**
- Daily sync: 7 GB/day (10 min at 100 Mbps) ✓
- Initial sync: 8 days at 100 Mbps (vs Bitcoin's 13 hours)
- Mitigation: UTXO snapshots, compact block relay

#### Candidate Schemes

| Scheme | Size/Member | Notes | Paper |
|--------|-------------|-------|-------|
| [Lion (2025)](https://link.springer.com/chapter/10.1007/978-981-95-3540-8_17) | ~1.07 KB | Generic lattices, best security | ICICS 2025 |
| [Raptor](https://link.springer.com/chapter/10.1007/978-3-030-21568-2_6) | ~1.3 KB | First practical impl, NTRU-based | ACNS 2019 |
| [MatRiCT+](https://eprint.iacr.org/2019/1287) | Full RingCT | Complete protocol, 23ms verify | IEEE S&P 2022 |
| [2024 Efficient LRS](https://eprint.iacr.org/2024/553.pdf) | 32B pubkeys | 50% smaller than MatRiCT | ePrint 2024 |

#### Alternative: Zcash-Style STARKs

| Approach | Proof Size | Anonymity Set | Quantum Safe |
|----------|------------|---------------|--------------|
| PQ Ring Sigs (Lion) | ~12 KB/input | Ring of 11 | ✓ (lattice) |
| zk-STARKs | 50-200 KB/tx | Entire pool | ✓ (hash-based) |

STARKs offer unlimited anonymity but require architectural overhaul. Ring signatures
fit our existing model with acceptable size increase.

#### Implementation Path

1. **Now:** Current PQ transactions (quantum-safe, no ring privacy)
2. **2025-2026:** Monitor Lion/MatRiCT+ implementations for maturity
3. **Prototype:** Integrate lattice ring sig library when stable
4. **Hybrid:** Support both PQ-no-ring and PQ+ring transaction types
5. **Infrastructure:** Add compact block relay and UTXO snapshots

### Phase 9: Full PQ Privacy (Future)

| Feature | Classical | PQ Status |
|---------|-----------|-----------|
| Stealth addresses | ECDH | ML-KEM ✓ (done) |
| Spend signatures | Schnorr | ML-DSA ✓ (done) |
| Ring signatures | MLSAG | Lion/MatRiCT+ (research) |
| Amount hiding | Pedersen | Lattice commits (research) |
| Key images | Curve hash | Tied to ring sigs |

### Open Questions

1. **PQ Ring Integration**: Lion appears most promising. Need reference implementation.
2. **PQ Amount Hiding**: Pedersen commitments are ECDLP-based. MatRiCT+ includes lattice commitments.
3. **Address Size**: PQ addresses are ~4.4KB. Options: QR codes, address registry, hybrid derivation.
4. **Compact Blocks**: Required for 26 KB transactions. Implement before PQ rings.

### Classical → PQ Migration Path

User migration from classical to post-quantum addresses:

- [ ] Document user migration flow in `docs/concepts/pq-migration.md`
- [ ] Add wallet command: `botho wallet migrate-to-pq`
  - Generates new PQ address from existing seed
  - Sweeps all UTXOs to new PQ address
  - Preserves transaction history
- [ ] Create migration guide for existing users
- [ ] Address size solutions:
  - [ ] Implement Base58Check encoding for ~4.4KB addresses
  - [ ] Add QR code generation for address sharing
  - [ ] Consider address registry service (optional, centralized convenience)
  - [ ] Explore BIP-32-style HD derivation for PQ keys
- [ ] Add deprecation warnings for classical addresses (future)

---

## Version Roadmap

```
v0.1.0-beta  ← Current (Final Hardening)
├── Core functionality complete
├── PQ crypto working
├── Single seed node (seed.botho.io)
├── CLI wallet operational
├── ✅ All 3 CRITICAL issues resolved (Cycle 3)
└── ⚠️ 1 HIGH issue remaining (wallet rate limiting)

v0.1.x (security patches) — ✅ COMPLETE
├── ✅ Fix wallet mnemonic zeroization (CRITICAL) — DONE
├── ✅ Fix Tauri wallet architecture (CRITICAL) — DONE
├── ✅ Update ring dependency (CRITICAL) — DONE (0.17.14)
├── ✅ Add test mnemonic detection (HIGH) — DONE
├── ✅ SCP panics reviewed (HIGH) — NO ISSUE (test code only)
├── ✅ LRU unsafe documented (HIGH) — DONE
├── ✅ Crypto deny(unsafe_code) (MEDIUM) — DONE (10/10)
├── ✅ Wallet decryption rate limiting (HIGH) — DONE (exponential backoff)
├── ✅ /health and /ready endpoints — DONE (rpc/mod.rs)
└── ✅ Prometheus metrics endpoint — DONE (rpc/metrics.rs)

v0.1.y (economic mechanism, 2026-06-11) — ✅ IMPLEMENTED, CONSENSUS-BREAKING
├── ✅ Cluster-tilted lottery selection (split-invariant payout)
├── ✅ Proposer/validator candidate-set unification (latent fork bug fixed)
├── ✅ Integer fixed-point lottery draw, fee curve, difficulty adjustment
├── ✅ Emission routing: 0% bootstrap → +10pp/halving → 50% cap, carryover pool
├── ✅ Spend-time cluster demurrage (2%/yr at factor 6 from epoch 1)
├── ✅ Adversarial validation: Δgini > 0.05 in gamed equilibrium (issue #314)
└── ⚠️ Requires coordinated testnet reset before next deploy

v0.2.0 (hardened beta)
├── All Critical/High issues resolved
├── 3+ consecutive clean internal audits
├── deny.toml dependency policy
├── Performance benchmarks established and passing
├── E2E test suite passing (5-node consensus)
├── Observability stack operational
├── Upgrade/migration strategy documented
├── Multiple seed nodes (3 regions)
└── Mobile wallet (see breakdown below)

v0.3.0 (ecosystem)
├── Exchange integration tested with 2+ partners
├── Compact block relay implemented
├── UTXO snapshots for fast initial sync
├── Address registry or QR-based PQ address sharing
├── Formal protocol specification published
└── Community governance proposal process (BIP-style)

v1.0.0 (production)
├── External security audit passed (all findings resolved)
├── Reproducible builds verified
├── 6+ months stable mainnet operation
├── Community governance active
├── Full documentation with versioning
└── Binary signing and release verification
```

### Mobile Wallet Breakdown (v0.2.0)

| Task | Platform | Status |
|------|----------|--------|
| Choose framework | Both | [ ] React Native vs Flutter vs Native |
| iOS app shell | iOS | [ ] Basic structure with Keychain |
| Balance & history view | iOS | [ ] Read-only wallet functionality |
| QR code scanning | iOS | [ ] Address input via camera |
| Send flow | iOS | [ ] Biometric confirmation required |
| TestFlight beta | iOS | [ ] Internal testing release |
| Android parity | Android | [ ] (v0.3.0) Full feature parity |

### Bridge Service (Needs Scoping)

The plan mentions updating `ethers`/`alloy` but bridge architecture is undefined:

- [ ] Document bridge architecture (target chain: Ethereum? BSC? Multi-chain?)
- [ ] Define trust model (federated signers? MPC? trustless with ZK proofs?)
- [ ] Separate security audit for bridge (distinct attack surface)
- [ ] Rate limit bridge transactions
- [ ] Add bridge monitoring and alerting

---

## Deployment: Pending Items

### Seed Node (seed.botho.io)

- [x] EC2 instance running (i-03f2b4b35fa7e86ce, t3.large, 98.95.2.200)
- [x] Peer ID: 12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ
- [x] Ports open: 7100 (gossip), 7101 (RPC)
- [ ] CloudWatch monitoring configured
- [ ] Verify discoverability from external network

### Web (botho.io)

- [x] Cloudflare Pages deployed (botho-6cu.pages.dev)
- [x] Custom domain configured
- [x] SSL active

### Future Scaling

Add regional seed nodes when network grows:
- `seed-us.botho.io` (US-East)
- `seed-eu.botho.io` (EU-West)
- `seed-ap.botho.io` (AP-Southeast)

### Disaster Recovery

- [ ] Automated daily backup for seed node ledger (S3 snapshots)
- [ ] Seed node failover procedure:
  - [ ] DNS failover to secondary seed (Route53 health checks)
  - [ ] Document manual failover runbook
- [ ] Emergency rollback procedure for bad releases:
  - [ ] Keep N-2 binaries available for download
  - [ ] Document rollback steps in `UPGRADING.md`
- [ ] Define RTO/RPO targets:
  - RTO (Recovery Time Objective): < 1 hour
  - RPO (Recovery Point Objective): < 5 minutes (last confirmed block)

### Network Bootstrap Strategy

- [ ] Implement DNS seed discovery (`seeds.botho.io` TXT records)
- [ ] Add peer exchange protocol (PEX) for decentralized discovery
- [ ] Define bootstrap node diversity requirements (min 3 geographic regions)
- [ ] Add fallback to hardcoded seed list if DNS fails

---

## Testing & Security Auditing

### Test Infrastructure Complete

- [x] Fuzz testing with cargo-fuzz for deserialization
  - 5 fuzz targets: Transaction, PQ Transaction, Block, PQ Keys, Network Messages
  - Located in `fuzz/` directory with README instructions
- [x] Property-based testing for crypto operations
  - 15 proptest properties for ML-KEM, ML-DSA, and key derivation
  - Located in `crypto/pq/tests/proptest_pq.rs`
- [x] Cross-implementation compatibility tests (botho vs transaction/core PQ types)
  - 14 compatibility tests verifying type consistency
  - Located in `botho/tests/pq_compatibility.rs`

### Internal Audit Process Established

- [x] Created `AUDIT.md` — 10-section security checklist
- [x] Created `audits/` directory with template and process docs
- [x] Completed 2 full internal audit cycles (2025-12-30)
- [ ] 3+ consecutive clean audits required before external audit
- [ ] External security audit (required before v1.0)

### Audit History

| Date | Cycle | Critical | High | Status |
|------|-------|----------|------|--------|
| 2026-01-03 | 5 | 0 | 0 | Clean (6 Medium, 5 Low) |
| 2026-01-03 | 4 | 0 | 0 | Clean (6 Medium, 5 Low) |
| 2026-01-03 | 3 | 0 | 5 | Issues Found |
| 2025-12-30 | 2 | 3 | 7 | Issues Found |
| 2025-12-30 | 1 | 1 (fixed) | 1 | Issues Found |

**Cycle 5 Notes (authoritative):** 0 Critical, 0 High. Validates Onion Gossip
Phase 1. Notable Medium since resolved: f64 in consensus fee validation
(fixed 2026-06-11 with integer sigmoid; difficulty adjustment also converted),
cluster wealth hardcoded to 0 in mempool (fixed 2026-06-11 with global
cluster_wealth_db enforcement).

**Cycle 6 (REQUIRED before external audit):** the 2026-06-11 consensus
changes — cluster-tilted lottery + candidate-set unification, integer draw,
emission routing with carryover pool, spend-time demurrage, fixed-point
fee/difficulty math — have not yet been through an audit cycle.
