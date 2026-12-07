#!/usr/bin/env bash
# Declared network exposure and IMDS settings for the five public testnet
# nodes, and the one tool that brings the live AWS state into line with them.
#
# The nodes and their security groups were launched by hand, so until this
# file there was no IaC for them: the groups carried tcp/22 open to the world
# and every instance an IMDS hop limit of 2 (2AMLogic/2am#9482, netaudit
# 2026-12). This file is now the source of truth; change it by PR, then run
# `apply` attended. Nothing here runs in CI.
#
# Usage:
#   ./node-exposure.sh            # plan (default): diff live vs declared, change nothing
#   ./node-exposure.sh plan
#   ./node-exposure.sh apply      # authorize/revoke SG rows, set IMDS options
#
# Credentials: AWS_PROFILE (default `botho`). The identity needs EC2
# security-group and instance-metadata rights on the `project=botho`
# resources, and ssm:GetParameter on the parameter below.
#
# SSH (tcp/22) is NOT open to the world. The nodes have no instance profile,
# so no SSM agent can register, and they are not on a tailnet: SSH with
# ~/.ssh/botho-nodes.pem is the only admin path the deploy and reset scripts
# use. Closing :22 outright would lock admin out, so it is narrowed to a
# short list of admin source CIDRs. Owner: Robb. Expires 2027-03-07: by then
# admin moves to SSM (instance profile + agent) or the tailnet and the :22
# rows are removed, not renewed by default.
#
# The admin sources are deliberately NOT in this repository. They are read at
# run time, in this order:
#   1. SSM SecureString parameter /side-projects/botho/admin-ssh-sources in
#      us-west-2: a comma-separated list of IPv4 CIDRs.
#   2. The file named by BOTHO_ADMIN_SSH_SOURCES_FILE: one CIDR per line or
#      comma-separated, `#` comments allowed. Keep it out of git; the
#      conventional path infra/aws/admin-ssh-sources.local is gitignored.
# If neither yields at least one CIDR, the script refuses to run (fails
# closed): it never revokes the world row without a replacement. A /0 source
# is refused. Output masks the sources as <admin-source-N>.
set -euo pipefail

SSM_PARAM=/side-projects/botho/admin-ssh-sources
SSM_REGION=us-west-2
SSH_RULE_DESC="botho admin SSH (owner Robb, expires 2027-03-07, 2AMLogic/2am#9482)"

# Public service ports, open to the world on purpose. 17100 gossip (the
# validators also gate it with gossip-firewall.sh's iptables allowlist), 17101
# RPC, 80/443 nginx (status page, faucet, TLS RPC). 19090 is the testnet
# metrics port and is open on the us-west-2 group only.
SERVICE_PORTS_COMMON=(17100 17101 80 443)
SERVICE_PORTS_US_WEST_2=(19090)

# region|security group|instance ids (space separated)
NODES=(
  "us-west-2|sg-0dd3fc95ec3916a4a|i-0b7e91305b11431d1 i-0753e401ccb485323 i-0ec7f65d67eaf63db"
  "eu-central-1|sg-0078531db045bc9f2|i-0d678901f254076fc"
  "ap-southeast-1|sg-01f5c52d310efb009|i-063bd5136e7c3f170"
)
# us-west-2: seed.botho.io, seed2.botho.io, faucet.botho.io
# eu-central-1: botho-seed-eu; ap-southeast-1: botho-seed-ap

IMDS_TOKENS=required
IMDS_HOP_LIMIT=1

MODE="${1:-plan}"
case "$MODE" in
  plan|apply) ;;
  -h|--help) sed -n '2,38p' "$0"; exit 0 ;;
  *) echo "usage: $0 [plan|apply]" >&2; exit 2 ;;
esac
export AWS_PROFILE="${AWS_PROFILE:-botho}"

# ---- admin SSH sources (never from the repo) ----
raw=""
origin=""
if raw=$(aws ssm get-parameter --region "$SSM_REGION" --name "$SSM_PARAM" \
      --with-decryption --query Parameter.Value --output text 2>/dev/null) && [[ -n "$raw" ]]; then
  origin="SSM $SSM_PARAM"
elif [[ -n "${BOTHO_ADMIN_SSH_SOURCES_FILE:-}" && -f "$BOTHO_ADMIN_SSH_SOURCES_FILE" ]]; then
  raw=$(sed 's/#.*//' "$BOTHO_ADMIN_SSH_SOURCES_FILE")
  origin="file \$BOTHO_ADMIN_SSH_SOURCES_FILE"
else
  raw=""
fi
SSH_SOURCES=()
for c in $(tr ',' ' ' <<<"$raw"); do
  if [[ ! "$c" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}/([0-9]|[12][0-9]|3[0-2])$ ]] || [[ "$c" == */0 ]]; then
    echo "refusing: an admin source is not an IPv4 CIDR narrower than /0 (from $origin)" >&2
    exit 1
  fi
  SSH_SOURCES+=("$c")
done
if [[ ${#SSH_SOURCES[@]} -eq 0 ]]; then
  echo "refusing: no admin SSH sources. Set SSM $SSM_PARAM ($SSM_REGION) or" >&2
  echo "BOTHO_ADMIN_SSH_SOURCES_FILE. Without them the world row would go with no way back in." >&2
  exit 1
fi
echo "admin SSH sources: ${#SSH_SOURCES[@]} from $origin"

mask() { # replace every source with its label in a display string
  local s="$1" i
  for i in "${!SSH_SOURCES[@]}"; do s="${s//${SSH_SOURCES[$i]}/<admin-source-$((i + 1))>}"; done
  printf '%s' "$s"
}

CHANGES=0
run() {
  CHANGES=$((CHANGES + 1))
  if [[ "$MODE" == apply ]]; then
    echo "  + $(mask "$*")"
    "$@" >/dev/null
  else
    echo "  would run: $(mask "$*")"
  fi
}

has_cidr() { # region sg port cidr
  local n
  n=$(aws ec2 describe-security-groups --region "$1" --group-ids "$2" \
    --query "length(SecurityGroups[0].IpPermissions[?IpProtocol=='tcp' && FromPort==\`$3\` && ToPort==\`$3\`].IpRanges[] | [?CidrIp=='$4'])" \
    --output text)
  [[ "$n" != "0" ]]
}

for node in "${NODES[@]}"; do
  IFS='|' read -r region sg instances <<<"$node"
  echo "== $region $sg"

  # tcp/22: add the declared sources first, then drop the world row, so admin
  # never loses its way in mid-apply.
  for cidr in "${SSH_SOURCES[@]}"; do
    if ! has_cidr "$region" "$sg" 22 "$cidr"; then
      run aws ec2 authorize-security-group-ingress --region "$region" --group-id "$sg" \
        --ip-permissions "[{\"IpProtocol\":\"tcp\",\"FromPort\":22,\"ToPort\":22,\"IpRanges\":[{\"CidrIp\":\"$cidr\",\"Description\":\"$SSH_RULE_DESC\"}]}]"
    fi
  done
  if has_cidr "$region" "$sg" 22 0.0.0.0/0; then
    run aws ec2 revoke-security-group-ingress --region "$region" --group-id "$sg" \
      --ip-permissions '[{"IpProtocol":"tcp","FromPort":22,"ToPort":22,"IpRanges":[{"CidrIp":"0.0.0.0/0"}]}]'
  fi

  # Service ports: report drift, never open anything silently.
  ports=("${SERVICE_PORTS_COMMON[@]}")
  [[ "$region" == us-west-2 ]] && ports+=("${SERVICE_PORTS_US_WEST_2[@]}")
  for p in "${ports[@]}"; do
    has_cidr "$region" "$sg" "$p" 0.0.0.0/0 || echo "  note: declared public port $p is not world-open on $sg"
  done

  # IMDS: tokens required, hop limit 1 (no containers on these hosts need IMDS,
  # and they carry no instance profile).
  for id in $instances; do
    cur=$(aws ec2 describe-instances --region "$region" --instance-ids "$id" \
      --query 'Reservations[0].Instances[0].MetadataOptions.[HttpTokens,HttpPutResponseHopLimit]' --output text)
    if [[ "$cur" != "$IMDS_TOKENS"$'\t'"$IMDS_HOP_LIMIT" ]]; then
      run aws ec2 modify-instance-metadata-options --region "$region" --instance-id "$id" \
        --http-tokens "$IMDS_TOKENS" --http-put-response-hop-limit "$IMDS_HOP_LIMIT" --http-endpoint enabled
    fi
  done
done

echo
if [[ "$CHANGES" -eq 0 ]]; then
  echo "No drift: live state matches the declaration."
elif [[ "$MODE" == plan ]]; then
  echo "$CHANGES change(s) planned. Run '$0 apply' (attended) to make them."
else
  echo "$CHANGES change(s) applied. Re-run '$0 plan' to confirm no drift."
fi
