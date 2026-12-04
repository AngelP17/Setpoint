/// Whether this process may reconcile. Followers must not read or write the PLC.
pub fn admit_reconcile(is_leader: bool) -> bool {
    is_leader
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteGate {
    Apply(u16),
    Stale,
}

/// A correction is safe only when the spec generation and desired value
/// still match the values the decision was computed from.
/// A restart loads both from the API; it does not keep an in-memory desired value.
pub fn gate_auto_write(
    observed_generation: i64,
    latest_generation: i64,
    decided_desired: u16,
    latest_desired: Option<u16>,
) -> WriteGate {
    match latest_desired {
        Some(value) if observed_generation == latest_generation && decided_desired == value => {
            WriteGate::Apply(value)
        }
        _ => WriteGate::Stale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::thread;

    #[test]
    fn follower_is_not_admitted() {
        assert!(admit_reconcile(true));
        assert!(!admit_reconcile(false));
    }

    #[test]
    fn spec_change_between_decision_and_write_is_rejected() {
        assert_eq!(gate_auto_write(1, 1, 100, Some(100)), WriteGate::Apply(100));
        assert_eq!(gate_auto_write(1, 2, 100, Some(80)), WriteGate::Stale);
        assert_eq!(gate_auto_write(1, 1, 100, Some(80)), WriteGate::Stale);
        assert_eq!(gate_auto_write(1, 1, 100, None), WriteGate::Stale);
    }

    #[test]
    fn concurrent_spec_changes_never_write_a_stale_desired_value() {
        struct Spec {
            generation: i64,
            desired: u16,
        }

        let spec = Arc::new(Mutex::new(Spec {
            generation: 1,
            desired: 100,
        }));
        let history = Arc::new(Mutex::new(vec![(1_i64, 100_u16)]));
        let applied = Arc::new(Mutex::new(Vec::<(i64, u16)>::new()));
        let mut handles = Vec::new();

        for id in 0..4_u16 {
            let spec = Arc::clone(&spec);
            let history = Arc::clone(&history);
            handles.push(thread::spawn(move || {
                for step in 0..40 {
                    let mut current = spec.lock().expect("spec");
                    current.generation += 1;
                    current.desired = 300 + id * 20 + (step % 5);
                    history
                        .lock()
                        .expect("history")
                        .push((current.generation, current.desired));
                }
            }));
        }

        for _ in 0..4 {
            let spec = Arc::clone(&spec);
            let applied = Arc::clone(&applied);
            handles.push(thread::spawn(move || {
                for _ in 0..40 {
                    let (observed_generation, observed_desired) = {
                        let current = spec.lock().expect("spec");
                        (current.generation, current.desired)
                    };
                    thread::yield_now();
                    let (latest_generation, latest_desired) = {
                        let current = spec.lock().expect("spec");
                        (current.generation, Some(current.desired))
                    };
                    if let WriteGate::Apply(value) = gate_auto_write(
                        observed_generation,
                        latest_generation,
                        observed_desired,
                        latest_desired,
                    ) {
                        applied
                            .lock()
                            .expect("applied")
                            .push((observed_generation, value));
                    }
                }
            }));
        }

        for handle in handles {
            handle.join().expect("worker");
        }

        let (settled_generation, settled_desired) = {
            let current = spec.lock().expect("spec");
            (current.generation, current.desired)
        };
        assert_eq!(
            gate_auto_write(
                settled_generation,
                settled_generation,
                settled_desired,
                Some(settled_desired)
            ),
            WriteGate::Apply(settled_desired)
        );

        let history = history.lock().expect("history");
        let applied = applied.lock().expect("applied");
        for (generation, value) in applied.iter() {
            let expected = history
                .iter()
                .find(|(stored_generation, _)| stored_generation == generation)
                .map(|(_, desired)| *desired);
            assert_eq!(expected, Some(*value));
        }
    }
}
