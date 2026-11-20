#!/usr/bin/env bash
# Create the CloudWatch alarms for one seed's backup metrics.
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 || -z $1 || -z $2 ]]; then
    echo "Usage: $0 <metric-instance-id-or-hostname> <sns-topic-arn> [region]" >&2
    exit 2
fi

instance=$1
topic=$2
region=${3:-us-east-1}
min_bytes=${BOTHO_BACKUP_MIN_BYTES:-1048576}
if [[ ! $min_bytes =~ ^[1-9][0-9]*$ ]]; then
    echo "BOTHO_BACKUP_MIN_BYTES must be a positive integer" >&2
    exit 2
fi

# Leave room for the longest suffix in a 255-character CloudWatch alarm name.
# Preserve the exact InstanceId dimension even for a long fully qualified hostname.
if [[ $instance =~ ^[a-zA-Z0-9._-]{1,229}$ ]]; then
    prefix="botho-backup-$instance"
else
    digest=$(python3 -c 'import hashlib, sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest())' "$instance")
    prefix="botho-backup-~$digest"
fi
dimensions=$(python3 -c 'import json, sys; print(json.dumps([{"Name":"InstanceId","Value":sys.argv[1]}]))' "$instance")
common=(cloudwatch put-metric-alarm --region "$region" --alarm-actions "$topic" --ok-actions "$topic")
metric=(--namespace Botho/SeedNode --dimensions "$dimensions")
threshold=(--comparison-operator LessThanThreshold --threshold 1)

aws "${common[@]}" "${metric[@]}" --alarm-name "$prefix-failed" \
    --alarm-description "Seed backup reported a failure" \
    --metric-name BackupSuccess --statistic Minimum --period 60 \
    "${threshold[@]}" --evaluation-periods 1 --treat-missing-data ignore

# Count hours without a verified backup. An explicit failure and an empty
# hour both contribute zero. One success keeps the window healthy.
missing_metrics=$(cat <<EOF
[
  {"Id":"success","ReturnData":false,"MetricStat":{
    "Metric":{"Namespace":"Botho/SeedNode","MetricName":"BackupSuccess","Dimensions":$dimensions},
    "Period":3600,"Stat":"Maximum"}},
  {"Id":"verified","Expression":"FILL(success, 0)","ReturnData":true}
]
EOF
)
aws "${common[@]}" --alarm-name "$prefix-missing" \
    --alarm-description "No verified seed backup in 26 completed hourly periods" \
    --metrics "$missing_metrics" "${threshold[@]}" --evaluation-periods 26 \
    --datapoints-to-alarm 26 --treat-missing-data breaching

aws "${common[@]}" "${metric[@]}" --alarm-name "$prefix-slow" \
    --alarm-description "Reported seed backup duration exceeded 30 minutes" \
    --metric-name BackupDuration --statistic Maximum --period 86400 \
    --threshold 1800 --comparison-operator GreaterThanThreshold \
    --evaluation-periods 1 --treat-missing-data notBreaching

aws "${common[@]}" "${metric[@]}" --alarm-name "$prefix-size-anomaly" \
    --alarm-description "Verified seed backup was smaller than $min_bytes bytes" \
    --metric-name BackupSize --statistic Minimum --period 86400 \
    --threshold "$min_bytes" --comparison-operator LessThanThreshold \
    --evaluation-periods 1 --treat-missing-data notBreaching

printf 'Configured backup alarms for %s in %s\n' "$instance" "$region"
printf '  %s\n' "$prefix-failed" "$prefix-missing" "$prefix-slow" "$prefix-size-anomaly"
