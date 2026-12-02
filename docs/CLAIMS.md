# Claim-to-proof matrix

The flagship proof uses a disposable kind cluster and a simulated PLC, not industrial hardware.

| Claim | Implementation | Evidence |
|---|---|---|
| Per-register Auto/Alert/Halt policy | crates/operator/src/policy.rs | Rust unit tests |
| Alert drift detected on the injected register | scripts/aggregate-proof.sh | drift-after.json |
| Alert policy does not write in the tested scenario | scripts/modbus-proof.py; mock PLC write-attempt log | plc-readback.json, mock-plc.log, proof.json |
| Prometheus exposure | crates/operator/src/metrics.rs | prometheus-metrics.txt |

Run `make flagship-proof` against a disposable kind cluster. CI uploads evidence on failure and success. The CI matrix independently exercises all three policies in separate simulated clusters. Auto requires one correction and restoration; Alert/Halt require exactly one write attempt (injection) and persistent drift. Halt also requires Failed status. Halt is an operator state, not a certified physical safety mechanism. All three policy jobs passed in [run 46988705127](https://github.com/AngelP17/Setpoint/actions/runs/46988705127) at commit `2909f30`. The combined-verdict job validates the artifact schema, policy, register, commit and expected write count for every policy and fails if a result is absent or the matrix fails. This new combined job requires its own CI run.

| Claim | Evidence | Status |
|---|---|---|
| A Kubernetes Lease controls operator leadership | `crates/operator/src/leader.rs`, reconciliation guard in `controller.rs` | Implemented. Multi-replica failover needs a test. |
| Halt changes the resource phase to Failed | `scripts/aggregate-proof.sh`, Halt job in `.github/workflows/e2e-proof.yml` | Asserted by the simulated policy proof. |
| Deletion creates an audit block | `crates/operator/src/controller.rs` deletion finalizer | Generated and logged. Durable retention needs a test and storage. |
| `setpoint_drift_events_total` is exported | `crates/operator/src/metrics.rs`, `prometheus-metrics.txt` from the proof | Implemented. Inspect the uploaded artifact for a run. |
| Rust and Kubernetes version support | CI installs stable Rust and creates a kind cluster | Minimum versions are unverified. |
