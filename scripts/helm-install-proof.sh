#!/usr/bin/env bash
# Install the Setpoint chart into a clean kind cluster and record the verdict.
# Default node image is Kubernetes 1.28, the minimum version this repo claims.
# Physical PLC validation is pending: this proof only checks the chart on kind.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

KIND_CLUSTER="${KIND_CLUSTER:-setpoint-helm}"
KIND_NODE_IMAGE="${KIND_NODE_IMAGE:-kindest/node:v1.28.15}"
NAMESPACE="${NAMESPACE:-setpoint-helm}"
ARTIFACTS_DIR="${ARTIFACTS_DIR:-${ROOT}/artifacts/helm-install}"
mkdir -p "$ARTIFACTS_DIR"

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "missing required command: $1" >&2
    exit 1
  }
}
need kind
need kubectl
need helm
need docker
need jq

# The verdict says "clean cluster" and "this image", so neither may be left over.
if kind get clusters | grep -qx "$KIND_CLUSTER"; then
  echo "kind cluster $KIND_CLUSTER already exists. Delete it first: kind delete cluster --name $KIND_CLUSTER" >&2
  exit 1
fi
kind create cluster --name "$KIND_CLUSTER" --image "$KIND_NODE_IMAGE" --wait 5m
kubectl config use-context "kind-${KIND_CLUSTER}"

docker build -t setpoint-operator:latest -f Dockerfile.operator .
kind load docker-image setpoint-operator:latest --name "$KIND_CLUSTER"

helm upgrade --install setpoint charts/setpoint \
  --namespace "$NAMESPACE" \
  --create-namespace \
  --set image.repository=setpoint-operator \
  --set image.tag=latest \
  --set image.pullPolicy=IfNotPresent \
  --set replicaCount=1

kubectl -n "$NAMESPACE" rollout status deployment/setpoint --timeout=180s
kubectl get crd industrialplcs.setpoint.io >/dev/null

server_version="$(kubectl version -o json | jq -r '.serverVersion.gitVersion')"
ready="$(kubectl -n "$NAMESPACE" get deployment setpoint -o jsonpath='{.status.readyReplicas}')"

jq -n \
  --arg kubernetes "$server_version" \
  --arg namespace "$NAMESPACE" \
  --arg image "$KIND_NODE_IMAGE" \
  --argjson ready "${ready:-0}" \
  '{
    claim: "helm-install",
    verdict: "PASS",
    kubernetes: $kubernetes,
    kindNodeImage: $image,
    namespace: $namespace,
    deploymentReadyReplicas: $ready,
    crdPresent: true,
    minimumKubernetes: "1.28.0",
    simulated: true,
    physicalPlcValidation: "pending",
    note: "Helm install on a clean kind cluster. Halt is an operator status, not a safety-certified emergency stop."
  }' > "${ARTIFACTS_DIR}/proof.json"

echo "helm install PASS on ${server_version}"
cat "${ARTIFACTS_DIR}/proof.json"

if [[ "${SKIP_FAILOVER:-0}" != "1" ]]; then
  NAMESPACE="$NAMESPACE" ARTIFACTS_DIR="${ROOT}/artifacts/leader-failover" \
    "${ROOT}/scripts/leader-failover-proof.sh"
fi
