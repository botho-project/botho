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

# Set SNS_TOPIC_ARN to this seed's notification topic before running the printed command.
./create-backup-alarms.sh i-0123456789abcdef0 "$SNS_TOPIC_ARN"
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

# Verify a specific retained version (with the seed backup environment loaded)
./backup-ledger.sh --verify-only --key "$backup_key" --version-id "$version_id"

# List backups in S3
aws s3 ls s3://your-bucket/ledger-backups/

# Check backup logs
journalctl -u botho-backup -n 50
```

## Restore Procedure

See [docs/seed-node-backup.md](../../docs/operations/seed-node-backup.md) for full restore documentation.

Use `--restore-to PATH --key KEY --version-id ID` to write a verified `data.mdb` in an existing staging directory. The destination must be a new file. The version ID is printed in the backup log for versioned objects. Add `--verify-hash HASH` with the tip from a trusted checkpoint to verify the selected history before publishing the staged ledger.

The archive contains the committed `ledger/data.mdb`. Botho recreates its lock file on the restore host. The recovery runbook verifies the selected archive in a staging directory before taking the seed offline.

## Documentation

See [docs/seed-node-backup.md](../../docs/operations/seed-node-backup.md) for:
- Detailed restore procedures
- RPO/RTO analysis
- Disaster recovery scenarios
- Verification test procedures
