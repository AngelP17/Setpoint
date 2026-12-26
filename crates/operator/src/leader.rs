use chrono::{DateTime, Utc};
use k8s_openapi::api::coordination::v1::{Lease, LeaseSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{MicroTime, ObjectMeta};
use kube::api::PostParams;
use kube::{Api, Client};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

pub const DEFAULT_LEASE_DURATION_SECS: i64 = 15;

// Reserve seven seconds of the remote Lease for a bounded Modbus operation.
// This is a conservative local deadline, not device-side fencing.
const LOCAL_LEADERSHIP_TTL: Duration = Duration::from_secs(8);
const LEASE_REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
static LEADER_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

fn leadership_valid_until(deadline: Option<Instant>, now: Instant) -> bool {
    deadline.is_some_and(|deadline| now < deadline)
}

pub fn is_leader() -> bool {
    LEADER_UNTIL
        .lock()
        .is_ok_and(|deadline| leadership_valid_until(*deadline, Instant::now()))
}

fn set_leader_until(deadline: Option<Instant>) {
    if let Ok(mut stored) = LEADER_UNTIL.lock() {
        *stored = deadline;
    }
}

#[cfg(test)]
pub(crate) fn set_leadership_for_test(held: bool) {
    set_leader_until(held.then(|| Instant::now() + Duration::from_secs(60)));
}

/// `Ok(true)` keeps leadership. A lost race or an API error steps down.
pub fn leadership_after_attempt(acquired: Option<bool>) -> bool {
    acquired.unwrap_or(false)
}

pub fn get_holder_id() -> String {
    std::env::var("POD_NAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| format!("setpoint-operator-{}", std::process::id()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseSnapshot {
    pub holder_identity: String,
    pub lease_duration_seconds: i64,
    pub renew_time: DateTime<Utc>,
    pub acquire_time: DateTime<Utc>,
    pub lease_transitions: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseProposal {
    pub holder_identity: String,
    pub lease_duration_seconds: i32,
    pub acquire_time: DateTime<Utc>,
    pub renew_time: DateTime<Utc>,
    pub lease_transitions: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseDecision {
    Claim(LeaseProposal),
    StandDown,
}

/// Decide whether `holder_id` may write the lease at `now`.
/// A foreign holder is expired only when the age is strictly greater than the duration.
pub fn decide_lease(
    current: Option<&LeaseSnapshot>,
    holder_id: &str,
    now: DateTime<Utc>,
) -> LeaseDecision {
    let Some(current) = current else {
        return LeaseDecision::Claim(LeaseProposal {
            holder_identity: holder_id.to_string(),
            lease_duration_seconds: DEFAULT_LEASE_DURATION_SECS as i32,
            acquire_time: now,
            renew_time: now,
            lease_transitions: 1,
        });
    };

    let age = (now - current.renew_time).num_seconds();
    let expired = age > current.lease_duration_seconds;
    let ours = current.holder_identity == holder_id;
    if !(ours || expired) {
        return LeaseDecision::StandDown;
    }

    LeaseDecision::Claim(LeaseProposal {
        holder_identity: holder_id.to_string(),
        lease_duration_seconds: DEFAULT_LEASE_DURATION_SECS as i32,
        acquire_time: if ours { current.acquire_time } else { now },
        renew_time: now,
        lease_transitions: if ours {
            current.lease_transitions
        } else {
            current.lease_transitions.saturating_add(1)
        },
    })
}

pub async fn start_leader_election(client: Client, namespace: String) {
    let holder_id = get_holder_id();
    info!(
        "Starting lease leader election with holder ID: {}",
        holder_id
    );

    let lease_api: Api<Lease> = Api::namespaced(client, &namespace);
    let lease_name = "setpoint-operator-lease";

    tokio::spawn(async move {
        loop {
            let started_at = Instant::now();
            let acquired = match tokio::time::timeout(
                LEASE_REQUEST_TIMEOUT,
                try_acquire_or_renew_lease(&lease_api, lease_name, &holder_id),
            )
            .await
            {
                Ok(Ok(acquired)) => Some(acquired),
                Ok(Err(err)) => {
                    error!("Leader election error: {:?}", err);
                    None
                }
                Err(_) => {
                    warn!("Lease request timed out; stepping down");
                    None
                }
            };
            let old_leader = is_leader();
            let deadline =
                leadership_after_attempt(acquired).then_some(started_at + LOCAL_LEADERSHIP_TTL);
            set_leader_until(deadline);
            let now_leader = is_leader();
            if now_leader && !old_leader {
                info!("Acquired leadership lock!");
            } else if !now_leader && old_leader {
                warn!("Lost leadership lock!");
            }

            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

fn snapshot_from_lease(lease: &Lease, now: DateTime<Utc>) -> LeaseSnapshot {
    let spec = lease.spec.clone().unwrap_or_default();
    LeaseSnapshot {
        holder_identity: spec.holder_identity.unwrap_or_default(),
        lease_duration_seconds: i64::from(
            spec.lease_duration_seconds
                .unwrap_or(DEFAULT_LEASE_DURATION_SECS as i32),
        ),
        renew_time: spec.renew_time.map(|time| time.0).unwrap_or(now),
        acquire_time: spec.acquire_time.map(|time| time.0).unwrap_or(now),
        lease_transitions: spec.lease_transitions.unwrap_or(0),
    }
}

fn proposal_to_spec(proposal: &LeaseProposal) -> LeaseSpec {
    LeaseSpec {
        holder_identity: Some(proposal.holder_identity.clone()),
        lease_duration_seconds: Some(proposal.lease_duration_seconds),
        acquire_time: Some(MicroTime(proposal.acquire_time)),
        renew_time: Some(MicroTime(proposal.renew_time)),
        lease_transitions: Some(proposal.lease_transitions),
    }
}

async fn try_acquire_or_renew_lease(
    api: &Api<Lease>,
    name: &str,
    holder_id: &str,
) -> Result<bool, kube::Error> {
    let now = Utc::now();

    match api.get(name).await {
        Ok(lease) => {
            let snapshot = snapshot_from_lease(&lease, now);
            match decide_lease(Some(&snapshot), holder_id, now) {
                LeaseDecision::StandDown => Ok(false),
                LeaseDecision::Claim(proposal) => {
                    let mut new_lease = lease;
                    new_lease.spec = Some(proposal_to_spec(&proposal));
                    match api.replace(name, &PostParams::default(), &new_lease).await {
                        Ok(_) => Ok(true),
                        Err(err) => {
                            warn!("Failed to renew lease (possibly conflict): {}", err);
                            Ok(false)
                        }
                    }
                }
            }
        }
        Err(kube::Error::Api(ref err)) if err.code == 404 => {
            let LeaseDecision::Claim(proposal) = decide_lease(None, holder_id, now) else {
                return Ok(false);
            };
            info!("Lease not found, creating a new one: {}", name);
            let new_lease = Lease {
                metadata: ObjectMeta {
                    name: Some(name.to_string()),
                    ..Default::default()
                },
                spec: Some(proposal_to_spec(&proposal)),
            };
            match api.create(&PostParams::default(), &new_lease).await {
                Ok(_) => Ok(true),
                Err(err) => {
                    warn!("Failed to create lease: {}", err);
                    Ok(false)
                }
            }
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Clone, Debug)]
    struct MemoryLease {
        snapshot: Option<LeaseSnapshot>,
        resource_version: u64,
    }

    fn commit(
        store: &Mutex<MemoryLease>,
        read_version: u64,
        snapshot: Option<LeaseSnapshot>,
        holder: &str,
        now: DateTime<Utc>,
    ) -> bool {
        let decision = decide_lease(snapshot.as_ref(), holder, now);
        let LeaseDecision::Claim(proposal) = decision else {
            return false;
        };
        let mut guard = store.lock().expect("lease");
        if guard.resource_version != read_version {
            return false;
        }
        guard.snapshot = Some(LeaseSnapshot {
            holder_identity: proposal.holder_identity,
            lease_duration_seconds: i64::from(proposal.lease_duration_seconds),
            renew_time: proposal.renew_time,
            acquire_time: proposal.acquire_time,
            lease_transitions: proposal.lease_transitions,
        });
        guard.resource_version += 1;
        true
    }

    fn observe(store: &Mutex<MemoryLease>, holder: &str, now: DateTime<Utc>) -> bool {
        let (snapshot, version) = {
            let guard = store.lock().expect("lease");
            (guard.snapshot.clone(), guard.resource_version)
        };
        commit(store, version, snapshot, holder, now)
    }

    #[test]
    fn local_leadership_expires_even_without_renewal_progress() {
        let start = Instant::now();
        let deadline = start + LOCAL_LEADERSHIP_TTL;
        assert!(!leadership_valid_until(None, start));
        assert!(leadership_valid_until(Some(deadline), start));
        assert!(!leadership_valid_until(Some(deadline), deadline));
        assert!(!leadership_valid_until(
            Some(deadline),
            deadline + Duration::from_secs(1),
        ));
    }

    #[test]
    fn lease_errors_step_down() {
        assert!(leadership_after_attempt(Some(true)));
        assert!(!leadership_after_attempt(Some(false)));
        assert!(!leadership_after_attempt(None));
    }

    #[test]
    fn stale_resource_version_loses_the_race() {
        let store = Mutex::new(MemoryLease {
            snapshot: None,
            resource_version: 0,
        });
        let now = Utc::now();
        assert!(commit(&store, 0, None, "pod-a", now));
        assert!(!commit(&store, 0, None, "pod-b", now));
        let holder = store
            .lock()
            .expect("lease")
            .snapshot
            .as_ref()
            .unwrap()
            .holder_identity
            .clone();
        assert_eq!(holder, "pod-a");
    }

    #[test]
    fn two_replicas_elect_one_leader_and_fail_over_after_expiry() {
        let store = Mutex::new(MemoryLease {
            snapshot: None,
            resource_version: 0,
        });
        let t0 = Utc::now();
        assert!(observe(&store, "pod-a", t0));
        assert!(!observe(&store, "pod-b", t0));

        let t1 = t0 + chrono::Duration::seconds(5);
        assert!(observe(&store, "pod-a", t1));
        assert!(!observe(&store, "pod-b", t1));
        assert_eq!(
            store
                .lock()
                .expect("lease")
                .snapshot
                .as_ref()
                .unwrap()
                .lease_transitions,
            1
        );

        let still_held = t1 + chrono::Duration::seconds(DEFAULT_LEASE_DURATION_SECS);
        assert!(!observe(&store, "pod-b", still_held));

        let expired = t1 + chrono::Duration::seconds(DEFAULT_LEASE_DURATION_SECS + 1);
        assert!(observe(&store, "pod-b", expired));
        let snapshot = store.lock().expect("lease").snapshot.clone().unwrap();
        assert_eq!(snapshot.holder_identity, "pod-b");
        assert_eq!(snapshot.lease_transitions, 2);
        assert!(!observe(&store, "pod-a", expired));
    }
}
