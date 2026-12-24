# Setpoint

> **GitOps for the factory floor.**
> A Kubernetes operator that reconciles industrial PLCs as first-class
> resources, with per-register remediation policies and a machine-checkable
> proof of behavior.

[![CI](https://github.com/AngelP17/Setpoint/actions/workflows/ci.yml/badge.svg)](https://github.com/AngelP17/Setpoint/actions/workflows/ci.yml)
[![E2E proof](https://github.com/AngelP17/Setpoint/actions/workflows/e2e-proof.yml/badge.svg)](https://github.com/AngelP17/Setpoint/actions/workflows/e2e-proof.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

```yaml
apiVersion: setpoint.io/v1
kind: IndustrialPLC
metadata:
  name: line-1-printer-plc
spec:
  deviceAddress: plc-1.factory.lan
  port: 502
  registers:
    - name: conveyor-speed
      address: 4001
      desiredValue: 2500
      remediation:
        strategy: Auto
        pollIntervalSecs: 5
    - name: print-head-position
      address: 4002
      desiredValue: 1200
      remediation:
        strategy: Alert       # detected, not auto-corrected
        pollIntervalSecs: 5
```

The desired state of every register is YAML that you keep in git and
apply with `kubectl` or your GitOps tool; the operator watches the
Kubernetes API, not git. It polls the device, detects drift, and applies
the per-register remediation policy. **Auto** writes the desired value
back and records `DriftDetected` and `DriftCorrected` events;
**Alert** emits a `Warning DriftDetected` event and bumps a metric
but does not write; **Halt** marks the resource `Failed`. Halt is an
operator status, not a safety-certified industrial emergency stop.
Physical PLC validation is pending; the proofs below use a simulated device.

## Run the flagship proof

The whole project is built around a single CI-checkable claim:

> An operator that auto-corrects an Alert-policy register is broken,
> even if everything else looks fine.

Reproduce it locally (needs Docker, kind, kubectl, Helm, Rust, jq and Python 3):

```sh
kind create cluster --name setpoint-e2e
make flagship-proof
cat artifacts/latest/proof.json          # combined verdict
cat artifacts/latest/Alert/report.md     # one folder per policy
```

This deploys the operator and a mock PLC to that cluster three times, once
each for Auto, Alert and Halt. Each run writes one wrong value to a
register over Modbus, then checks the status, an independent Modbus
readback and the mock PLC's write log, and records `PASS` or `FAIL`. It
also fails if the operator polls faster than the configured interval. The
same checks run in CI on every PR; see
[`.github/workflows/e2e-proof.yml`](.github/workflows/e2e-proof.yml).
The proof refuses any kubectl context other than `kind-setpoint-e2e`, because it deletes the CRD and workloads between runs. See [claim-to-proof matrix](docs/CLAIMS.md).

## What it looks like

<table>
<tr>
<td align="center"><b>Landing page</b></td>
<td align="center"><b>Evidence section</b></td>
</tr>
<tr>
<td><img src="docs/screenshots/landing-home.png" alt="Setpoint landing page hero and platform overview" width="480" /></td>
<td><img src="docs/screenshots/landing-proof.png" alt="Setpoint proof section with example command output, trace and report" width="480" /></td>
</tr>
<tr>
<td align="center"><b>Control loop</b></td>
<td align="center"><b>YAML builder</b></td>
</tr>
<tr>
<td><img src="docs/screenshots/landing-flow.png" alt="Setpoint 'One control loop. Three ways to react.' section" width="480" /></td>
<td><img src="docs/screenshots/landing-shape.png" alt="Setpoint 'Shape the resource before it hits the cluster.' YAML builder" width="480" /></td>
</tr>
<tr>
<td align="center"><b>Console</b></td>
<td align="center"><b>Flagship proof</b></td>
</tr>
<tr>
<td><img src="docs/screenshots/landing-console.png" alt="Setpoint console dashboard reading a local API server with simulated PLCs" width="480" /></td>
<td><img src="docs/screenshots/05-kubectl-events-drift.png" alt="kubectl events showing DriftDetected warnings" width="480" /></td>
</tr>
</table>

The screenshots above are static captures committed under
`docs/screenshots/`. For a live view, run the local demo
(see [Flagship demo path](#flagship-demo-path) below).

## Install

### Helm

The chart is not published to a Helm repository yet, so install it from
this checkout with a locally built image (the same path the
`helm install` CI workflow exercises on kind):

```sh
docker build -t setpoint-operator:latest -f Dockerfile.operator .
kind load docker-image setpoint-operator:latest   # or push to your own registry
helm install setpoint ./charts/setpoint \
  --set image.repository=setpoint-operator \
  --set image.tag=latest \
  --set image.pullPolicy=IfNotPresent
```

### Raw manifests

```sh
kubectl apply -f k8s/crd.yaml
kubectl apply -f k8s/rbac.yaml
kubectl apply -f k8s/deployment.yaml
kubectl apply -f config/samples/industrialplc-line1.yaml
```

The sample targets an in-cluster `setpoint-mock-plc` service on
port 5502; deploy `k8s/mock-plc.yaml` first if you don't have real
hardware. `k8s/deployment.yaml` points at
`ghcr.io/angelp17/setpoint-operator:latest`, which has no public release
yet, so build and push your own image or use `k8s/deployment-local.yaml`
(imagePullPolicy: Never) with images loaded into kind.

## Development

### Prerequisites

The repo uses different toolchains depending on which part you are
working on:

- Rust and Cargo for the workspace binaries
- Docker for local images and compose services
- `kubectl` and Helm for cluster packaging and deployment
- `jq` for proof artifact generation
- `kind` for the proof and the demo (the proof requires it)
- Node/npm for the `landing/` Next.js app

`ci-local.sh` checks for `cargo`, `docker`, `helm`, and `kubectl`
up front, and skips some optional checks when `trivy` or `kind`
are not installed.

### Flagship demo path

This is the path a reviewer can run end to end. Every command is
discoverable from `Makefile`, `landing/package.json`, or
`scripts/flagship-proof.sh`.

1. Install JS deps and verify the frontend builds and typechecks:
   ```sh
   npm --prefix landing install
   cd landing && npm exec -- tsc --noEmit
   npm --prefix landing run build
   ```
2. Build and test the Rust workspace:
   ```sh
   make fmt
   make lint
   make test
   make build
   ```
3. Lint and render the Helm chart:
   ```sh
   make helm-lint
   make helm-template
   ```
4. Build the local images, load them into a kind cluster, and start the
   demo (operator + mock PLC + Axum API gateway on port 8081 + Next.js dev
   server on port 3000). `make demo` does not create the cluster or build
   images itself:
   ```sh
   kind create cluster --name setpoint-demo
   make build-images-local
   kind load docker-image setpoint-operator:latest setpoint-mock-plc:latest --name setpoint-demo
   make demo
   ```
5. Open `http://localhost:3000/` for the marketing page and
   `http://localhost:3000/console` for the live console. The console
   reports whether it is reading the Axum API or the bundled replica.
6. From a second terminal, exercise each per-policy drift injector:
   ```sh
   make demo-drift-conveyor   # Auto strategy: operator writes the value back
   make demo-drift-printhead  # Alert strategy: detected, never written
   make demo-drift-halt       # Halt strategy: IndustrialPLC marked Failed
   ```
7. Tear down: `make demo-cleanup`.
8. Reproduce the CI proof locally: `make flagship-proof`. It needs the
   `setpoint-e2e` cluster from the top of this page.

### Common commands

From the repo root:

```sh
make build            # cargo build --release --workspace
make build-debug      # cargo build --workspace
make fmt              # cargo fmt --all -- --check
make fmt-fix          # cargo fmt --all
make lint             # cargo clippy --workspace --all-targets -- -D warnings
make test             # cargo test --workspace
make ci-local         # local CI bundle
make helm-lint        # helm lint charts/setpoint
make helm-template    # render chart locally
make k8s-apply        # apply raw manifests for local cluster work
make k8s-delete       # remove raw manifests
make obs-up           # start Prometheus (9090) + Grafana (3001)
make obs-down         # stop Prometheus + Grafana
make demo             # start local demo environment
make demo-cleanup     # stop demo resources and local processes
make demo-drift-conveyor   # inject drift into the Auto conveyor register
make demo-drift-printhead  # inject drift into the Alert print-head register
make demo-drift-halt       # Halt policy: mark the IndustrialPLC Failed
make helm-install-proof    # clean kind 1.28 install, then lease failover
make flagship-proof   # run the proof end to end
make proof-cleanup    # clean resources created by the proof
make proof-report     # regenerate report from captured artifacts
```

For the landing app:

```sh
npm --prefix landing install
npm --prefix landing run dev
npm --prefix landing run build
npm --prefix landing run start
npm --prefix landing run lint
cd landing && npm exec -- tsc --noEmit
```

For the API gateway (used by the console demo):

```sh
cargo run -p api
curl http://localhost:8081/api/health
```

There is no dedicated root-level JavaScript task runner. The TypeScript
typecheck command above is derived from the checked-in `landing/tsconfig.json`
and local `typescript` dependency.

### Console, mock data, and the API

The `/console` route is a typed Next.js client that talks to the
`crates/api` Axum gateway on `http://localhost:8081`. When the
gateway is offline, the console surfaces a "Demo data fallback"
banner and reads from a typed bundled replica so the layout is
still exercisable. The SSE stream
(`/api/stream/events`) is always demo data. `/api/audit` returns the
operator's signed chain when the operator is reachable on
`localhost:8080`, and an empty chain otherwise. Payloads say which:
`isMock` and `source`.

## How it works

```
┌──────────┐  watch  ┌─────────────┐  poll  ┌──────────────┐
│  git /   │ ──────▶ │  Setpoint   │ ─────▶ │  Modbus PLC  │
│  kubectl │ ◀────── │  operator   │ ◀───── │  (registers) │
└──────────┘  patch  └─────────────┘  write └──────────────┘
                              │
                              ▼
                     ┌──────────────────┐
                     │  setpoint_*      │
                     │  Prometheus      │
                     │  metrics         │
                     └──────────────────┘
                              │
                              ▼
                  ┌────────────────────────┐
                  │  Warning DriftDetected │
                  │  / Normal              │
                  │  DriftCorrected events │
                  └────────────────────────┘
```

The full architecture, including failure modes and reconciliation
loop, lives in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Repository layout

```
crates/
  operator/         the Kubernetes operator (reconciler + metrics)
  setpointctl/      CLI (get-status, describe, plan, watch, sync, list)
  mock-plc/         Modbus TCP server with optional chaos mode
  drift-simulator/  overwrites a register on demand for the proof run
  api/              Axum gateway used by the console (typed health, audit, events, simulate-policy)
k8s/                raw manifests (CRD, RBAC, deployment, sample, mock)
charts/setpoint/    Helm chart
config/samples/     reference IndustrialPLC resources
docs/               architecture, ADRs, executive summary, proof
artifacts/          proof run output (not committed)
scripts/            proof, Helm install and leader failover scripts
landing/
  app/              marketing page and /console route
  components/       marketing page sections (nav, hero, proof bento, etc.)
```

Generated or local-output directories that agents should usually leave
alone:

- `target/`
- `artifacts/latest/`
- `landing/.next/`
- `landing/node_modules/`

Files with generated or machine-output characteristics that agents
should not edit unless the task requires it:

- `landing/package-lock.json`
- `landing/next-env.d.ts`

## Architecture Decision Records

| ADR | Decision |
| --- | -------- |
| [001](docs/adr/001-why-rust-operator.md) | Use Rust + kube-rs for the operator |
| [002](docs/adr/002-modbus-tcp-strategy.md) | Target Modbus TCP first |
| [003](docs/adr/003-rename-to-setpoint.md) | Rename the project from FabGitOps to Setpoint |

## Documentation

- [Executive summary](docs/executive-summary.md) — one-pager, non-technical
- [Proof of concept](docs/proof.md) — technical deep-dive on the proof run
- [Live demo script](docs/demo-script.md) — 5-minute demo walkthrough
- [Architecture](docs/ARCHITECTURE.md) — system design
- [Screenshots capture list](docs/screenshots/README.md) — what to capture, how

## Verification

The current CI contract is defined by:

- [`.github/workflows/ci.yml`](.github/workflows/ci.yml) for `fmt`, `clippy`,
  `cargo test`, release build, and Helm lint/template checks
- [`.github/workflows/e2e-proof.yml`](.github/workflows/e2e-proof.yml) for the
  kind-based flagship proof run

If you are making documentation-only changes, the cheapest meaningful
verification steps are usually:

```sh
make fmt
make lint
make test
make helm-lint
npm --prefix landing run build
cd landing && npm exec -- tsc --noEmit
```

Run `make flagship-proof` when the task affects the proof flow, manifests,
or behavior claims tied to the end-to-end demo.

## Limitations

- Tested only against a simulated Modbus device. No physical PLC has been connected.
- No load test: there is no figure for how many PLCs one operator can handle.
- The audit ledger file is on an `emptyDir` in the shipped manifests and is never pruned. Only deletion records are copied to a ConfigMap.
- `Cargo.lock` is not committed, so builds resolve current dependency versions.
- On Linux, the Prometheus container started by `make obs-up` cannot reach a port-forward on loopback. See [Architecture](docs/ARCHITECTURE.md#metrics).

- Drift demo commands (`make demo-drift-conveyor`, `make demo-drift-printhead`,
  `make demo-drift-halt`) only work after `make demo` has port-forwarded the
  in-cluster mock PLC to `127.0.0.1:5502`.

## License

MIT. See [LICENSE](LICENSE).

Supported Kubernetes and Rust versions are in [docs/SUPPORT.md](docs/SUPPORT.md). To prove one policy only, run `PROOF_POLICY=Halt DRIFT_REGISTER=4003 DRIFT_VALUE=1 ./scripts/flagship-proof.sh`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for setup, policy proof commands and pull request expectations.
