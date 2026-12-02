#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
output=${ARTIFACTS_DIR:-artifacts/latest}
mkdir -p "$output"
rm -f "$output/proof.json"
failed=0
while read -r policy register value; do
    dir="$output/$policy"
    mkdir -p "$dir"
    rm -f "$dir/proof.json"
    if ! PROOF_POLICY="$policy" DRIFT_REGISTER="$register" DRIFT_VALUE="$value" \
        ARTIFACTS_DIR="$dir" ./scripts/flagship-proof.sh; then
        failed=1
        if [[ -f "$dir/proof.json" ]]; then
            jq '.verdict = "FAIL"' "$dir/proof.json" >"$dir/failed-proof.json"
            mv "$dir/failed-proof.json" "$dir/proof.json"
        fi
    fi
done <<'POLICIES'
Auto 4001 3500
Alert 4002 9999
Halt 4003 1
POLICIES

bash scripts/collect-policy-verdicts.sh "$output"
exit "$failed"
