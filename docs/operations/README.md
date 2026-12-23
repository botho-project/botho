# Botho Operations

This section covers running, maintaining, and operating Botho nodes.

## Configuration & Deployment

| Document | Description |
|----------|-------------|
| [Configuration](configuration.md) | Complete configuration reference |
| [Deployment](deployment.md) | Production deployment (systemd, Docker) |
| [Mainnet Readiness](mainnet-readiness.md) | Pre-mainnet engineering and operational readiness gates |
| [Bounded Testnet Minting](bounded-testnet-minting.md) | `--testnet-mint-until` temporary balance-pause override |
| [Testnet relaunch, 2026-12-23](testnet-relaunch-2026-12-23.md) | New chain on protocol 10, faucet check and rollback |
| [Testnet redeployment, 2026-09-21](testnet-redeployment-2026-09-21.md) | Pinned fleet rollout, TLS renewal repair and live payment evidence |
| [Reproducible Builds](reproducible-builds.md) | Verify binary integrity |
| [Protocol Obfuscation](protocol-obfuscation.md) | Pluggable transports for DPI resistance |
| [Self-Hosted Operator Dashboard](self-hosted-operator-dashboard.md) | Build, verify, and self-host the `/operator` dashboard |

## Monitoring & Performance

| Document | Description |
|----------|-------------|
| [Monitoring](monitoring.md) | Metrics, alerting, and dashboards |
| [Overnight Payments — 2026-09-21](testnet-overnight-2026-09-21.md) | Bounded six-hour payment schedule and fleet stability evidence |
| [72-hour x-series testnet campaign](testnet-stress-controller.md#degrade-phase-plan-x-series) | Isolated five-validator campaign, rehearsal, workload and recovery criteria. [Qualification tracker](https://github.com/botho-project/botho/issues/1576) |
| [September 22 three-day stress design](testnet-stress-program.md) | Original protocol-6 schedule, budgets and acceptance gates |
| [Memory Budget](memory-budget.md) | Memory tuning and optimization |
| [Sustained Memory Qualification](sustained-memory-qualification.md) | Long-horizon RSS and LMDB memory qualification |
| [Performance](phase2_performance.md) | Performance benchmarks and tuning |
| [Adversarial Fee Tests](adversarial-fee-tests.md) | Fee-floor and downgrade-charge adversarial regression suite |
| [Stress Wallet Adapter](stress-wallet-adapter.md) | `botho-stress-wallet` JSON adapter for stress campaigns |

## Backup & Recovery

| Document | Description |
|----------|-------------|
| [Backup](backup.md) | Wallet backup procedures |
| [Disaster Recovery](disaster-recovery.md) | Recovery procedures and RTO/RPO |
| [Seed Node Backup](seed-node-backup.md) | Seed node specific backup |
| [Troubleshooting](troubleshooting.md) | Common issues and solutions |

## Runbooks

Emergency response procedures:

| Runbook | Scenario | Priority |
|---------|----------|----------|
| [Seed Node Recovery](runbooks/seed-node-recovery.md) | Seed node failure | Critical |
| [Database Corruption](runbooks/database-corruption.md) | LMDB corruption | High |
| [Key Compromise](runbooks/key-compromise.md) | Suspected key leak | Critical |
| [Network Partition](runbooks/network-partition.md) | Network isolation | High |
| [Quorum Edit Recovery](runbooks/quorum-edit-recovery.md) | Liveness stall after an operator-signed quorum edit; key rotation/revocation | High |
| [Bridge Order Engine Recovery](runbooks/bridge-order-engine-recovery.md) | Bridge service outages, stuck orders, peg drift, signer/key incidents | High |

## Related

- [Security Guide](../concepts/security.md) - Security best practices
- [Getting Started](../getting-started.md) - Initial setup
