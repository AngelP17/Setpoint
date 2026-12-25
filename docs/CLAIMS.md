# Claim-to-proof matrix

The flagship proof uses a disposable kind cluster and a simulated PLC, not industrial hardware. Physical PLC validation is **pending**.

Halt marks the `IndustrialPLC` phase `Failed`. It is an operator status, not a safety-certified industrial emergency stop, and it does not write the register.

| Claim | Implementation | Evidence |
|---|---|---|
| Per-register Auto/Alert/Halt policy | `crates/operator/src/policy.rs` | Rust unit tests |
| Each resource is polled at its `pollIntervalSecs`, not on the operator's own status writes | `reconcile_trigger` in `controller.rs`; drift-event limit in `scripts/aggregate-proof.sh` | `a_status_patch_does_not_trigger_another_reconcile`, `a_manual_sync_request_triggers_a_reconcile`; every kind proof run |
| Alert drift detected on the injected register | `scripts/aggregate-proof.sh` | `drift-after.json` |
| Alert policy does not write in the tested scenario | `scripts/modbus-proof.py`; mock PLC write-attempt log | `plc-readback.json`, `mock-plc.log`, `proof.json` |
| A register is in sync only after a matching read; a failed read, an unreachable PLC and an unconfirmed write are not | `crates/operator/src/crd.rs`, `write_and_confirm` and `audit_action` in `controller.rs` | `a_failed_read_is_never_recorded_as_reconciled`, `a_write_is_a_correction_only_when_the_readback_matches`, `a_register_is_not_in_sync_before_it_was_read` |
| `cooldownSecs` and `maxCorrectionsPerHour` hold on a cluster | `recentCorrections` in both CRD files | `both_crd_files_keep_every_status_field`: the API server drops status fields the CRD does not list. `a_write_without_a_reply_counts_towards_the_hourly_limit` runs the reconcile loop against a device that never answers a write |
| The console shows healthy only for a live, matching read of every register | `landing/app/console/_lib/health.ts` | `landing/test/no-false-ok.test.ts` |
| A proof run without drift metrics or Kubernetes events fails | `scripts/aggregate-proof.sh` | `scripts/test_aggregate_proof.py` |
| Prometheus exposure | `crates/operator/src/metrics.rs` | `prometheus-metrics.txt` |
| Multi-replica leader election and failover | `crates/operator/src/leader.rs` | `two_replicas_elect_one_leader_and_fail_over_after_expiry`, `stale_resource_version_loses_the_race`; kind proof `scripts/leader-failover-proof.sh` |
| Modbus disconnect, timeout, and reconnect | `crates/operator/src/plc_client.rs` | `disconnect_fails_the_call_and_the_next_call_reconnects`, `read_times_out_when_the_peer_accepts_and_stalls`, `connect_attempt_stays_inside_the_deadline` |
| Reconciliation stays safe across process restart | `crates/operator/src/policy.rs`, `crates/operator/src/reconcile_safety.rs`, `crates/operator/src/crypto.rs` | cooldown is read from status; auto writes are gated on spec generation; deletion blocks reload from disk |
| Detect a changed generation or desired value at the pre-write re-read | `crates/operator/src/reconcile_safety.rs`, generation check in `controller.rs` | Unit tests for the generation/value check; no atomic fencing of in-flight Modbus writes. |
| Durable audit retention for deletion events | `crates/operator/src/crypto.rs`, `crates/operator/src/audit_retention.rs` | file ledger survives reopen; ConfigMap document is idempotent and signature-checked; finalizer is removed only after both succeed |
| Minimum Kubernetes and Rust | `docs/SUPPORT.md`, `charts/setpoint/Chart.yaml`, workspace `rust-version` | Helm proof on kind `v1.28.15`; CI job `msrv` |
| Helm install on a clean cluster | `scripts/helm-install-proof.sh`, `.github/workflows/helm-install.yml` | `artifacts/helm-install/proof.json` |
| Physical PLC validation | — | **Pending.** Current claims are simulated. |

Run `make flagship-proof` against a disposable kind cluster named `setpoint-e2e`. CI uploads evidence on failure and success. The CI matrix independently exercises all three policies in separate simulated clusters. Auto requires one correction and restoration; Alert/Halt require exactly one write attempt (injection) and persistent drift. Halt also requires Failed status. All three policy jobs passed in [run 46988705127](https://github.com/AngelP17/Setpoint/actions/runs/46988705127) at commit `2909f30`. The combined-verdict job validates the artifact schema, policy, register, commit and expected write count for every policy and fails if a result is absent or the matrix fails.

| Claim | Evidence | Status |
|---|---|---|
| A Kubernetes Lease controls operator leadership | `crates/operator/src/leader.rs`; failover script | Unit-tested for two holders, expiry, and a lost compare-and-swap. The kind job deletes the holder pod and waits for a new `holderIdentity`. Local leadership expires on a monotonic deadline even if renewal stalls, and is rechecked just before an Auto write. |
| Halt changes the resource phase to Failed | `scripts/aggregate-proof.sh`, Halt job in `.github/workflows/e2e-proof.yml` | Asserted by the simulated policy proof. Not a certified emergency stop. |
| Deletion creates a durable audit record | file ledger plus ConfigMap `setpoint-audit-ledger` | The finalizer stays until `ensure_deletion_block` has fsynced and `retain_deletion_event` has stored the signed record. The ledger key is namespace, name, and UID. The ConfigMap update is a resourceVersion replace, and a conflict re-merges. |
| `setpoint_drift_events_total` is exported | `crates/operator/src/metrics.rs`, `prometheus-metrics.txt` from the proof | Implemented. Inspect the uploaded artifact for a run. |
| Rust and Kubernetes version support | `docs/SUPPORT.md` | Minimum Kubernetes is 1.28. Minimum Rust is the workspace `rust-version`, exercised by the `msrv` CI job. |

`make helm-install-proof` is the clean-cluster check. It needs Docker, kind, kubectl, Helm, and jq. This environment may not have them; the GitHub Actions workflow is the runner that executes it.
