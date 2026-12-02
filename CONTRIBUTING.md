# Contributing to Setpoint

Use a stable Rust toolchain with rustfmt and clippy. The repository's CI uses
stable Rust. Install Docker, kind, kubectl, Helm, jq and Python 3 for the
simulation proof.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
kind create cluster --name setpoint-e2e
make flagship-proof
kind delete cluster --name setpoint-e2e
```

Use a disposable cluster. The proof replaces its own Kubernetes workloads and
injects drift into a simulated PLC. Run the final command even if the proof
fails. The combined verdict is in `artifacts/latest/proof.json`. Each policy's
subdirectory contains its inputs and observations.

Link any claim you change to a test or a reproducible command. For reconciliation
changes, describe the expected status and writes for all three policies and
include the relevant proof output with the pull request.
