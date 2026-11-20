# Seed Node Ledger Backup

Automated daily backup of the Botho seed node LMDB ledger to S3.

## Features

- Daily automated backups via systemd timer
- Compressed with zstd for efficient storage
- Server-side encryption (SSE-S3)
- 30-day retention policy
- Downloaded archive SHA-256, ledger schema, network genesis and tip verification
- CloudWatch monitoring for failures

## Files

| File | Description |
|------|-------------|
| `backup-ledger.sh` | Main backup script |
| `setup-backup.sh` | One-time setup (installs deps, creates bucket, enables timer) |
| `create-backup-alarms.sh` | Create CloudWatch alarms for monitoring |
| `botho-backup.service` | systemd service unit |
| `botho-backup.timer` | systemd timer (daily at 2 AM UTC) |
| `backup.env.example` | Example environment configuration |

## Quick Start

```bash
# On the seed, install the matching Botho release with the ledger backup command and AWS CLI.
sudo env BOTHO_INSTANCE_ID=i-0123456789abcdef0 ./setup-backup.sh my-botho-backups us-east-1

# Use the same metric identity and region in the alarm command printed by setup.
./create-backup-alarms.sh i-0123456789abcdef0 arn:aws:sns:us-east-1:123456789:botho-ops
```

Setup detects the packaged seed ledger at `/home/ubuntu/.botho/<network>/ledger` and the legacy directory `/var/lib/botho/ledger`. Set `BOTHO_LEDGER_PATH` when both contain databases or the ledger is elsewhere. To change the service mount, rerun setup with the new path. A mainnet installation also needs `BOTHO_NETWORK=mainnet BOTHO_ENABLE_MAINNET=1`.

## Manual Backup

```bash
# Run backup manually
sudo systemctl start botho-backup

# Dry run with the service's settings
sudo bash -c 'set -a; . /etc/botho/backup.env; exec /opt/botho/infra/backup/backup-ledger.sh --dry-run'
```

## Verification

```bash
# Verify latest backup integrity
sudo bash -c 'set -a; . /etc/botho/backup.env; exec /opt/botho/infra/backup/backup-ledger.sh --verify-only'

# List backups in S3
aws s3 ls s3://your-bucket/ledger-backups/

# Check backup logs
journalctl -u botho-backup -n 50
```

## Restore Procedure

See [docs/seed-node-backup.md](../../docs/operations/seed-node-backup.md) for full restore documentation.

The archive contains the committed `ledger/data.mdb`. Botho recreates its lock file on the restore host. The recovery runbook verifies the selected archive in a staging directory before taking the seed offline.

## Documentation

See [docs/seed-node-backup.md](../../docs/operations/seed-node-backup.md) for:
- Detailed restore procedures
- RPO/RTO analysis
- Disaster recovery scenarios
- Verification test procedures
