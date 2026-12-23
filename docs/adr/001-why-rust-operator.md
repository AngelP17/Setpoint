# ADR 001: Use Rust for Kubernetes Operator

## Status

**Accepted**

## Context

Setpoint requires a Kubernetes operator to manage Industrial PLC resources. The operator needs to:
- Reconcile PLC state continuously with minimal latency
- Handle Modbus TCP communication with industrial hardware
- Run reliably for extended periods without restarts
- Provide real-time metrics for observability

The two primary language options for Kubernetes operators are:
1. **Go** - The "official" language with kubebuilder/controller-runtime
2. **Rust** - Using kube-rs library

## Decision

We will use **Rust** (with kube-rs) to build the Setpoint operator.

## Consequences

### Positive

These are the reasons at the time of the decision. No Go version was built, so nothing here is a measured comparison.

1. **No garbage collector**: No GC pauses. With polling every few seconds this makes little practical difference; it would matter only at much shorter intervals.

2. **Memory Safety**: Safe Rust rules out use-after-free and data races at compile time. It does not prevent memory leaks.

3. **Footprint**: Expected lower memory use than a Go operator. Not measured.

4. **Type Safety**: Rust's type system catches errors at compile time, reducing runtime failures in production.

5. **Modbus Ecosystem**: The `tokio-modbus` crate provides robust async Modbus TCP support.

### Negative

1. **Learning Curve**: Team members may need to learn Rust's ownership model and async patterns.

2. **Ecosystem Maturity**: While kube-rs is production-ready, it has fewer examples than controller-runtime.

3. **Build Times**: Rust compile times are longer than Go, potentially impacting CI/CD speed.

## Alternatives Considered

### Go (controller-runtime)

**Pros:**
- Official Kubernetes SDK
- Extensive documentation and community
- Fast compile times

**Cons:**
- GC pauses can disrupt timing-sensitive reconciliation
- Runtime panics possible due to nil pointer dereferences
- Higher memory usage

**Verdict:** Rejected in favor of Rust's type system and the `tokio-modbus` crate.

### Python (kopf)

**Pros:**
- Rapid development
- Easy to read

**Cons:**
- GIL limits concurrency
- High memory usage
- Slow execution

**Verdict:** Rejected due to performance and reliability concerns.

## References

- [kube-rs documentation](https://docs.rs/kube/)
- [Rust Kubernetes Operators](https://rust-on-nails.com/docs/kubernetes-operators/)
- [Comparing Go and Rust for Kubernetes Operators](https://www.youtube.com/watch?v=IaK4P0dE3zQ)
