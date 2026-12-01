#!/usr/bin/env bash
#
# Setup automated backup for Botho seed node
#
# This script:
#   1. Installs required dependencies
#   2. Configures S3 bucket with lifecycle policy
#   3. Installs and enables systemd timer
#
# Prerequisites:
#   - AWS CLI configured
#   - sudo access
#
# Usage:
#   sudo ./setup-backup.sh <s3-bucket-name> [region]
#
# Example:
#   sudo ./setup-backup.sh my-botho-backups us-east-1

set -euo pipefail

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

log_info() { echo -e "${GREEN}[INFO]${NC} $1"; }
log_warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }
log_error() { echo -e "${RED}[ERROR]${NC} $1"; }

# Validate arguments
if [[ $# -lt 1 ]]; then
    echo "Usage: sudo $0 <s3-bucket-name> [region]"
    echo ""
    echo "Arguments:"
    echo "  s3-bucket-name  S3 bucket for backups (will be created if doesn't exist)"
    echo "  region          AWS region (default: us-east-1)"
    exit 1
fi

# Check for root
if [[ $EUID -ne 0 ]]; then
    log_error "This script must be run as root (use sudo)"
    exit 1
fi

S3_BUCKET="$1"
AWS_REGION="${2:-us-east-1}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

log_info "Setting up Botho ledger backup"
log_info "S3 Bucket: $S3_BUCKET"
log_info "Region: $AWS_REGION"

botho_bin=$(command -v "${BOTHO_BIN:-botho}") || { log_error "Install the Botho node release first"; exit 1; }
"$botho_bin" ledger backup --help >/dev/null || { log_error "This Botho release needs the ledger backup command"; exit 1; }
botho_bin=$(realpath "$botho_bin")
network=${BOTHO_NETWORK:-testnet}
case "$network" in testnet|mainnet) ;; *) log_error "Expected BOTHO_NETWORK=testnet or mainnet"; exit 1 ;; esac

if [[ "$network" == mainnet && "${BOTHO_ENABLE_MAINNET:-}" != 1 ]]; then
    log_error "Use the same BOTHO_ENABLE_MAINNET=1 setting as the mainnet node"
    exit 1
fi

seed_ledger="/home/ubuntu/.botho/$network/ledger"
legacy_ledger=/var/lib/botho/ledger
ledger=${BOTHO_LEDGER_PATH:-}
if [[ -z "$ledger" ]]; then
    if [[ -f "$seed_ledger/data.mdb" && -f "$legacy_ledger/data.mdb" && ! "$seed_ledger" -ef "$legacy_ledger" ]]; then
        log_error "Found two ledgers. Set BOTHO_LEDGER_PATH to the running seed's ledger directory."
        exit 1
    elif [[ -f "$seed_ledger/data.mdb" ]]; then
        ledger=$seed_ledger
    else
        ledger=$legacy_ledger
    fi
fi
if [[ ! -f "$ledger/data.mdb" ]]; then
    log_error "Missing $ledger/data.mdb. Set BOTHO_LEDGER_PATH to the seed's populated ledger directory."
    exit 1
fi
if ! IFS= read -r -d '' ledger < <(realpath -ze -- "$ledger") || [[ "$ledger" == *[[:cntrl:]]* ]]; then
    log_error "The ledger directory must have a canonical path that can be written in a systemd unit."
    exit 1
fi
log_info "Backing up $network ledger at $ledger"

# Reinstall with the existing metric identity unless the operator supplies one.
# Let systemd read its EnvironmentFile with the same rules as the backup unit.
instance=${BOTHO_INSTANCE_ID:-}
if [[ -z "$instance" && -f /etc/botho/backup.env ]]; then
    # shellcheck disable=SC2016 # Expand the variable inside the transient unit.
    instance=$(systemd-run --quiet --pipe --wait --property=EnvironmentFile=/etc/botho/backup.env \
        /bin/sh -c 'printf "%s" "${BOTHO_INSTANCE_ID:-}"')
fi
instance=${instance:-$(hostname)}

# Step 1: Install dependencies
log_info "Installing dependencies..."
if command -v zstd >/dev/null && command -v python3 >/dev/null; then
    log_info "zstd and python3 already installed"
elif command -v apt &> /dev/null; then
    apt update
    apt install -y zstd python3
elif command -v yum &> /dev/null; then
    yum install -y zstd python3
elif command -v dnf &> /dev/null; then
    dnf install -y zstd python3
else
    log_warn "Unknown package manager. Please install zstd and python3 manually."
fi

# Step 2: Create S3 bucket if needed
log_info "Checking S3 bucket..."
if ! aws s3api head-bucket --bucket "$S3_BUCKET" --region "$AWS_REGION" 2>/dev/null; then
    log_info "Creating S3 bucket: $S3_BUCKET"
    aws s3api create-bucket \
        --bucket "$S3_BUCKET" \
        --region "$AWS_REGION" \
        --create-bucket-configuration LocationConstraint="$AWS_REGION" \
        2>/dev/null || aws s3api create-bucket --bucket "$S3_BUCKET" --region "$AWS_REGION"

    # Enable versioning for extra protection
    aws s3api put-bucket-versioning \
        --bucket "$S3_BUCKET" \
        --region "$AWS_REGION" \
        --versioning-configuration Status=Enabled
fi

# Step 3: Configure bucket encryption
log_info "Configuring bucket encryption..."
aws s3api put-bucket-encryption \
    --bucket "$S3_BUCKET" \
    --region "$AWS_REGION" \
    --server-side-encryption-configuration '{
        "Rules": [
            {
                "ApplyServerSideEncryptionByDefault": {
                    "SSEAlgorithm": "AES256"
                },
                "BucketKeyEnabled": true
            }
        ]
    }'

# Step 4: Configure lifecycle policy (30-day retention)
log_info "Configuring 30-day retention policy..."
aws s3api put-bucket-lifecycle-configuration \
    --bucket "$S3_BUCKET" \
    --region "$AWS_REGION" \
    --lifecycle-configuration '{
        "Rules": [
            {
                "ID": "DeleteOldBackups",
                "Status": "Enabled",
                "Filter": {
                    "Prefix": "ledger-backups/"
                },
                "Expiration": {
                    "Days": 30
                },
                "NoncurrentVersionExpiration": {
                    "NoncurrentDays": 7
                }
            }
        ]
    }'

# Step 5: Block public access
log_info "Blocking public access..."
aws s3api put-public-access-block \
    --bucket "$S3_BUCKET" \
    --region "$AWS_REGION" \
    --public-access-block-configuration '{
        "BlockPublicAcls": true,
        "IgnorePublicAcls": true,
        "BlockPublicPolicy": true,
        "RestrictPublicBuckets": true
    }'

# Step 6: Create configuration directory
log_info "Creating configuration..."
mkdir -p /etc/botho
mkdir -p /etc/systemd/system/botho-backup.service.d
python3 - "$S3_BUCKET" "$ledger" "$botho_bin" "$network" "$AWS_REGION" "$instance" <<'PY'
import os
import sys
import tempfile
from pathlib import Path

bucket, ledger, binary, network, region, instance = sys.argv[1:]

def publish(filename, contents, mode):
    path = Path(filename)
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as f:
        f.write(contents)
        os.fchmod(f.fileno(), mode)
    os.replace(f.name, path)

def quoted(value, escapes):
    return '"' + ''.join(('\\' if char in escapes else '') + char for char in value) + '"'

# backup.env is loaded by systemd and sourced by the recovery runbook.
settings = dict(BOTHO_BACKUP_BUCKET=bucket, BOTHO_BACKUP_PREFIX="ledger-backups",
                BOTHO_LEDGER_PATH=ledger, BOTHO_BIN=binary, BOTHO_NETWORK=network,
                AWS_REGION=region, BOTHO_INSTANCE_ID=instance)
if network == "mainnet":
    settings["BOTHO_ENABLE_MAINNET"] = "1"
env = "".join(key + "=" + quoted(value, '\\"$`') + "\n" for key, value in settings.items())
publish("/etc/botho/backup.env", env, 0o600)

# BindPaths has systemd specifier expansion and its own quoting rules.
word = quoted(ledger.replace("%", "%%"), '\\"')
publish("/etc/systemd/system/botho-backup.service.d/50-ledger.conf",
        "[Service]\nBindPaths=\nBindPaths=" + word + "\n", 0o644)
PY

# Step 7: Install systemd units
log_info "Installing systemd units..."
cp "$SCRIPT_DIR/botho-backup.service" /etc/systemd/system/
cp "$SCRIPT_DIR/botho-backup.timer" /etc/systemd/system/

# Install the script when setup runs outside the deployment checkout
mkdir -p /opt/botho/infra/backup
if [[ ! "$SCRIPT_DIR/backup-ledger.sh" -ef /opt/botho/infra/backup/backup-ledger.sh ]]; then
    cp "$SCRIPT_DIR/backup-ledger.sh" /opt/botho/infra/backup/
fi
chmod +x /opt/botho/infra/backup/backup-ledger.sh

# Step 8: Enable and start timer
log_info "Enabling systemd timer..."
systemctl daemon-reload
systemctl enable botho-backup.timer
systemctl start botho-backup.timer

# Step 9: Run initial backup
log_info "Running initial backup..."
if ! systemctl start botho-backup.service; then
    log_error "Timer installed, initial backup failed. See journalctl -u botho-backup"
    exit 1
fi

log_info "=========================================="
log_info "Backup setup complete!"
log_info "=========================================="
echo ""
echo "Configuration:"
echo "  - S3 Bucket: $S3_BUCKET"
echo "  - Retention: 30 days"
echo "  - Schedule: Daily at 2:00 AM UTC"
echo "  - Config file: /etc/botho/backup.env"
echo ""
echo "Commands:"
echo "  - View timer status: systemctl status botho-backup.timer"
echo "  - View backup logs: journalctl -u botho-backup"
echo "  - Run manual backup: systemctl start botho-backup"
echo "  - Verify backup: sudo bash -c 'set -a; . /etc/botho/backup.env; exec /opt/botho/infra/backup/backup-ledger.sh --verify-only'"
echo ""
echo "Next steps:"
echo "  1. Create CloudWatch alarms for monitoring:"
printf "     %q %q \"\$SNS_TOPIC_ARN\" %q\n" "$SCRIPT_DIR/create-backup-alarms.sh" "$instance" "$AWS_REGION"
echo "  2. Verify backup by checking S3:"
echo "     aws s3 ls s3://$S3_BUCKET/ledger-backups/"
