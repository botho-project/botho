#!/usr/bin/env bash
# Back up a live Botho ledger to S3 and reopen the downloaded copy.
set -euo pipefail
umask 077

usage() {
    cat <<'HELP'
Usage: backup-ledger.sh [--dry-run] [--verify-only]
  --verify-only   Download and verify the latest ledger archive.
  --dry-run       Print the operation without contacting AWS or opening a ledger.
Set BOTHO_BACKUP_BUCKET. Optional settings are documented in backup.env.example.
HELP
}

dry_run=false
verify_only=false
for option in "$@"; do
    case "$option" in
        --dry-run) dry_run=true ;;
        --verify-only) verify_only=true ;;
        --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

bucket=${BOTHO_BACKUP_BUCKET:?Set BOTHO_BACKUP_BUCKET}
prefix=${BOTHO_BACKUP_PREFIX:-ledger-backups}
prefix=${prefix%/}
region=${AWS_REGION:-us-east-1}
ledger=${BOTHO_LEDGER_PATH:-/var/lib/botho/ledger}
botho=${BOTHO_BIN:-botho}
network=${BOTHO_NETWORK:-testnet}
instance=${BOTHO_INSTANCE_ID:-$(hostname)}
case "$network" in testnet|mainnet) ;; *) echo "Expected BOTHO_NETWORK=testnet or mainnet" >&2; exit 2 ;; esac

if "$dry_run"; then
    if "$verify_only"; then
        echo "Would download and verify the latest $network ledger in s3://$bucket/$prefix/"
    else
        echo "Would back up $ledger to s3://$bucket/$prefix/ and verify the downloaded $network ledger"
    fi
    exit 0
fi

metric() {
    aws cloudwatch put-metric-data --region "$region" --namespace Botho/SeedNode \
        --metric-name "$1" --value "$2" --unit "$3" --dimensions "InstanceId=$instance" \
        || echo "Could not publish $1 to CloudWatch" >&2
}

stage=$(mktemp -d "${TMPDIR:-/tmp}/botho-backup.XXXXXXXXXX")
start=$SECONDS
finish() {
    local rc=$?
    if ! "$verify_only"; then
        if (( rc == 0 )); then
            metric BackupSuccess 1 Count
        else
            metric BackupSuccess 0 Count
        fi
        metric BackupDuration "$((SECONDS - start))" Seconds
    fi
    rm -rf -- "$stage"
    exit "$rc"
}
trap finish EXIT

for required in "$botho" aws tar zstd sha256sum python3; do
    command -v "$required" > /dev/null || { echo "Missing required command: $required" >&2; exit 1; }
done

digest() {
    sha256sum < "$1" | cut -d' ' -f1
}

if "$verify_only"; then
    # JSON output lets the AWS CLI collect all pages before choosing a backup.
    key=$(aws s3api list-objects-v2 --region "$region" --bucket "$bucket" \
        --prefix "$prefix/ledger_" --output json --query 'Contents[].[LastModified,Key]' \
        | python3 -c 'import json, sys
objects = json.load(sys.stdin) or []
latest = max((row for row in objects if row[1].endswith(".tar.zst")), default=None)
if latest is None:
    sys.exit("No ledger backups found")
print(latest[1])')
else
    mkdir "$stage/ledger"
    "$botho" "--$network" ledger backup --source "$ledger" --output "$stage/ledger/data.mdb"
    key="$prefix/ledger_$(date -u +%Y%m%d_%H%M%S)_${stage##*.}.tar.zst"
    tar -C "$stage" -cf - ledger/data.mdb | zstd -q -T0 -10 > "$stage/backup.tar.zst"
    expected=$(digest "$stage/backup.tar.zst")
    size=$(wc -c < "$stage/backup.tar.zst")
    aws s3 cp "$stage/backup.tar.zst" "s3://$bucket/$key" --region "$region" \
        --only-show-errors --sse AES256 --storage-class STANDARD_IA \
        --metadata "created=$(date -u +%FT%TZ),instance=$instance,sha256=$expected"
    rm -- "$stage/ledger/data.mdb" "$stage/backup.tar.zst"
fi

echo "Verifying s3://$bucket/$key"
mkdir "$stage/restored"
# One GetObject returns the bytes and the metadata from the same object version.
stored=$(aws s3api get-object --bucket "$bucket" --key "$key" --region "$region" \
    --query 'Metadata.sha256' --output text "$stage/download.tar.zst")
actual=$(digest "$stage/download.tar.zst")
if ! "$verify_only" && [[ "$stored" != "$expected" || "$actual" != "$expected" ]]; then
    echo "Downloaded backup differs from the local archive" >&2
    exit 1
fi
# Old archives can predate SHA-256 metadata. Apply the same ledger checks to them.
if [[ -n "$stored" && "$stored" != None && "$actual" != "$stored" ]]; then
    echo "Downloaded backup SHA-256 differs from object metadata" >&2
    exit 1
fi
zstd -qt "$stage/download.tar.zst"
tar -I zstd -xOf "$stage/download.tar.zst" ledger/data.mdb > "$stage/restored/data.mdb"
"$botho" "--$network" ledger verify --source "$stage/restored"
if ! "$verify_only"; then
    metric BackupSize "$size" Bytes
fi
echo "Verified s3://$bucket/$key sha256=$actual"
