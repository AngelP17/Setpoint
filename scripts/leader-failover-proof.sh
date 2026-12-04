#!/usr/bin/env bash
# Prove two operator replicas elect a single lease holder, and that a
# second replica acquires the lease after the holder pod is deleted.
# Kubernetes here is a simulator for the control plane. The PLC is not involved.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NAMESPACE="${NAMESPACE:-setpoint-helm}"
DEPLOYMENT="${DEPLOYMENT:-setpoint}"
LEASE_NAME="${LEASE_NAME:-setpoint-operator-lease}"
ARTIFACTS_DIR="${ARTIFACTS_DIR:-${ROOT}/artifacts/leader-failover}"
mkdir -p "$ARTIFACTS_DIR"

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "missing required command: $1" >&2
    exit 1
  }
}
need kubectl
need jq

kubectl -n "$NAMESPACE" scale "deployment/${DEPLOYMENT}" --replicas=2
kubectl -n "$NAMESPACE" rollout status "deployment/${DEPLOYMENT}" --timeout=180s

holder=""
for _ in $(seq 1 30); do
  holder="$(kubectl -n "$NAMESPACE" get lease "$LEASE_NAME" -o jsonpath='{.spec.holderIdentity}' 2>/dev/null || true)"
  if [[ -n "$holder" ]]; then
    break
  fi
  sleep 2
done
if [[ -z "$holder" ]]; then
  echo "lease ${LEASE_NAME} was not acquired" >&2
  kubectl -n "$NAMESPACE" get lease,pods >&2 || true
  exit 1
fi

kubectl -n "$NAMESPACE" delete pod "$holder" --wait=true

new_holder=""
transitions=""
for _ in $(seq 1 40); do
  new_holder="$(kubectl -n "$NAMESPACE" get lease "$LEASE_NAME" -o jsonpath='{.spec.holderIdentity}' 2>/dev/null || true)"
  transitions="$(kubectl -n "$NAMESPACE" get lease "$LEASE_NAME" -o jsonpath='{.spec.leaseTransitions}' 2>/dev/null || true)"
  if [[ -n "$new_holder" && "$new_holder" != "$holder" ]]; then
    break
  fi
  sleep 2
done

if [[ -z "$new_holder" || "$new_holder" == "$holder" ]]; then
  echo "leadership did not move after deleting ${holder}" >&2
  kubectl -n "$NAMESPACE" get lease "$LEASE_NAME" -o yaml >&2 || true
  exit 1
fi

if ! kubectl -n "$NAMESPACE" get pod "$new_holder" >/dev/null 2>&1; then
  echo "new holder ${new_holder} is not a pod in ${NAMESPACE}" >&2
  exit 1
fi

jq -n \
  --arg previous "$holder" \
  --arg current "$new_holder" \
  --arg transitions "${transitions:-0}" \
  '{
    claim: "leader-failover",
    verdict: "PASS",
    previousHolder: $previous,
    currentHolder: $current,
    leaseTransitions: ($transitions | tonumber),
    simulated: true,
    physicalPlcValidation: "pending",
    note: "Two replicas share one Kubernetes Lease. Deleting the holder pod lets the standby acquire it after the lease duration. Halt is an operator status, not a safety-certified emergency stop."
  }' > "${ARTIFACTS_DIR}/proof.json"

echo "leader failover PASS: ${holder} -> ${new_holder}"
cat "${ARTIFACTS_DIR}/proof.json"
