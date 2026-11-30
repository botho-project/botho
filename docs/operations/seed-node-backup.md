# Seed Node Backup & Recovery

Automated backup and disaster recovery for Botho seed node ledger data.

## Overview

The seed node maintains the authoritative copy of the blockchain ledger. This guide covers:
- Automated daily backups to S3
- Recovery Point Objective (RPO): 24 hours
- Recovery Time Objective (RTO): < 1 hour
- Backup verification procedures

## Backup Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                        Seed Node                                 │
│  ┌──────────────┐    ┌──────────────┐    ┌──────────────┐       │
│  │ LMDB Ledger  │───>│ backup-ledger│───>│    zstd      │       │
│  │ seed data    │    │    .sh       │    │ compression  │       │
│  │ directory    │    └──────────────┘    └──────┬───────┘       │
│  └──────────────┘                               │               │
└─────────────────────────────────────────────────│───────────────┘
                                                  │
                                                  ▼
┌─────────────────────────────────────────────────────────────────┐
│                         AWS S3                                   │
│  ┌──────────────────────────────────────────────────────────┐   │
│  │ s3://bucket/ledger-backups/                              │   │
│  │   ├── ledger_20241230_020000.tar.zst                     │   │
│  │   ├── ledger_20241231_020000.tar.zst                     │   │
│  │   └── ...                                                │   │
│  │                                                          │   │
│  │ Features:                                                │   │
│  │   • SSE-S3 encryption at rest                            │   │
│  │   • 30-day lifecycle policy                              │   │
│  │   • Versioning enabled                                   │   │
│  │   • Public access blocked                                │   │
│  └──────────────────────────────────────────────────────────┘   │
└─────────────────────────────────────────────────────────────────┘
```

## What Gets Backed Up

| Item | Path | Size | Notes |
|------|------|------|-------|
| Ledger Database | `BOTHO_LEDGER_PATH` from `/etc/botho/backup.env` | ~1-50 GB | Committed LMDB data file (`data.mdb`) |

**Not backed up** (can be regenerated):
- Configuration files (contain secrets - back up separately)
- Log files
- Peer connection cache

## Setup

### Prerequisites

- AWS CLI configured with appropriate IAM permissions
- Botho release with `ledger backup` and `ledger verify`, GNU tar, zstd, sha256sum and Python 3
- sudo access on seed node
- S3 bucket (or permissions to create one)

### Daily backup and verification permissions

```json
{
    "Version": "2012-10-17",
    "Statement": [
        {
            "Effect": "Allow",
            "Action": [
                "s3:PutObject",
                "s3:GetObject",
                "s3:ListBucket"
            ],
            "Resource": [
                "arn:aws:s3:::your-backup-bucket",
                "arn:aws:s3:::your-backup-bucket/*"
            ]
        },
        {
            "Effect": "Allow",
            "Action": [
                "cloudwatch:PutMetricData"
            ],
            "Resource": "*",
            "Condition": {
                "StringEquals": {
                    "cloudwatch:namespace": "Botho/SeedNode"
                }
            }
        }
    ]
}
```

Bucket creation and configuration during setup use the installer’s credentials. For point-in-time recovery, the recovery role also needs `s3:ListBucketVersions` on the bucket and `s3:GetObjectVersion` on the backup objects. S3 retains older versions when versioning was enabled at the time of the write. Setup enables versioning on a newly created bucket. Check an existing bucket with `aws s3api get-bucket-versioning --bucket "$BOTHO_BACKUP_BUCKET"`. The configured lifecycle rule expires noncurrent backup versions after seven days. [S3 version deletion](https://docs.aws.amazon.com/AmazonS3/latest/userguide/DeletingObjectVersions.html) [GetObject permissions](https://docs.aws.amazon.com/cli/latest/reference/s3api/get-object.html) [ListObjectVersions permissions](https://docs.aws.amazon.com/cli/latest/reference/s3api/list-object-versions.html)

### Installation

```bash
# Clone repository or copy scripts
cd /opt/botho

# Run setup (creates bucket, configures timer)
sudo env BOTHO_INSTANCE_ID=i-0123456789abcdef0 ./infra/backup/setup-backup.sh my-botho-backups us-east-1

# Set SNS_TOPIC_ARN to this seed's notification topic in us-east-1.
./infra/backup/create-backup-alarms.sh \
    i-0123456789abcdef0 \
    "$SNS_TOPIC_ARN" \
    us-east-1
```

The packaged seed uses `/home/ubuntu/.botho/<network>/ledger`. Setup also recognizes the legacy `/var/lib/botho/ledger`. If both contain databases, or your seed uses a different location, pass `BOTHO_LEDGER_PATH` explicitly to setup. The installer sets the service mount and the backup configuration together. For a mainnet seed, pass both `BOTHO_NETWORK=mainnet` and `BOTHO_ENABLE_MAINNET=1` to setup.

### Verify Installation

```bash
# Check timer is enabled
systemctl status botho-backup.timer

# Check configuration
cat /etc/botho/backup.env

# Test backup (dry run)
sudo bash -c 'set -a; . /etc/botho/backup.env; exec /opt/botho/infra/backup/backup-ledger.sh --dry-run'

# Run actual backup
sudo systemctl start botho-backup

# Check backup logs
journalctl -u botho-backup -n 50

# List backups in S3
aws s3 ls s3://your-bucket/ledger-backups/
```

---

## Recovery Procedures

### Scenario 1: Restore to Same Instance

**Use case**: Ledger corruption, accidental deletion, or rollback needed.

Run the following in a root shell. Use the bucket, prefix and exact archive key from the backup log. Stage on the ledger filesystem so both directory moves stay on the same volume.

```bash
set -euo pipefail
set -a
. /etc/botho/backup.env
set +a
: "${BOTHO_LEDGER_PATH:?Use the installed backup configuration}"
: "${BOTHO_BIN:=botho}" "${BOTHO_NETWORK:=testnet}"
key='ledger-backups/ledger_YYYYMMDD_HHMMSS_SUFFIX.tar.zst'
version_id=''  # Set to the recorded S3 version ID for point-in-time recovery.
# Set this from a trusted independent record of the intended backup tip.
: "${BOTHO_RESTORE_TIP_HASH:?Set the expected 64-digit checkpoint block hash}"
version_args=()
if [[ -n "$version_id" ]]; then version_args=(--version-id "$version_id"); fi
parent=$(dirname -- "$BOTHO_LEDGER_PATH")
stage=$(mktemp -d -- "$parent/.seed-restore.XXXXXXXX")
mkdir "$stage/ledger"
/opt/botho/infra/backup/backup-ledger.sh --restore-to "$stage/ledger/data.mdb" \
    --key "$key" "${version_args[@]}" --verify-hash "$BOTHO_RESTORE_TIP_HASH"
```

Compare the printed height and tip hash with a trusted checkpoint at the same height. Set `unit` to the installed seed unit. The packaged unit is `botho-seed.service`. Some deployments install it as `botho.service`.

```bash
unit=botho-seed.service
test "$(systemctl show --property=LoadState --value "$unit")" = loaded
seed_user=$(systemctl show --property=User --value "$unit")
seed_user=${seed_user:-root}
seed_group=$(systemctl show --property=Group --value "$unit")
chown -R "$seed_user:${seed_group:-$(id -gn "$seed_user")}" "$stage/ledger"
systemctl stop "$unit"
if [[ -d "$BOTHO_LEDGER_PATH" ]]; then
    mv -- "$BOTHO_LEDGER_PATH" "$stage/previous-ledger"
fi
mv -- "$stage/ledger" "$BOTHO_LEDGER_PATH"
systemctl start "$unit"
journalctl -u "$unit" -n 50
```

Check RPC for the expected network, peers and advancing chain height. Retain `$stage/previous-ledger` until the seed catches up. To roll back, stop the service, move the restored ledger back under `$stage`, move `previous-ledger` into place and start the service.

### Scenario 2: Restore to New Instance

Install the matching Botho release and service unit. Copy the release’s `infra/backup/backup-ledger.sh` to `/opt/botho/infra/backup/backup-ledger.sh` with mode 0755. Restore the seed configuration, credentials, node identity and `/etc/botho/backup.env` from their separate backups. Check that the ledger path, binary, network and bucket in that file match the replacement host. Create the ledger parent directory, then follow the staging and activation steps above. After the restored seed starts, run backup setup to install its timer. Verify that other seeds recognize the returning peer and that it catches up with their chain.

### Scenario 3: Point-in-Time Recovery

Use the version ID from the verified backup log, or list the retained versions under the backup prefix. Run with the bucket and region from the seed's backup configuration.

```bash
aws s3api list-object-versions --bucket "$BOTHO_BACKUP_BUCKET" --region "${AWS_REGION:-us-east-1}" \
    --prefix "${BOTHO_BACKUP_PREFIX:-ledger-backups}/ledger_" \
    --query '{Archives: Versions[].[LastModified,Key,VersionId], DeleteMarkers: DeleteMarkers[].[LastModified,Key,VersionId]}' \
    --output json
```

Select the archive's key and version ID from `Archives`. A later delete marker can hide the key from ordinary listings. Use the selected values for `key` and `version_id` in Scenario 1. The command downloads that version once, checks its checksum when present and verifies the restored ledger's network, height and tip before publishing the data file. Older archives without a checksum still undergo ledger verification. Keep the active seed online until its trusted checkpoint matches the staged ledger.

---

## Verification

### Test backup integrity

On a separate host, configure the same bucket, prefix and network. The following command downloads the most recent ledger archive, checks its stored SHA-256 when present, extracts the data file and uses Botho to read the schema, tables, genesis, tip and the same monetary and emission-controller state required by node startup. Verification works without the original seed directory. A live backup verifies the copied LMDB transaction before publishing its local data file, then repeats the check on the download. To verify application history, reopen the restored node and compare the expected payment receipts and supply against the independent checkpoint.

```bash
sudo bash -c 'set -a; . /etc/botho/backup.env; exec /opt/botho/infra/backup/backup-ledger.sh --verify-only'
```

For the monthly recovery drill, start an isolated seed from the staged directory. Record the archive time, recovery time, trusted checkpoint and the first matching tip. A local restore measures the ledger step. The deployment RTO also includes host provisioning, identity recovery, peer discovery and catch-up.

### Isolated testnet drill, November 18, 2026

A Linux ARM64 seed on `3ddd3445` stayed online while `985c92ff` copied its ledger at height 8. The AWS CLI uploaded the 11,708-byte archive to a loopback S3 emulator and downloaded it again. The archive SHA-256 was `880254effbab21f318dc8e5e5c3c10c1126f96e5e6e83d61343cfa721c955a90`. A relay restored from the archive returned the same nine block records from genesis through height 8, supply totals and difficulty. The relay reopened that ledger on both binaries, including a rollback to `3ddd3445`.

A second restore on `985c92ff` took 2.896 seconds from the start of the object download to a matching tip at height 14 and a successful Prometheus scrape. Both nodes returned identical RPC block records for heights 0 through 14. Both processes ran on one isolated host. The deployment acceptance drill still needs the launch artifact, actual object storage, a replacement host and its production peer set.

---

## Monitoring

### CloudWatch Metrics

The backup script publishes these metrics to `Botho/SeedNode` namespace:

| Metric | Description | Unit |
|--------|-------------|------|
| `BackupSuccess` | 0 = failed, 1 = success | Count |
| `BackupDuration` | Time to complete backup | Seconds |
| `BackupSize` | Size of compressed backup | Bytes |

### CloudWatch Alarms

Setup records `BOTHO_INSTANCE_ID` in `/etc/botho/backup.env`. A fresh installation uses the seed's hostname by default. Rerunning setup keeps the recorded identity unless you supply a new one. Each seed in a Region needs a distinct value. Set `SNS_TOPIC_ARN` and use the command printed by setup with credentials that can create CloudWatch alarms.

The four alarm names begin with `botho-backup-<identity>-`. The command prints the exact names, including a shortened hash-based prefix for long hostnames. Reapplying the command updates that seed's alarms.

| Alarm suffix | Condition | Severity |
|-------|-----------|----------|
| `failed` | A reported backup failure in a one-minute period. Empty periods retain the alarm state. | Critical |
| `missing` | All 26 completed hourly periods lack a verified backup. A failed attempt counts as an hour without success if no other attempt succeeded in that hour. | Warning |
| `slow` | Reported duration exceeds 30 minutes. | Warning |
| `size-anomaly` | A verified archive is smaller than the configured floor. The default is 1 MiB. | Warning |

Small newly initialized ledgers can produce valid archives below 1 MiB. Set `BOTHO_BACKUP_MIN_BYTES` when running the alarm command to apply a floor measured for that seed. The backup job still verifies the downloaded archive. CloudWatch evaluates the 26-hour alarm hourly. [AWS alarm evaluation](https://docs.aws.amazon.com/AmazonCloudWatch/latest/monitoring/alarm-evaluation.html)

For installations with the four older shared alarm names, first create the four scoped alarms for **each** seed. In the same Region, check their metric dimensions, recent backup values and SNS actions. Then retire the old shared alarms through your usual monitoring change procedure.

### Check Backup Status

```bash
# View recent backup logs
journalctl -u botho-backup --since "24 hours ago"

# Check timer status
systemctl status botho-backup.timer

# List recent backups
aws s3 ls s3://your-bucket/ledger-backups/ | tail -10
```

---

## RPO/RTO Analysis

### Recovery Point Objective (RPO): 24 hours

- Backups run daily at 2:00 AM UTC
- Maximum data loss: ~24 hours of blockchain data
- Mitigation: Run more frequent backups if needed

### Recovery Time Objective (RTO): < 1 hour

| Step | Time Estimate |
|------|---------------|
| Detect failure | 5-15 min (via CloudWatch alarm) |
| Download backup | 5-20 min (depends on size) |
| Extract and restore | 5-15 min |
| Start and verify node | 5-10 min |
| **Total** | **20-60 minutes** |

### Improving RPO

For lower RPO (e.g., 6 hours):

```bash
# Edit timer to run every 6 hours
sudo systemctl edit botho-backup.timer

# Add override:
[Timer]
OnCalendar=
OnCalendar=*-*-* 00,06,12,18:00:00 UTC
```

---

## Troubleshooting

### Backup Fails: "AWS credentials not configured"

```bash
# Check AWS CLI configuration
aws sts get-caller-identity

# If not configured, run:
aws configure
# Or use instance profile (recommended for EC2)
```

### Backup cannot find the ledger

Check the directory containing the running seed's `data.mdb`. Rerun setup with that path so the systemd mount and the environment file agree. Supply the network and enablement variables for a mainnet seed.

```bash
sudo env BOTHO_LEDGER_PATH=/path/to/ledger ./infra/backup/setup-backup.sh your-bucket us-east-1
```

### Backup binary cannot open the live ledger

Set `BOTHO_BIN` in `/etc/botho/backup.env` to the seed release executable with `ledger backup` and `ledger verify`. Botho uses its own LMDB build and normal interprocess locks to take a consistent copy while the node is running. Set `BOTHO_NETWORK` to the seed's network and use the same mainnet enablement setting as the node when applicable.

### Restore permissions or database errors

For a permission error, check the owner and group of the staged ledger against the service account in the activation procedure. For an unreadable database, leave the current seed running while you stage and verify an earlier archive. If the restored node fails after activation, stop the seed and move the preserved `previous-ledger` back into place before restarting it.

---

## Security Considerations

### S3 Bucket Security

- Server-side encryption (SSE-S3) enabled
- Public access blocked
- Versioning enabled for accidental deletion protection
- Access limited via IAM policies

### Secrets Management

**Do NOT store in S3:**
- Private keys
- Mnemonic phrases
- API keys

These should be stored separately in:
- AWS Secrets Manager
- HashiCorp Vault
- Encrypted local backup (see [backup.md](backup.md))

### Access Control

Limit backup access to:
- Backup service account for uploads, listing and readback verification
- Recovery operators with read access to the selected objects and retained versions
- Emergency recovery account (full access)

---

## Related Documentation

- [Monitoring Guide](monitoring.md) — CloudWatch monitoring setup
- [Wallet Backup Guide](backup.md) — User wallet backup (mnemonic)
- [Security Guide](../concepts/security.md) — Complete security practices
- [Disaster Recovery](disaster-recovery.md) — Seed node operations
