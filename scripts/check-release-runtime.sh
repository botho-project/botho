#!/usr/bin/env bash
# Run the exact archive prepared for publication on its target platform.
set -euo pipefail

assets=$(cd "${1:?expected release asset directory}" && pwd)
release_id=${2:?expected tag or commit}
platform=${3:?expected release platform}
scripts=$(cd "$(dirname "$0")" && pwd)
fixtures=$(cd "$scripts/../botho/tests/fixtures" && pwd)
commit=${4-${GITHUB_SHA-}}
if [[ $# -lt 4 && -z "$commit" ]]; then
    if [[ "$release_id" =~ ^[0-9a-f]{40}$ ]]; then
        commit=$release_id
    else
        commit=$(git -C "$scripts" rev-parse --verify "refs/tags/$release_id^{commit}")
    fi
fi
if [[ ! "$commit" =~ ^[0-9a-f]{40}$ ]] || [[ "$release_id" =~ ^[0-9a-f]{40}$ && "$release_id" != "$commit" ]]; then
    echo 'Expected the full source commit for this release' >&2
    exit 1
fi
suffix=
extension=tar.gz
python=python3
if [[ "$platform" == windows-x86_64 ]]; then
    suffix=.exe
    extension=zip
    python=python
fi
archive="botho-$release_id-$platform.$extension"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if command -v sha256sum >/dev/null; then
    sha=(sha256sum)
else
    sha=(shasum -a 256)
fi
check_file() {
    local manifest=$1 name=$2
    if ! awk -v name="$name" '{ sub(/\r$/, "") }
        $2 == name || $2 == "*" name { print; count++ }
        END { exit count != 1 }' "$manifest" > "$work/selected.sha256"; then
        echo "Expected one checksum for $name in $manifest" >&2
        return 1
    fi
    "${sha[@]}" -c "$work/selected.sha256"
}

cd "$assets"
check_file archive-checksums.txt "$archive"

cd "$work"
if [[ "$extension" == zip ]]; then
    # Hosted Windows runners do not always provide unzip.
    "$python" -m zipfile -e "$assets/$archive" .
else
    tar -xzf "$assets/$archive"
fi
programs=(botho botho-wallet botho-exchange-scanner)
for name in "${programs[@]}"; do
    check_file "$assets/checksums-$platform.txt" "$name$suffix"
done
for name in "${programs[@]}"; do
    version=$("./$name$suffix" --version)
    printf '%s\n' "$version"
    if [[ "$version" != "$name "* ]]; then
        echo "Unexpected version output for $name" >&2
        exit 1
    fi
done

# The November 18 restore drill exported eight mined testnet blocks with the
# node at 985c92ff. Reopen its state using only the published executable.
mkdir restored
cat > restored/config.toml <<'TOML'
network_type = "testnet"
[network]
listen_address = "127.0.0.1"
gossip_port = 19401
rpc_port = 19400
fallback_seeds = false
[network.dns_seeds]
enabled = false
[minting]
enabled = false
TOML
node=("./botho$suffix" --testnet --config restored/config.toml)
tip=de83ea58356149f01c8767f4423c75c326d8bf72b4034c9b9a624717f04a6d34
commitment=96cf8536e6a517e370b1ffa610f808ab6cde82239a690f7818f6dfb00f0d1aca
"${node[@]}" snapshot load --input "$fixtures/testnet-height-8.snapshot" --verify-hash "$tip" --verify-commitment "$commitment"
"${node[@]}" snapshot create --output restored.snapshot
"${node[@]}" snapshot info restored.snapshot | tr -d '\r' > restored.info
cat restored.info
grep -Fxq 'Block height: 8' restored.info
grep -Fxq "Block hash: $tip" restored.info
grep -Fxq 'Genesis hash: 9ba39a7a724ce1c954d9cbf9b83c019e898a5129ef5f485c0488a3fad6d396df' restored.info
grep -Fxq '  UTXOs: 8' restored.info
grep -Fxq "Commitment: $commitment" restored.info
grep -Fxq 'Verifying integrity... OK' restored.info

# Use a separate disposable ledger. These offline CLI commands start no peers.
mkdir mainnet
sed 's/^network_type = "testnet"$/network_type = "mainnet"/' restored/config.toml > mainnet/config.toml
main_node=("./botho$suffix" --mainnet --config mainnet/config.toml)
if (unset BOTHO_ENABLE_MAINNET; "${main_node[@]}" snapshot create --output refused.snapshot) > guard.log 2>&1; then
    echo 'Packaged node initialized mainnet without operator opt-in' >&2
    exit 1
fi
grep -Fq 'Mainnet is not yet enabled' guard.log
if [[ -e mainnet/ledger || -e refused.snapshot ]]; then
    echo 'Mainnet opt-in refusal created a ledger or snapshot' >&2
    exit 1
fi

BOTHO_ENABLE_MAINNET=1 "${main_node[@]}" snapshot create --output mainnet.snapshot
BOTHO_ENABLE_MAINNET=1 "${main_node[@]}" snapshot info mainnet.snapshot | tr -d '\r' > mainnet.info
cat mainnet.info
genesis=34ccd72482b8bc48d294951a1644062e96f67db9f726ebe63b59f08f910cb09b
if ! grep -Fxq "Genesis hash: $genesis" mainnet.info || ! grep -Fxq "Block hash: $genesis" mainnet.info; then
    echo 'Packaged node initialized mainnet with the wrong genesis' >&2
    exit 1
fi
grep -Fxq 'Block height: 0' mainnet.info
if BOTHO_ENABLE_MAINNET=1 "${main_node[@]}" snapshot load --input restored.snapshot --verify-hash "$tip" > foreign.log 2>&1; then
    echo 'Packaged node accepted a testnet checkpoint on mainnet' >&2
    exit 1
fi
grep -Fq 'wrong network or chain' foreign.log
BOTHO_ENABLE_MAINNET=1 "${main_node[@]}" snapshot create --output reopened.snapshot
cmp mainnet.snapshot reopened.snapshot

"$python" "$scripts/check-release-node-identity.py" "./botho$suffix" restored "$commit" "$tip"
