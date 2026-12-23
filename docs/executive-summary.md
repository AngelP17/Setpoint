# Setpoint — Executive Summary

> **GitOps for the factory floor.**

## The problem

Industrial PLCs sit at the bottom of the automation stack, but the cloud-native
control plane (Kubernetes) sits at the top. When something on the
plant floor overwrites a register, the systems above it may not notice. The
value in the PLC and the value someone intended drift apart, and nobody can
say when it happened.

## What Setpoint is

Setpoint is a Kubernetes operator that reconciles industrial PLCs as
first-class Kubernetes resources. The desired state of every register lives
in a git-tracked `IndustrialPLC` YAML; the operator polls the live device,
detects drift, and applies a per-register remediation policy:

- **Auto** — write the desired value back. For drift you want fixed and logged.
- **Alert** — emit a Warning event and bump a metric, but do not write.
  For drift that needs a human at the panel.
- **Halt** — mark the resource `Failed` and do not write the register. For
  drift that should never be auto-corrected. Halt is an operator status, not
  a safety-certified industrial emergency stop.

Per-register policies live next to the register they govern, so the
"conveyor belt can self-correct, the print head needs a human" rule is
visible in the YAML that ships it.

## What Setpoint proves

`make flagship-proof` runs an end-to-end check, once per policy, on a
disposable kind cluster with a simulated PLC:

1. Boot the operator, the mock PLC, and the flagship sample.
2. Wait for convergence — every register in sync.
3. Write one wrong value to the register under test.
4. Read the register back independently and capture status, events, metrics, and logs.
5. Aggregate into a single `proof.json` with a PASS/FAIL verdict.

The verdict is binary: did the operator detect the drift, and did it
respect the per-register policy? If a future change breaks either
property, the proof fails before the change ships.

## Where Setpoint lives

Setpoint is a single Cargo workspace with five crates:

| Crate              | What it does                                     |
| ------------------ | ------------------------------------------------ |
| `operator`         | The Kubernetes operator. Reconciler + metrics.   |
| `setpointctl`      | CLI. `get-status`, `describe`, `plan`, `watch`, `sync`, `list`.      |
| `mock-plc`         | Modbus TCP server with optional chaos mode.      |
| `drift-simulator`  | Connects to a Modbus device and overwrites a register. |
| `api`              | Axum gateway used by the web console.             |

It ships with a Helm chart, raw `k8s/` manifests, CI workflows, a
Grafana dashboard, a Next.js landing + console, and a sample
`IndustrialPLC` for the flagship proof run.

## What's not here

Setpoint is a working prototype, not a product. It speaks Modbus TCP only.
It has never been connected to a physical PLC, and it has not been load
tested. Siemens S7, EtherNet/IP and OPC UA are out of scope.
