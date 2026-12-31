# Setpoint architecture

Setpoint is a Kubernetes operator that compares Modbus TCP registers with the values declared in an `IndustrialPLC` resource and applies a policy per register. Everything here was tested against a simulated device. **Physical PLC validation is pending.** For the evidence behind each claim, see [CLAIMS.md](CLAIMS.md).

## Overview

```mermaid
flowchart LR
    YAML["IndustrialPLC YAML<br/>(kept in git by you)"] -->|kubectl apply| API[Kubernetes API]
    API -->|watch spec changes| OP
    subgraph OP[Setpoint operator]
        CTRL[Controller] --> POL[Policy: Auto, Alert, Halt]
        POL --> CLIENT[Modbus client]
        CTRL --> AUDIT[Signed audit ledger]
        CTRL --> MET["/metrics, /health, /audit"]
    end
    CLIENT <-->|Modbus TCP| PLC[Device or mock PLC]
    CTRL -->|status, events| API
    MET --> PROM[Prometheus]
```

The operator watches the Kubernetes API. It does not read git, and the repo ships no Argo CD or Flux configuration. "GitOps" here means the desired values are plain YAML that you can keep in git and apply with the tool you already use.

## Components

| Path | Role |
| --- | --- |
| `crates/operator/src/controller.rs` | Reconcile loop, finalizer, events, status |
| `crates/operator/src/policy.rs` | Decides between no-op, detect only, correct, halt and skip |
| `crates/operator/src/reconcile_safety.rs` | Re-checks generation and desired value just before a write |
| `crates/operator/src/leader.rs` | Lease-based leader election |
| `crates/operator/src/plc_client.rs` | Modbus TCP reads and writes |
| `crates/operator/src/crypto.rs`, `audit_retention.rs` | Hash-chained, Ed25519-signed audit blocks; ConfigMap copy on deletion |
| `crates/operator/src/metrics.rs` | Prometheus metrics |
| `crates/setpointctl` | CLI: `get-status`, `describe`, `sync`, `plan`, `watch`, `list`, `version` |
| `crates/mock-plc` | Simulated Modbus TCP server with an optional chaos mode |
| `crates/drift-simulator` | Writes one register on demand |
| `crates/api` | Axum gateway for the web console |

## Reconcile loop

1. Skip if this replica does not hold the lease. Otherwise read the resource from the API, because the watch cache can miss the status that the last pass saved.
2. On deletion: write a signed audit block to the file ledger, store it in the `setpoint-audit-ledger` ConfigMap, then remove the finalizer.
3. Open a TCP connection to the device. If that fails, set the phase to `Failed` with "PLC unreachable" and retry in 10 seconds.
   A protocol other than Modbus TCP also sets `Failed`, because no other adapter exists.
4. Read each register and ask the policy what to do. A register whose latest read failed has no `currentValue` and `inSync: false`, and the phase becomes `Failed` with its name.
5. For an `Auto` correction, fetch the resource again. Write only if the generation and desired value have not changed and this replica still leads. Then read the register back. Only a matching readback counts as a correction. Every write attempt counts towards the cooldown and the hourly limit, also when the PLC never answered it.
6. Append an audit block with the action `Reconciled`, `DriftDetected` or `ReadFailed`, patch the status, and requeue after the shortest `pollIntervalSecs` on the resource. If the block cannot be saved, the status is still patched, so the write limits hold, and the pass ends in an error. If another replica saved a status while the pass ran, that one stays and only gets this pass's writes.

A new pass also starts when the spec or an annotation changes; `setpointctl sync` works by setting one. Status patches do not start a pass, so a resource is polled at its interval. `sync --force` sets a second annotation that the operator does not read, so it behaves like a plain `sync`.

### Policies

| Strategy | On drift | Events |
| --- | --- | --- |
| `Auto` | Writes the desired value back, within `cooldownSecs` and `maxCorrectionsPerHour` | `DriftDetected`, then `DriftCorrected` |
| `Alert` | Never writes | `DriftDetected` |
| `Halt` | Never writes; phase becomes `Failed` | `HaltTriggered` |

Halt is an operator status, not a safety-certified emergency stop.

### Phases

`Pending`, `Connecting`, `Connected`, `DriftDetected`, `Correcting`, `Failed`. The phase summarizes all registers: any drifted Halt register gives `Failed`, any other drift gives `DriftDetected`.

## Modbus client

- Reads holding registers (function 03) and writes single registers (function 06).
- Opens a new connection per operation. Connect and I/O timeouts are 3 seconds each, fixed in code.
- There is no circuit breaker and no exponential backoff. An unreachable device is retried every 10 seconds.
- Modbus TCP has no authentication or encryption. Restrict access to the device network yourself.

## Metrics

Served on port 8080 at `/metrics`.

| Metric | Type | Labels |
| --- | --- | --- |
| `setpoint_drift_events_total` | Counter | `plc`, `register`, `strategy` |
| `setpoint_corrections_total` | Counter | `plc`, `register`, `strategy` |
| `setpoint_managed_plcs` | Gauge | none |
| `setpoint_plc_connection_status` | Gauge, 1 or 0 | `plc` |
| `setpoint_register_value` | Gauge | `plc`, `register` |
| `setpoint_reconciliation_duration_seconds` | Gauge | `plc` |

The labels carry the resource name but not its namespace, so two PLCs with the same name in different namespaces share a series.

`docs/grafana-dashboards/setpoint-dashboard.json` graphs these. `make obs-up` starts Prometheus on 9090 and Grafana on 3001. Prometheus scrapes `host.docker.internal:8080`, so the operator's metrics port has to be reachable on the host. `make demo` forwards it to loopback, which works with Docker Desktop. On Linux, also run `kubectl port-forward --address 0.0.0.0 svc/setpoint-operator-metrics 8080:8080` on a network you trust.

## Security

- **RBAC** (`k8s/rbac.yaml`): full access to `industrialplcs`; read and write on ConfigMaps and Leases; read on Secrets; create and patch on Events. It is a ClusterRole, so those apply in every namespace.
- **Container**: non-root, read-only root filesystem, all capabilities dropped, no privilege escalation.
- **Validation webhook**: the operator serves `/validate`, but the manifests do not register it with the API server.

## Reliability

- **Leader election**: a Lease named `setpoint-operator-lease`. A CI job deletes the holder pod and waits for a new one.
- **Restarts**: desired values and cooldowns come from the resource's spec and status on every pass.
- **Audit ledger**: one block per pass, appended to a file and kept in memory with no pruning. The raw manifest puts the file on an `emptyDir`, so it goes away with the pod. What outlasts the pod is the deletion record in the ConfigMap.
- **`/audit`**: returns the chain for `line-1-printer-plc` only, the resource used by the demo.

## Continuous integration

GitHub Actions runs format, clippy, tests on stable and on the minimum Rust version, Helm lint, a clean Helm install on kind, and the [three-policy proof](proof.md). `ci-local.sh` runs a similar set on your machine.

## Not measured, not supported

- Scale. The proofs use one or two resources and up to three registers. No load test has been run, so there is no figure for PLC count, latency or memory.
- Real hardware, serial Modbus (RTU or ASCII), and any protocol other than Modbus TCP.
- Atomic fencing of a write already sent to the device. See [SUPPORT.md](SUPPORT.md).

Decisions are recorded in [adr/](adr/).
