# Setpoint — Proof of Concept

This document is the technical deep-dive on the proof run. For a
non-technical overview, see [`docs/executive-summary.md`](executive-summary.md).

The proof uses a simulated Modbus device. **Physical PLC validation is pending.**

Halt requires the resource phase `Failed` and no corrective write. Halt is an operator status, not a safety-certified industrial emergency stop.

Supported Kubernetes and Rust versions are recorded in [`docs/SUPPORT.md`](SUPPORT.md). A clean-cluster Helm install, including leader failover, is `make helm-install-proof`.

## The scenario

A production line has a Modbus TCP device (the `line-1-printer-plc`)
exposing three registers:

| Register             | Address | Desired | Policy | Why |
| -------------------- | ------- | ------- | ------ | --- |
| `conveyor-speed`     | 4001    | 2500    | Auto   | Production-critical; safe to self-correct |
| `print-head-position`| 4002    | 1200    | Alert  | Mid-print auto-correction would scrap the run |
| `emergency-halt`     | 4003    | 0       | Halt   | Needs a person, so the resource is marked `Failed` |

`make flagship-proof` runs the scenario three times on the same cluster:
`Auto` (4001 set to 3500), `Alert` (4002 set to 9999) and `Halt` (4003 set
to 1). Each time, `scripts/modbus-proof.py` writes the wrong value once and
keeps reading the register back on its own connection. The rest of this page
uses the Alert run as the example.

## What the operator must do

1. **Detect** the drift on `print-head-position` within one poll interval
   of the write landing.
2. **Respect** the per-register remediation policy: emit a Warning
   event and bump the `setpoint_drift_events_total{strategy="Alert"}`
   counter, but **do not write**.
3. **Not react** to drift on registers that did not drift
   (`conveyor-speed` stays in sync).
4. **Aggregate** the per-register state into a single resource phase
   (`DriftDetected` if any register is out of sync; `Connected`
   otherwise).

## What the proof run captures

After `make flagship-proof`, `artifacts/latest/proof.json` holds the combined verdict,
`{"verdict": ..., "policies": [...]}`, and `artifacts/latest/<Policy>/` contains:

| File | What it shows |
| ---- | ------------- |
| `drift-before.json`     | All registers `inSync=true`, phase `Connected` |
| `drift-after.json`      | `print-head-position.inSync=false`, `correctionsApplied=0`, and `driftEvents` up by one per poll while the drift lasts |
| `prometheus-metrics.txt`| `setpoint_drift_events_total{register="print-head-position",strategy="Alert"} > 0` |
| `kubernetes-events.txt` | `Warning DriftDetected` event on the IndustrialPLC |
| `operator-logs.txt`     | The per-register reconcile lines showing the decision |
| `plc-readback.json`     | Register value before, during and after, read independently of the operator |
| `mock-plc.log`          | Every write the simulated PLC received |
| `proof.json`            | `{ "verdict": "PASS", ... }` |
| `report.md`             | Human-readable summary |

## How the verdict is computed

`scripts/aggregate-proof.sh` reduces the per-register status into:

```jsonc
{
  "schema": "setpoint.io/proof/v1",
  "plc": "line-1-printer-plc",
  "policy": "Alert",
  "target_register": 4002,
  "commit": "...",
  "captured_at": "...",
  "before":    { "drift_events": 0, "corrections": 0, "in_sync": true,  "registers": 3 },
  "after":     { "drift_events": 9, "corrections": 0, "in_sync": false, "registers": 3 },
  "detection": {
    "registers_in_drift":  1,
    "auto_corrected":      0,
    "alert_violations":    0,
    "mock_write_attempts": 1    // only the injected write
  },
  "verdict": "PASS",
  "verdict_reasons": []
}
```

`drift_events` depends on timing. Every run needs the target register in sync
at the start, at least one new drift event on it, no correction on any Alert
register, a drift metric above zero for the policy, a `DriftDetected` event
(`HaltTriggered` for Halt), and at most 30 new drift events. That last limit fails an operator
that polls faster than `pollIntervalSecs`. Then, per policy:

| Policy | Also required for `PASS` |
| ------ | ------------------------ |
| Auto   | Exactly two writes reached the mock PLC (the injection and one correction), and the readback returned to the original value |
| Alert  | Exactly one write (the injection), and the readback kept the wrong value throughout |
| Halt   | As Alert, plus resource phase `Failed` |

Anything else is `FAIL`, with the reasons in `verdict_reasons[]`.

## Why this matters

The proof is not "look, the operator does something." It is a
machine-checkable property of the system:

> **An operator that auto-corrects an Alert-policy register is broken,
> even if everything else looks fine.**

That property is asserted in CI via `.github/workflows/e2e-proof.yml`,
which runs each policy in its own kind cluster on every PR and uploads the
artifacts.

## How to extend

To add a new register or a new policy, edit
`k8s/sample-plc.yaml`, re-run `make flagship-proof`,
and inspect the new `drift-after.json`. The verdict is the test.

To add a new Modbus device class, edit `crates/operator/src/plc_client.rs`.
The current implementation is single-protocol (Modbus TCP), and the CRD accepts
no other protocol.
