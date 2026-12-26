use crate::crd::{IndustrialPLC, IndustrialPLCStatus, RemediationStrategy};
use crate::metrics::OperatorMetrics;
use crate::plc_client::{build_adapter, PLCAdapter};
use crate::reconcile_safety::{admit_reconcile, gate_auto_write, WriteGate};
use chrono::{DateTime, Utc};
use kube::api::{Api, Patch, PatchParams};
use kube::runtime::controller::Action;
use kube::runtime::events::{Event, EventType, Recorder, Reporter};
use kube::{Client, Resource, ResourceExt};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tracing::{error, info, warn};

/// Context passed to reconciliation
#[derive(Clone)]
pub struct Context {
    pub client: Client,
    pub metrics: Arc<OperatorMetrics>,
    pub reporter: Reporter,
}

/// Main reconciliation function.
///
/// Loops over each register in the spec, reads its current value, compares
/// to the desired value, and applies the per-register remediation policy.
pub async fn reconcile(plc: Arc<IndustrialPLC>, ctx: Arc<Context>) -> Result<Action, Error> {
    let name = plc.name_any();
    let namespace = plc.namespace().unwrap_or_default();

    // Admit reconciliation only with a fresh local lease grant.
    if !admit_reconcile(crate::leader::is_leader()) {
        info!(
            "Not the lease leader, skipping reconciliation for PLC: {}/{}",
            namespace, name
        );
        return Ok(Action::requeue(Duration::from_secs(10)));
    }

    let start = Instant::now();

    info!(
        "Reconciling PLC: {}/{} ({} register(s))",
        namespace,
        name,
        plc.spec.registers.len()
    );

    let api: Api<IndustrialPLC> = Api::namespaced(ctx.client.clone(), &namespace);
    let finalizer_name = "setpoint.io/finalizer";

    // 1. Check if the object is being deleted
    if let Some(_deletion_timestamp) = &plc.metadata.deletion_timestamp {
        info!("Deleting PLC resource: {}/{}", namespace, name);

        // Keep the finalizer until the deletion record is on disk and in the ConfigMap.
        let identity = crate::crypto::ResourceIdentity {
            namespace: namespace.clone(),
            name: name.clone(),
            uid: plc.metadata.uid.clone().unwrap_or_default(),
        };
        let audit_block = crate::crypto::ensure_deletion_block(&identity)
            .map_err(|err| Error::Audit(err.to_string()))?;
        crate::audit_retention::retain_deletion_event(&ctx.client, &namespace, &audit_block)
            .await
            .map_err(Error::Audit)?;
        info!("Deletion audit block retained: hash={}", audit_block.hash);

        // Remove the finalizer
        let mut finalizers = plc.metadata.finalizers.clone().unwrap_or_default();
        if let Some(pos) = finalizers.iter().position(|f| f == finalizer_name) {
            finalizers.remove(pos);
            let patch = serde_json::json!({
                "metadata": {
                    "finalizers": finalizers
                }
            });
            api.patch(&name, &PatchParams::default(), &Patch::Merge(patch))
                .await
                .map_err(Error::Kube)?;
        }
        return Ok(Action::await_change());
    }

    // 2. Ensure our finalizer is registered if not being deleted
    let mut finalizers = plc.metadata.finalizers.clone().unwrap_or_default();
    if !finalizers.iter().any(|f| f == finalizer_name) {
        finalizers.push(finalizer_name.to_string());
        let patch = serde_json::json!({
            "metadata": {
                "finalizers": finalizers
            }
        });
        api.patch(&name, &PatchParams::default(), &Patch::Merge(patch))
            .await
            .map_err(Error::Kube)?;
    }

    let mut status = plc
        .status
        .clone()
        .unwrap_or_else(|| IndustrialPLCStatus::new(&plc.spec));

    status.follow_spec(&plc.spec);

    // Update managed PLCs count
    let all_plcs = Api::<IndustrialPLC>::all(ctx.client.clone());
    if let Ok(plc_list) = all_plcs.list(&Default::default()).await {
        ctx.metrics.set_managed_plcs(plc_list.items.len() as i64);
    }

    // Create PLC client
    let plc_client = match build_adapter(
        &plc.spec.protocol,
        plc.spec.device_address.clone(),
        plc.spec.port,
    ) {
        Ok(client) => client,
        Err(err) => {
            ctx.metrics.set_connection_status(&name, false);
            mark_all_unread(&mut status);
            status.set_error(err.to_string());
            update_status(&api, &name, status).await?;
            return Ok(Action::requeue(Duration::from_secs(60)));
        }
    };
    let recorder = Recorder::new(
        ctx.client.clone(),
        ctx.reporter.clone(),
        plc.object_ref(&()),
    );

    // Health check
    match plc_client.health_check().await {
        Ok(true) => {
            ctx.metrics.set_connection_status(&name, true);
            info!("PLC {}/{} is reachable", namespace, name);
        }
        Ok(false) | Err(_) => {
            ctx.metrics.set_connection_status(&name, false);
            mark_all_unread(&mut status);
            status.set_error("PLC unreachable".to_string());
            update_status(&api, &name, status).await?;
            return Ok(Action::requeue(Duration::from_secs(10)));
        }
    }

    let observed_generation = plc.metadata.generation.unwrap_or(0);

    // Reconcile each register
    for register_spec in &plc.spec.registers {
        match reconcile_register(
            &ObservedSpec {
                api: &api,
                generation: observed_generation,
            },
            &name,
            register_spec,
            plc_client.as_ref(),
            &mut status,
            &recorder,
            &ctx.metrics,
        )
        .await
        {
            Ok(RegisterStep::Done) => {}
            Ok(RegisterStep::LeadershipLost) => {
                info!(
                    "Leadership expired before an Auto write to {}/{}",
                    namespace, name
                );
                // As below: a write made earlier in this pass still counts.
                let seen = plc.status.as_ref().and_then(|s| s.last_update.clone());
                save_after_losing_leadership(&api, &name, &seen, status).await?;
                return Ok(Action::requeue(Duration::from_secs(1)));
            }
            Ok(RegisterStep::SpecChanged) => {
                info!(
                    "Spec for {}/{} changed during reconcile; skipping writes until the next pass",
                    namespace, name
                );
                // Earlier registers in this pass may already have been corrected.
                // Save their cooldown bookkeeping before skipping the rest.
                update_status(&api, &name, status).await?;
                return Ok(Action::requeue(Duration::from_secs(1)));
            }
            Err(err) => {
                warn!(
                    "Register '{}' reconcile error on PLC {}/{}: {}",
                    register_spec.name, namespace, name, err
                );
            }
        }
    }

    let unread = status.unread_registers();
    if !unread.is_empty() {
        status.set_error(format!("Could not read register(s): {}", unread.join(", ")));
    }

    // Create cryptographic audit block
    let mut audit_registers = Vec::new();
    for r_spec in &plc.spec.registers {
        let current_val = status.register(&r_spec.name).and_then(|r| r.current_value);
        let strategy_str = match r_spec.remediation.strategy {
            RemediationStrategy::Auto => "Auto",
            RemediationStrategy::Alert => "Alert",
            RemediationStrategy::Halt => "Halt",
        }
        .to_string();

        audit_registers.push(crate::crypto::RegisterAuditState {
            name: r_spec.name.clone(),
            address: r_spec.address,
            desired_value: r_spec.desired_value,
            current_value: current_val,
            strategy: strategy_str,
        });
    }

    let action_taken = audit_action(&status).to_string();

    let audit_block = crate::crypto::generate_audit_block(
        &crate::crypto::ResourceIdentity {
            namespace: namespace.clone(),
            name: name.clone(),
            uid: plc.metadata.uid.clone().unwrap_or_default(),
        },
        audit_registers,
        action_taken,
    )
    .map_err(|err| Error::Audit(err.to_string()));

    // Persist status, also when the audit block failed: without the recorded write
    // attempts the next pass would ignore the cooldown and the hourly limit.
    update_status(&api, &name, status).await?;
    let audit_block = audit_block?;

    info!(
        "Cryptographic Audit Block generated: hash={}, prev_hash={}, signature={}",
        audit_block.hash, audit_block.prev_hash, audit_block.signature
    );

    // Record metrics
    let duration = start.elapsed().as_secs_f64();
    ctx.metrics.record_reconciliation_duration(&name, duration);

    // Requeue at the minimum poll interval across all registers
    let min_poll = plc
        .spec
        .registers
        .iter()
        .map(|r| r.remediation.poll_interval_secs)
        .min()
        .unwrap_or(5);

    Ok(Action::requeue(Duration::from_secs(min_poll)))
}

/// What the signed audit block says happened. "Reconciled" needs a matching read of
/// every register.
fn audit_action(status: &IndustrialPLCStatus) -> &'static str {
    if status.registers.iter().any(|r| r.drifted()) {
        "DriftDetected"
    } else if !status.unread_registers().is_empty() {
        "ReadFailed"
    } else {
        "Reconciled"
    }
}

fn mark_all_unread(status: &mut IndustrialPLCStatus) {
    for name in status
        .registers
        .iter()
        .map(|r| r.name.clone())
        .collect::<Vec<_>>()
    {
        status.mark_unread(&name);
    }
}

/// Reconcile a single register against the PLC.
enum RegisterStep {
    Done,
    LeadershipLost,
    SpecChanged,
}

struct ObservedSpec<'a> {
    api: &'a Api<IndustrialPLC>,
    generation: i64,
}

async fn reconcile_register(
    observed: &ObservedSpec<'_>,
    plc_name: &str,
    register_spec: &crate::crd::RegisterSpec,
    plc_client: &dyn PLCAdapter,
    status: &mut IndustrialPLCStatus,
    recorder: &Recorder,
    metrics: &OperatorMetrics,
) -> Result<RegisterStep, Error> {
    let reg_name = &register_spec.name;
    let strategy = &register_spec.remediation.strategy;
    let strategy_label = strategy_label(strategy);

    let current = read_or_mark_unread(plc_client, register_spec, status).await?;
    metrics.set_register_value(plc_name, reg_name, current);

    // 1. Gather all historical/rolling values for context
    let mut last_correction_at = None;
    let mut corrections_last_hour = 0;

    if let Some(rs) = status.register(reg_name) {
        if let Some(last_ts) = &rs.last_correction_at {
            if let Ok(last) = DateTime::parse_from_rfc3339(last_ts) {
                last_correction_at = Some(last.with_timezone(&Utc));
            }
        }

        // Count rolling corrections in the last hour
        let cutoff = Utc::now() - chrono::Duration::hours(1);
        corrections_last_hour = rs
            .recent_corrections
            .iter()
            .filter(|c| {
                if let Ok(dt) = DateTime::parse_from_rfc3339(&c.timestamp) {
                    dt.with_timezone(&Utc) > cutoff
                } else {
                    false
                }
            })
            .count() as u32;
    }

    let ctx = crate::policy::PolicyContext {
        plc_name: plc_name.to_string(),
        register_name: reg_name.clone(),
        desired_value: register_spec.desired_value,
        current_value: current,
        strategy: strategy.clone(),
        last_correction_at,
        corrections_last_hour,
        max_corrections_per_hour: register_spec.remediation.max_corrections_per_hour,
        cooldown_secs: register_spec.remediation.cooldown_secs,
    };

    // 2. Evaluate decision using PolicyEngine
    let decision = crate::policy::PolicyEngine::evaluate(&ctx);

    info!(
        "PLC '{}' register '{}' @{}: current={}, desired={}, strategy={}. Decision = {:?}",
        plc_name,
        reg_name,
        register_spec.address,
        current,
        register_spec.desired_value,
        strategy_label,
        decision
    );

    // 3. Act on Decision
    match decision {
        crate::policy::PolicyDecision::NoOp { .. } => {
            status.mark_synced(reg_name, current);
        }
        crate::policy::PolicyDecision::DetectOnly { reason } => {
            metrics.record_drift(plc_name, reg_name, strategy_label);
            status.mark_drift(reg_name, register_spec.desired_value, current);

            announce(
                recorder,
                Event {
                    type_: EventType::Warning,
                    reason: "DriftDetected".to_string(),
                    note: Some(reason),
                    action: "Reconcile".to_string(),
                    secondary: None,
                },
            )
            .await;
        }
        crate::policy::PolicyDecision::Halt { reason } => {
            metrics.record_drift(plc_name, reg_name, strategy_label);
            status.mark_drift(reg_name, register_spec.desired_value, current);
            status.set_error(reason.clone());

            announce(
                recorder,
                Event {
                    type_: EventType::Warning,
                    reason: "HaltTriggered".to_string(),
                    note: Some(reason),
                    action: "Reconcile".to_string(),
                    secondary: None,
                },
            )
            .await;
        }
        crate::policy::PolicyDecision::Skip { reason } => {
            warn!(
                "PLC '{}' register '{}' correction skipped: {}",
                plc_name, reg_name, reason
            );
            status.mark_drift(reg_name, register_spec.desired_value, current);
        }
        crate::policy::PolicyDecision::Correct {
            desired_value,
            reason,
        } => {
            metrics.record_drift(plc_name, reg_name, strategy_label);
            status.mark_drift(reg_name, desired_value, current);

            announce(
                recorder,
                Event {
                    type_: EventType::Warning,
                    reason: "DriftDetected".to_string(),
                    note: Some(reason),
                    action: "Reconcile".to_string(),
                    secondary: None,
                },
            )
            .await;

            let fresh = observed.api.get(plc_name).await.map_err(Error::Kube)?;
            let latest_generation = fresh.metadata.generation.unwrap_or(observed.generation);
            let latest_desired = fresh
                .spec
                .registers
                .iter()
                .find(|register| &register.name == reg_name)
                .map(|register| register.desired_value);
            match gate_auto_write(
                observed.generation,
                latest_generation,
                register_spec.desired_value,
                latest_desired,
            ) {
                WriteGate::Apply(_) => {
                    if !crate::leader::is_leader() {
                        return Ok(RegisterStep::LeadershipLost);
                    }
                    apply_auto_correction(
                        plc_name,
                        register_spec,
                        plc_client,
                        status,
                        recorder,
                        metrics,
                    )
                    .await?;
                }
                WriteGate::Stale => return Ok(RegisterStep::SpecChanged),
            }
        }
    }

    Ok(RegisterStep::Done)
}

async fn read_or_mark_unread(
    plc_client: &dyn PLCAdapter,
    register_spec: &crate::crd::RegisterSpec,
    status: &mut IndustrialPLCStatus,
) -> anyhow::Result<u16> {
    let read = plc_client.read_register(register_spec.address).await;
    if read.is_err() {
        status.mark_unread(&register_spec.name);
    }
    read
}

/// Writes the desired value and reads it back. The readback decides: an acknowledgement
/// does not show that the register took the value, and a missing one does not show that it
/// did not. Every attempt counts towards the cooldown and the hourly limit.
async fn write_and_confirm(
    plc_client: &dyn PLCAdapter,
    register_spec: &crate::crd::RegisterSpec,
    status: &mut IndustrialPLCStatus,
) -> anyhow::Result<()> {
    let desired = register_spec.desired_value;
    let written = plc_client
        .write_register(register_spec.address, desired)
        .await;
    match plc_client.read_register(register_spec.address).await {
        Ok(actual) if actual == desired => {
            status.mark_corrected(&register_spec.name, desired);
            Ok(())
        }
        Ok(actual) => {
            status.mark_unconfirmed(&register_spec.name, desired, Some(actual));
            let reads = format!("wrote {desired}, but the register reads {actual}");
            match written {
                Ok(()) => Err(anyhow::anyhow!(reads)),
                Err(err) => Err(err.context(reads)),
            }
        }
        Err(err) => {
            status.mark_unconfirmed(&register_spec.name, desired, None);
            Err(err.context(format!("wrote {desired}, but could not read it back")))
        }
    }
}

/// Record a Kubernetes event. Losing one must not stop a reconcile, but it must not go unseen.
async fn announce(recorder: &Recorder, event: Event) {
    let reason = event.reason.clone();
    if let Err(error) = recorder.publish(event).await {
        warn!("Kubernetes event {reason} was not recorded: {error}");
    }
}

async fn apply_auto_correction(
    plc_name: &str,
    register_spec: &crate::crd::RegisterSpec,
    plc_client: &dyn PLCAdapter,
    status: &mut IndustrialPLCStatus,
    recorder: &Recorder,
    metrics: &OperatorMetrics,
) -> Result<(), Error> {
    let reg_name = &register_spec.name;

    status.mark_correcting(reg_name);

    match write_and_confirm(plc_client, register_spec, status).await {
        Ok(()) => {
            metrics.record_correction(plc_name, reg_name, "Auto");

            announce(
                recorder,
                Event {
                    type_: EventType::Normal,
                    reason: "DriftCorrected".to_string(),
                    note: Some(format!(
                        "Register '{}' (addr {}) corrected to {}",
                        reg_name, register_spec.address, register_spec.desired_value
                    )),
                    action: "Reconcile".to_string(),
                    secondary: None,
                },
            )
            .await;

            info!(
                "PLC '{}' register '{}' corrected to {}",
                plc_name, reg_name, register_spec.desired_value
            );
        }
        Err(e) => {
            status.set_error(format!(
                "Failed to correct register '{}': {:#}",
                reg_name, e
            ));
            error!("Failed to correct register '{}': {:#}", reg_name, e);
        }
    }

    Ok(())
}

fn strategy_label(s: &RemediationStrategy) -> &'static str {
    match s {
        RemediationStrategy::Auto => "Auto",
        RemediationStrategy::Alert => "Alert",
        RemediationStrategy::Halt => "Halt",
    }
}

/// Update the status subresource
async fn update_status(
    api: &Api<IndustrialPLC>,
    name: &str,
    status: IndustrialPLCStatus,
) -> Result<(), Error> {
    let patch = Patch::Merge(serde_json::json!({
        "status": status
    }));

    api.patch_status(name, &PatchParams::default(), &patch)
        .await
        .map_err(Error::Kube)?;

    Ok(())
}

/// Saves the status of a pass that no longer leads. If another replica has saved a newer one
/// since the pass started (`seen` is the `lastUpdate` it began with), that one stays and only
/// gets this pass's write attempts.
async fn save_after_losing_leadership(
    api: &Api<IndustrialPLC>,
    name: &str,
    seen: &Option<String>,
    status: IndustrialPLCStatus,
) -> Result<(), Error> {
    let mut attempts = 0;
    loop {
        let stored = api.get(name).await?;
        let next = match stored.status {
            Some(mut newer) if newer.last_update != *seen => {
                newer.add_writes_of(&status);
                newer
            }
            _ => status.clone(),
        };
        // The API server refuses the patch if the resource changed after the read above.
        let patch = Patch::Merge(serde_json::json!({
            "metadata": { "resourceVersion": stored.metadata.resource_version },
            "status": next,
        }));
        attempts += 1;
        match api
            .patch_status(name, &PatchParams::default(), &patch)
            .await
        {
            Err(kube::Error::Api(refused)) if refused.code == 409 && attempts < 5 => {}
            saved => return saved.map(|_| ()).map_err(Error::Kube),
        }
    }
}

/// Hash of everything that should start a reconcile right away. The API server raises the
/// generation on spec changes and deletion, not on status patches. `setpointctl sync` and the
/// console ask for a pass by setting an annotation. The UID covers a resource recreated under
/// the same name.
pub fn reconcile_trigger(plc: &IndustrialPLC) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    plc.metadata.uid.hash(&mut hasher);
    plc.metadata.generation.hash(&mut hasher);
    plc.metadata.annotations.hash(&mut hasher);
    Some(hasher.finish())
}

/// Error policy for failed reconciliations
pub fn error_policy(_plc: Arc<IndustrialPLC>, error: &Error, _ctx: Arc<Context>) -> Action {
    error!("Reconciliation failed: {:?}", error);
    Action::requeue(Duration::from_secs(5))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Kubernetes error: {0}")]
    Kube(#[from] kube::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("PLC client error: {0}")]
    PlcClient(#[from] anyhow::Error),

    #[error("Audit retention error: {0}")]
    Audit(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plc() -> IndustrialPLC {
        serde_json::from_value(serde_json::json!({
            "apiVersion": "setpoint.io/v1",
            "kind": "IndustrialPLC",
            "metadata": { "name": "line-1", "uid": "a", "generation": 1, "resourceVersion": "10" },
            "spec": {
                "deviceAddress": "127.0.0.1",
                "port": 5502,
                "registers": [{
                    "name": "speed",
                    "address": 4001,
                    "desiredValue": 2500,
                    "remediation": { "strategy": "Alert", "pollIntervalSecs": 5 }
                }]
            }
        }))
        .unwrap()
    }

    /// A PLC that answers reads with a fixed result and acknowledges every write.
    struct FixedPlc(Option<u16>);

    #[async_trait::async_trait]
    impl PLCAdapter for FixedPlc {
        async fn read_register(&self, _: u16) -> anyhow::Result<u16> {
            self.0
                .ok_or_else(|| anyhow::anyhow!("illegal data address"))
        }
        async fn write_register(&self, _: u16, _: u16) -> anyhow::Result<()> {
            Ok(())
        }
        async fn health_check(&self) -> anyhow::Result<bool> {
            Ok(true)
        }
    }

    #[tokio::test]
    async fn a_failed_read_is_never_recorded_as_reconciled() {
        let plc = plc();
        let register = &plc.spec.registers[0];
        let mut status = IndustrialPLCStatus::new(&plc.spec);
        assert_eq!(audit_action(&status), "ReadFailed");

        status.mark_synced("speed", 2500);
        assert_eq!(audit_action(&status), "Reconciled");

        let read = read_or_mark_unread(&FixedPlc(None), register, &mut status).await;
        assert!(read.is_err());
        assert_eq!(audit_action(&status), "ReadFailed");
        assert!(!status.register("speed").unwrap().in_sync);
    }

    #[tokio::test]
    async fn a_write_is_a_correction_only_when_the_readback_matches() {
        let plc = plc();
        let register = &plc.spec.registers[0];
        for (readback, fixes, action) in [
            (Some(2500), 1, "Reconciled"),
            (Some(900), 0, "DriftDetected"),
            (None, 0, "ReadFailed"),
        ] {
            let mut status = IndustrialPLCStatus::new(&plc.spec);
            status.mark_drift("speed", 2500, 900);
            let result = write_and_confirm(&FixedPlc(readback), register, &mut status).await;
            assert_eq!(result.is_ok(), fixes == 1, "{readback:?}");
            let speed = status.register("speed").unwrap();
            assert_eq!(speed.corrections_applied, fixes);
            assert_eq!(speed.in_sync, fixes == 1);
            assert_eq!(speed.recent_corrections.len(), 1);
            assert_eq!(audit_action(&status), action);
        }
    }

    #[test]
    fn a_status_patch_does_not_trigger_another_reconcile() {
        let before = plc();
        let mut after = before.clone();
        after.metadata.resource_version = Some("11".to_string());
        let mut status = IndustrialPLCStatus::new(&after.spec);
        status.mark_drift("speed", 2500, 9999);
        after.status = Some(status);
        assert_eq!(reconcile_trigger(&before), reconcile_trigger(&after));
    }

    #[test]
    fn a_spec_change_or_a_recreated_resource_triggers_a_reconcile() {
        let before = plc();
        let mut edited = before.clone();
        edited.metadata.generation = Some(2);
        assert_ne!(reconcile_trigger(&before), reconcile_trigger(&edited));

        let mut recreated = before.clone();
        recreated.metadata.uid = Some("b".to_string());
        assert_ne!(reconcile_trigger(&before), reconcile_trigger(&recreated));
    }

    #[test]
    fn a_manual_sync_request_triggers_a_reconcile() {
        let before = plc();
        let mut synced = before.clone();
        synced.metadata.annotations = Some(
            [(
                "setpoint.io/last-sync-request".to_string(),
                "now".to_string(),
            )]
            .into(),
        );
        assert_ne!(reconcile_trigger(&before), reconcile_trigger(&synced));
    }
}
