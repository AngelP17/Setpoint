# Supported versions

Setpoint is proven against a simulated Modbus TCP device and a disposable Kubernetes cluster. Physical PLC validation is **pending**.

Halt marks an `IndustrialPLC` `Failed` and does not write the register. It is an operator status, not a safety-certified industrial emergency stop.

## Kubernetes

**Minimum: 1.28.0**

The operator is compiled with the `k8s-openapi` feature `v1_28`. The chart declares:

```yaml
kubeVersion: ">=1.28.0-0"
```

That floor is the oldest API surface this repo claims. The Helm installation proof (`make helm-install-proof`, workflow `.github/workflows/helm-install.yml`) creates a kind v0.23.0 cluster with `kindest/node:v1.28.15`, installs `charts/setpoint`, waits for the deployment, and checks that `industrialplcs.setpoint.io` exists. The same run then scales the operator to two replicas and deletes the lease holder.

The operator uses stable APIs that 1.28 already serves: custom resources, `apps/v1` Deployments, `coordination.k8s.io/v1` Leases, and core ConfigMaps. Clusters newer than 1.28 are the expected target. Clusters older than 1.28 are not supported.

When reusing a ServiceAccount with `serviceAccount.create=false`, set `serviceAccount.name` and provision the required RBAC separately. The chart does not create or bind that account.

## Rust

**Minimum: Rust 1.88** (`rust-version` in the workspace `Cargo.toml`).

That floor is the highest `rust-version` declared by the crates the unlocked workspace resolves today (1.88, from the `icu_*`, `pest`, and `encoding_rs` releases). CI job `msrv` in `.github/workflows/ci.yml` tests the workspace with Rust 1.88.0. The other Rust jobs use stable. `Cargo.lock` is gitignored, so a future dependency release can raise this floor; when it does, update `rust-version`, this document, and the `msrv` job together.

## What is not supported

- Device-side fencing. Lease expiry and a pre-write generation re-read reduce stale writes; they cannot make a Kubernetes spec change atomic with a Modbus write or cancel a request already accepted by the device. A process loss before status persistence can also lose the correction cooldown record.
- Physical PLC hardware. Every current proof uses `crates/mock-plc` or an in-process Modbus peer. Label those results simulated.
- Treating Halt as a certified emergency stop or a hardware safety function.
