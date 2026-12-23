# Setpoint demo walkthrough

A walkthrough of about five minutes, plus setup. Terminal on the left,
browser on the right.

## Pre-flight (run this once, 5 minutes)

```sh
# 1. Create a kind cluster. The proof in step 6 requires this name.
kind create cluster --name setpoint-e2e --wait 60s

# 2. Build the binaries and images, and load the images
make build
make build-images-local
kind load docker-image setpoint-operator:latest setpoint-mock-plc:latest --name setpoint-e2e

# 3. Verify tools
kind version
kubectl version --client
helm version
docker version
cargo --version
```

## Step 0 — open the right windows

- Terminal 1: the repo root.
- Browser tabs: `http://localhost:3001` (Grafana, login admin/setpoint),
  `http://localhost:9090` (Prometheus).
- (Optional) Terminal 2: `kubectl get industrialplc -A -w`.

## Step 1 — show the source (60s)

Open `config/samples/industrialplc-line1.yaml`. Read the spec aloud.

> "This is a single git-tracked YAML. It declares the desired state of
> the Modbus registers on the simulated PLC used by this demo. Physical PLC
> validation is pending. Notice the per-register remediation policy: `Auto`
> for the conveyor belt, `Alert` for the print head. Halt, when you show it,
> marks the IndustrialPLC Failed. It is an operator status, not a
> safety-certified emergency stop. The two registers live on the same PLC
> and the policies are per-register, not per-device."

## Step 2 — start observability (10s)

```sh
make obs-up
```

Open Grafana at `localhost:3001`. The dashboard is empty because no
operator is running yet.

## Step 3 — deploy (45s)

```sh
make k8s-apply
```

Show the rollout:

```sh
kubectl get pods -A -w
```

In a second terminal, forward the two ports the next steps use:

```sh
kubectl port-forward svc/setpoint-operator-metrics 8080:8080 &
kubectl port-forward svc/setpoint-mock-plc 5502:5502 &
```

> "Two pods: the operator and the mock PLC. The CRD, RBAC, deployment,
> and sample are all applied in one command."

Wait until both pods are `Running` and the sample IndustrialPLC is
`Connected`:

```sh
kubectl get industrialplc
```

> "Phase `Connected` means every register in the spec is at its
> desired value."

## Step 4 — show it working (60s)

```sh
./target/release/setpointctl get-status
```

> "This is the same status the Kubernetes API returns. No special
> path, no agent on the host — it's the resource status."

```sh
./target/release/setpointctl watch --interval 1
```

Leave it running. Note the per-register state.

Switch to the Grafana dashboard. Show the `setpoint_*` metrics.

## Step 5 — inject drift (30s)

In Terminal 1:

```sh
./target/release/drift-simulator \
    --target=127.0.0.1:5502 \
    --register=4002 \
    --value=9999 \
    --interval=5
```

> "This is what an external controller doing the wrong thing looks
> like at the wire. It's writing 9999 to a register that should be
> 1200, every five seconds."

Switch back to `setpointctl watch` (or the Grafana dashboard). Within
one poll interval (~5s):

- The `print-head-position` register's row goes red.
- A `DriftDetected` event appears in `kubectl events`.
- The `setpoint_drift_events_total{strategy="Alert"}` counter ticks up.
- The resource phase flips to `DriftDetected`.

> "Notice: no auto-correction. The operator detected the drift, but
> the Alert policy means the operator refuses to write. The line
> engineer gets a Warning event, the dashboard shows the alert, and
> the register stays as it is until a person looks at it."

## Step 6 — show the proof (60s)

Stop the drift simulator (Ctrl-C). Run the proof:

```sh
make flagship-proof
```

> "The proof redeploys the system three times, once per policy. Each time
> it writes one wrong value, reads the register back independently, and
> records a verdict."

Show the verdict:

```sh
cat artifacts/latest/proof.json
cat artifacts/latest/Alert/report.md
```

> "This is a CI-checkable property of the system. If a future change
> makes the operator auto-correct an Alert-policy register, this
> proof fails."

## Recovery

```sh
make k8s-delete
make obs-down
```
