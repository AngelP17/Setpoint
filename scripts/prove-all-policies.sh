#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
output=${ARTIFACTS_DIR:-artifacts/latest}
mkdir -p "$output"
rm -f "$output/proof.json"
failed=0
results=()
while read -r policy register value; do
    dir="$output/$policy"
    mkdir -p "$dir"
    rm -f "$dir/proof.json"
    verdict=FAIL
    if PROOF_POLICY="$policy" DRIFT_REGISTER="$register" DRIFT_VALUE="$value" \
        ARTIFACTS_DIR="$dir" ./scripts/flagship-proof.sh &&
        jq -e '.verdict == "PASS"' "$dir/proof.json" >/dev/null; then
        verdict=PASS
    else
        failed=1
    fi
    printf '%s %s\n' "$policy" "$verdict"
    results+=("$(jq -n --arg policy "$policy" --arg verdict "$verdict" '$ARGS.named')")
done <<'POLICIES'
Auto 4001 3500
Alert 4002 9999
Halt 4003 1
POLICIES

jq -s '{verdict: (if all(.[]; .verdict == "PASS") then "PASS" else "FAIL" end), policies: .}' \
    <<<"$(printf '%s\n' "${results[@]}")" >"$output/proof.json"
exit "$failed"
