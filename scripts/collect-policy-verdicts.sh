#!/usr/bin/env bash
set -euo pipefail

output=${1:?Provide the proof artifact directory}
mkdir -p "$output"
results=()
failed=0
for policy in Auto Alert Halt; do
    result="$output/$policy/proof.json"
    verdict=FAIL
    if [[ -f "$result" ]] &&
        jq -e --arg policy "$policy"             '.schema == "setpoint.io/proof/v1" and .policy == $policy and .verdict == "PASS"'             "$result" >/dev/null; then
        verdict=PASS
    else
        failed=1
    fi
    printf '%s %s\n' "$policy" "$verdict"
    results+=("$(jq -n --arg policy "$policy" --arg verdict "$verdict" '$ARGS.named')")
done
jq -s '{verdict: (if all(.[]; .verdict == "PASS") then "PASS" else "FAIL" end), policies: .}'     <<<"$(printf '%s\n' "${results[@]}")" >"$output/proof.json"
exit "$failed"
