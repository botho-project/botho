#!/usr/bin/env bash
# Back up a live Botho ledger to S3 and reopen the downloaded copy.
set -euo pipefail
umask 077

usage() {
    cat <<'HELP'
Usage: backup-ledger.sh [--dry-run]
       backup-ledger.sh (--verify-only | --restore-to FILE) [--key KEY [--version-id ID]] [--verify-hash HASH] [--dry-run]
  --verify-only      Download and verify an archive. Defaults to the latest visible ledger backup.
  --restore-to FILE  Write the verified data.mdb to a new file in an existing directory.
  --key KEY          Select an exact object key in the configured bucket.
  --version-id ID    Retrieve this version of the selected key.
  --verify-hash HASH Require this checkpoint tip before publishing the restored data file.
  --dry-run          Print the operation without contacting AWS or opening a ledger.
Set BOTHO_BACKUP_BUCKET. Optional settings are documented in backup.env.example.
HELP
}

dry_run=false
verify_only=false
key=''
version_id=''
restore_to=''
verify_hash=''
while (( $# )); do
    case "$1" in
        --dry-run) dry_run=true ;;
        --verify-only) verify_only=true ;;
        --key|--key=*|--version-id|--version-id=*|--restore-to|--restore-to=*|--verify-hash|--verify-hash=*)
            option=${1%%=*}
            if [[ "$1" == *=* ]]; then
                value=${1#*=}
            else
                value=${2:-}
                if [[ "$value" == --* ]]; then value=''; fi
                shift
            fi
            if [[ -z "$value" ]]; then echo "$option requires a value" >&2; exit 2; fi
            case "$option" in
                --key) key=$value ;;
                --version-id) version_id=$value ;;
                --verify-hash) verify_hash=$value ;;
                --restore-to) restore_to=$value; verify_only=true ;;
            esac ;;
        --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done
if [[ -n "$version_id" && -z "$key" ]]; then
    echo "--version-id requires --key" >&2
    exit 2
fi
if [[ -n "$key" ]] && ! "$verify_only"; then
    echo "--key requires --verify-only or --restore-to" >&2
    exit 2
fi

if [[ -n "$verify_hash" ]] && { ! "$verify_only" || [[ ! "$verify_hash" =~ ^[0-9A-Fa-f]{64}$ ]]; }; then
    echo "--verify-hash requires --verify-only or --restore-to and a 64-digit hexadecimal block hash" >&2
    exit 2
fi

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
        if [[ -n "$key" ]]; then
            echo "Would download and verify s3://$bucket/$key${version_id:+ (version $version_id)} for $network"
        else
            echo "Would download and verify the latest $network ledger in s3://$bucket/$prefix/"
        fi
        if [[ -n "$verify_hash" ]]; then echo "Would require checkpoint tip $verify_hash"; fi
        if [[ -n "$restore_to" ]]; then echo "Would write the verified ledger to $restore_to"; fi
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

stage_parent=${TMPDIR:-/tmp}
if [[ -n "$restore_to" ]]; then
    if [[ -e "$restore_to" || -L "$restore_to" ]]; then
        echo "Restore destination already exists: $restore_to" >&2
        exit 1
    fi
    # Publish the verified file on the destination filesystem.
    stage_parent=$(dirname -- "$restore_to")
fi
stage=$(mktemp -d -- "$stage_parent/botho-backup.XXXXXXXXXX")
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

if "$verify_only" && [[ -z "$key" ]]; then
    # JSON output lets the AWS CLI collect all pages before choosing a backup.
    key=$(aws s3api list-objects-v2 --region "$region" --bucket "$bucket" \
        --prefix "$prefix/ledger_" --output json --query 'Contents[].[LastModified,Key]' \
        | python3 -c 'import json, sys
objects = json.load(sys.stdin) or []
latest = max((row for row in objects if row[1].endswith(".tar.zst")), default=None)
if latest is None:
    sys.exit("No ledger backups found")
print(latest[1])')
elif ! "$verify_only"; then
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
version_args=()
if [[ -n "$version_id" ]]; then version_args=("--version-id=$version_id"); fi
receipt=$(aws s3api get-object --bucket "$bucket" --key="$key" --region "$region" "${version_args[@]}" \
    --query '[Metadata.sha256,VersionId]' --output text "$stage/download.tar.zst")
IFS=$'\t' read -r stored fetched_version <<< "$receipt"
# An unversioned object has the null version and may omit the response header.
if [[ -n "$version_id" && "$fetched_version" != "$version_id" ]] &&
    [[ "$version_id" != null || "$fetched_version" != None ]]; then
    echo "Downloaded version differs from the requested version" >&2
    exit 1
fi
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
verify_args=()
if [[ -n "$verify_hash" ]]; then verify_args=(--verify-hash "$verify_hash"); fi
"$botho" "--$network" ledger verify --source "$stage/restored" "${verify_args[@]}"
if [[ -n "$restore_to" ]]; then
    python3 - "$stage/restored/data.mdb" "$restore_to" <<'PYTHON'
import os
import sys

source, target = sys.argv[1:]
with open(source, "rb") as data:
    os.fsync(data.fileno())
# link publishes the complete verified bytes and fails if another restore won.
try:
    os.link(source, target)
except FileExistsError:
    sys.exit(f"Restore destination already exists: {target}")
directory = os.open(os.path.dirname(os.path.abspath(target)), os.O_RDONLY | os.O_DIRECTORY)
try:
    os.fsync(directory)
finally:
    os.close(directory)
PYTHON
    echo "Restored verified ledger to $restore_to"
fi
if [[ -n "$fetched_version" && "$fetched_version" != None ]]; then
    echo "S3 object version $fetched_version for s3://$bucket/$key sha256=$actual"
fi
if ! "$verify_only"; then
    metric BackupSize "$size" Bytes
fi
echo "Verified s3://$bucket/$key sha256=$actual"
