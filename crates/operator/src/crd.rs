use kube::CustomResource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// IndustrialPLC is the Custom Resource Definition for managing
/// industrial PLCs via GitOps principles.
///
/// Each IndustrialPLC targets a single Modbus TCP device and monitors
/// one or more registers, each with its own remediation policy.
#[derive(CustomResource, Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "setpoint.io",
    version = "v1",
    kind = "IndustrialPLC",
    plural = "industrialplcs",
    shortname = "plc",
    namespaced,
    status = "IndustrialPLCStatus"
)]
#[serde(rename_all = "camelCase")]
pub struct IndustrialPLCSpec {
    /// IP address or hostname of the PLC device
    pub device_address: String,

    /// Port for Modbus TCP communication (default: 502)
    #[serde(default = "default_port")]
    pub port: u16,

    /// Protocol to communicate with the PLC (default: ModbusTCP)
    #[serde(default)]
    pub protocol: PLCProtocol,

    /// The set of registers to monitor and reconcile on this PLC.
    /// Each register has its own address, desired value, and remediation policy.
    pub registers: Vec<RegisterSpec>,

    /// Tags for categorization
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub enum PLCProtocol {
    #[default]
    ModbusTCP,
    // The CRD no longer accepts these two. They stay here so that a resource stored
    // before that still loads, and is then reported as unsupported.
    OpcUa,
    EtherNetIP,
}

fn default_port() -> u16 {
    502
}

/// A single Modbus holding register monitored by the operator.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisterSpec {
    /// Logical name of the register (e.g. "conveyor-speed", "print-head-position")
    pub name: String,

    /// Modbus register address
    pub address: u16,

    /// Desired value for this register
    pub desired_value: u16,

    /// Safe minimum value
    pub min_value: Option<u16>,

    /// Safe maximum value
    pub max_value: Option<u16>,

    /// Industrial unit (e.g. "rpm", "C", "bar")
    pub unit: Option<String>,

    /// Deadband value (tolerance limit for drift)
    pub deadband: Option<u16>,

    /// Register criticality (SafetyCritical | High | Medium | Low)
    pub criticality: Option<String>,

    /// Remediation policy for drift on this register
    #[serde(default)]
    pub remediation: RemediationPolicy,
}

/// How the operator should respond to drift on a register.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemediationPolicy {
    /// Strategy: Auto (correct), Alert (detect only), or Halt (mark the resource Failed).
    /// Halt is an operator status. It is not a safety-certified industrial emergency stop.
    #[serde(default = "default_strategy")]
    pub strategy: RemediationStrategy,

    /// Polling interval in seconds for this register (default: 5)
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,

    /// Maximum automatic corrections per hour (0 = unlimited, default: 10)
    #[serde(default = "default_max_corrections")]
    pub max_corrections_per_hour: u32,

    /// Cooldown between corrections in seconds (default: 30)
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: u64,
}

impl Default for RemediationPolicy {
    fn default() -> Self {
        Self {
            strategy: default_strategy(),
            poll_interval_secs: default_poll_interval(),
            max_corrections_per_hour: default_max_corrections(),
            cooldown_secs: default_cooldown(),
        }
    }
}

fn default_strategy() -> RemediationStrategy {
    RemediationStrategy::Auto
}
fn default_poll_interval() -> u64 {
    5
}
fn default_max_corrections() -> u32 {
    10
}
fn default_cooldown() -> u64 {
    30
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub enum RemediationStrategy {
    #[default]
    Auto,
    Alert,
    Halt,
}

/// Status subresource for IndustrialPLC
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndustrialPLCStatus {
    /// Aggregate phase across all registers
    pub phase: PLCPhase,

    /// Last time the status was updated
    pub last_update: Option<String>,

    /// Per-register status entries
    pub registers: Vec<RegisterStatus>,

    /// Last error message (if any)
    pub last_error: Option<String>,

    /// Human-readable message
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RegisterStatus {
    /// Logical register name
    pub name: String,

    /// Modbus register address
    pub address: u16,

    /// Value from the latest read. Empty when the register was never read or the
    /// latest read failed.
    pub current_value: Option<u16>,

    /// Whether the latest read matched the desired value. False until a read says so.
    #[serde(default)]
    pub in_sync: bool,

    /// Number of drift events detected on this register
    pub drift_events: u32,

    /// Number of successful corrections on this register
    pub corrections_applied: u32,

    /// Correction writes in the last hour. The cooldown and the hourly limit count these.
    #[serde(default)]
    pub recent_corrections: Vec<CorrectionRecord>,

    /// RFC3339 timestamp of the last drift event
    pub last_drift_at: Option<String>,

    /// RFC3339 timestamp of the last correction write, confirmed or not
    pub last_correction_at: Option<String>,

    /// Remediation strategy in effect
    pub strategy: RemediationStrategy,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionRecord {
    pub timestamp: String,
    pub value: u16,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub enum PLCPhase {
    #[default]
    Pending,
    Connecting,
    Connected,
    DriftDetected,
    Correcting,
    Failed,
}

impl IndustrialPLCStatus {
    /// Build a fresh status from the spec. One RegisterStatus per spec.register.
    pub fn new(spec: &IndustrialPLCSpec) -> Self {
        Self {
            phase: PLCPhase::Pending,
            last_update: Some(chrono::Utc::now().to_rfc3339()),
            registers: spec
                .registers
                .iter()
                .map(|r| RegisterStatus {
                    name: r.name.clone(),
                    address: r.address,
                    strategy: r.remediation.strategy.clone(),
                    ..Default::default()
                })
                .collect(),
            last_error: None,
            message: "Initializing...".to_string(),
        }
    }

    /// Keep one entry per register in the spec, with its current address and strategy.
    /// An entry for a removed register would never be read again, so it would hold the
    /// resource in Failed for good.
    pub fn follow_spec(&mut self, spec: &IndustrialPLCSpec) {
        let mut previous = std::mem::take(&mut self.registers);
        self.registers = spec
            .registers
            .iter()
            .map(|r| RegisterStatus {
                name: r.name.clone(),
                address: r.address,
                strategy: r.remediation.strategy.clone(),
                ..previous
                    .iter()
                    .position(|s| s.name == r.name)
                    .map(|index| previous.swap_remove(index))
                    .unwrap_or_default()
            })
            .collect();
    }

    pub fn register_mut(&mut self, name: &str) -> Option<&mut RegisterStatus> {
        self.registers.iter_mut().find(|r| r.name == name)
    }

    pub fn register(&self, name: &str) -> Option<&RegisterStatus> {
        self.registers.iter().find(|r| r.name == name)
    }

    /// Names of registers with no value from the latest read.
    pub fn unread_registers(&self) -> Vec<String> {
        self.registers
            .iter()
            .filter(|r| r.current_value.is_none())
            .map(|r| r.name.clone())
            .collect()
    }

    /// Recompute the aggregate phase + message from current per-register status.
    pub fn aggregate(&mut self) {
        let any_drift = self.registers.iter().any(|r| r.drifted());
        let unread = self.unread_registers();

        let halt_drift = self
            .registers
            .iter()
            .any(|r| r.drifted() && matches!(r.strategy, RemediationStrategy::Halt));
        self.phase = if halt_drift {
            PLCPhase::Failed
        } else if any_drift {
            PLCPhase::DriftDetected
        } else if unread.is_empty() && !self.registers.is_empty() {
            PLCPhase::Connected
        } else {
            PLCPhase::Connecting
        };

        self.message = if any_drift {
            let drifted: Vec<&str> = self
                .registers
                .iter()
                .filter(|r| r.drifted())
                .map(|r| r.name.as_str())
                .collect();
            format!("Drift detected on register(s): {}", drifted.join(", "))
        } else if unread.is_empty() {
            "All registers in sync".to_string()
        } else {
            format!("Waiting for a reading of: {}", unread.join(", "))
        };

        self.last_update = Some(chrono::Utc::now().to_rfc3339());
    }

    pub fn mark_synced(&mut self, name: &str, value: u16) {
        if let Some(r) = self.register_mut(name) {
            r.current_value = Some(value);
            r.in_sync = true;
        }
        self.aggregate();
    }

    /// The latest read failed, so an earlier value no longer says anything about now.
    pub fn mark_unread(&mut self, name: &str) {
        if let Some(r) = self.register_mut(name) {
            r.current_value = None;
            r.in_sync = false;
        }
        self.aggregate();
    }

    pub fn mark_drift(&mut self, name: &str, _desired: u16, actual: u16) {
        if let Some(r) = self.register_mut(name) {
            r.current_value = Some(actual);
            r.in_sync = false;
            r.drift_events += 1;
            r.last_drift_at = Some(chrono::Utc::now().to_rfc3339());
        }
        self.aggregate();
    }

    pub fn mark_correcting(&mut self, name: &str) {
        self.phase = PLCPhase::Correcting;
        self.message = format!("Applying correction to register '{}'", name);
        self.last_update = Some(chrono::Utc::now().to_rfc3339());
    }

    pub fn mark_corrected(&mut self, name: &str, value: u16) {
        if let Some(r) = self.register_mut(name) {
            r.corrections_applied += 1;
            r.record_write(value);
        }
        self.mark_synced(name, value);
    }

    /// A correction write that a readback did not confirm. It counts towards
    /// the cooldown and the hourly limit, not as an applied correction.
    pub fn mark_unconfirmed(&mut self, name: &str, desired: u16, actual: Option<u16>) {
        if let Some(r) = self.register_mut(name) {
            r.record_write(desired);
            r.current_value = actual;
            r.in_sync = false;
        }
        self.aggregate();
    }

    /// Add the writes of a pass that began with `start` and ended with `end`, so the cooldown,
    /// the hourly limit and `correctionsApplied` count them. False when it wrote nothing.
    pub fn add_writes(&mut self, start: Option<&Self>, end: &Self) -> bool {
        let time = |at: &Option<String>| {
            at.as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        };
        let mut wrote = false;
        for after in &end.registers {
            let before = start.and_then(|status| status.register(&after.name));
            let known = before.map_or(&[][..], |r| &r.recent_corrections);
            let new = after
                .recent_corrections
                .iter()
                .filter(|w| !known.contains(w));
            let new: Vec<_> = new.cloned().collect();
            let Some(ours) = self.register_mut(&after.name).filter(|_| !new.is_empty()) else {
                continue;
            };
            wrote = true;
            ours.recent_corrections.extend(new);
            ours.corrections_applied += after
                .corrections_applied
                .saturating_sub(before.map_or(0, |r| r.corrections_applied));
            if time(&after.last_correction_at) > time(&ours.last_correction_at) {
                ours.last_correction_at
                    .clone_from(&after.last_correction_at);
            }
        }
        wrote
    }

    pub fn set_error(&mut self, error: String) {
        self.phase = PLCPhase::Failed;
        self.last_error = Some(error.clone());
        self.message = error;
        self.last_update = Some(chrono::Utc::now().to_rfc3339());
    }
}

impl RegisterStatus {
    /// Read, and different from the desired value. An unread register is not drift.
    pub fn drifted(&self) -> bool {
        self.current_value.is_some() && !self.in_sync
    }

    fn record_write(&mut self, value: u16) {
        let now = chrono::Utc::now();
        let cutoff = now - chrono::Duration::hours(1);
        self.recent_corrections.retain(|c| {
            chrono::DateTime::parse_from_rfc3339(&c.timestamp).is_ok_and(|at| at > cutoff)
        });
        self.last_correction_at = Some(now.to_rfc3339());
        self.recent_corrections.push(CorrectionRecord {
            timestamp: now.to_rfc3339(),
            value,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_two_registers() -> IndustrialPLCSpec {
        IndustrialPLCSpec {
            device_address: "10.0.0.5".into(),
            port: 502,
            protocol: PLCProtocol::ModbusTCP,
            registers: vec![
                RegisterSpec {
                    name: "conveyor-speed".into(),
                    address: 4001,
                    desired_value: 2500,
                    min_value: None,
                    max_value: None,
                    unit: None,
                    deadband: None,
                    criticality: None,
                    remediation: RemediationPolicy {
                        strategy: RemediationStrategy::Auto,
                        poll_interval_secs: 5,
                        max_corrections_per_hour: 60,
                        cooldown_secs: 0,
                    },
                },
                RegisterSpec {
                    name: "print-head-position".into(),
                    address: 4002,
                    desired_value: 1200,
                    min_value: None,
                    max_value: None,
                    unit: None,
                    deadband: None,
                    criticality: None,
                    remediation: RemediationPolicy {
                        strategy: RemediationStrategy::Alert,
                        poll_interval_secs: 5,
                        max_corrections_per_hour: 0,
                        cooldown_secs: 0,
                    },
                },
            ],
            tags: vec![],
        }
    }

    #[test]
    fn new_status_seeds_one_register_status_per_spec() {
        let spec = spec_two_registers();
        let status = IndustrialPLCStatus::new(&spec);
        assert_eq!(status.registers.len(), 2);
        assert!(status.register("conveyor-speed").is_some());
        assert!(status.register("print-head-position").is_some());
        assert!(status.register("nope").is_none());
        assert_eq!(status.registers[0].address, 4001);
        assert_eq!(status.registers[1].address, 4002);
        assert_eq!(status.registers[0].strategy, RemediationStrategy::Auto);
        assert_eq!(status.registers[1].strategy, RemediationStrategy::Alert);
    }

    #[test]
    fn mark_synced_then_aggregate_marks_connected() {
        let spec = spec_two_registers();
        let mut status = IndustrialPLCStatus::new(&spec);
        status.mark_synced("conveyor-speed", 2500);
        assert!(matches!(status.phase, PLCPhase::Connecting)); // second register still unknown
        status.mark_synced("print-head-position", 1200);
        assert!(matches!(status.phase, PLCPhase::Connected));
        assert_eq!(status.message, "All registers in sync");
    }

    #[test]
    fn a_register_is_not_in_sync_before_it_was_read() {
        let mut status = IndustrialPLCStatus::new(&spec_two_registers());
        assert!(status.registers.iter().all(|r| !r.in_sync && !r.drifted()));
        status.mark_synced("conveyor-speed", 2500);
        assert_eq!(
            status.message,
            "Waiting for a reading of: print-head-position"
        );
    }

    #[test]
    fn a_failed_read_takes_back_in_sync() {
        let mut status = IndustrialPLCStatus::new(&spec_two_registers());
        status.mark_synced("conveyor-speed", 2500);
        status.mark_synced("print-head-position", 1200);
        status.mark_unread("print-head-position");
        assert!(matches!(status.phase, PLCPhase::Connecting));
        let register = status.register("print-head-position").unwrap();
        assert!(!register.in_sync);
        assert_eq!(register.current_value, None);
    }

    #[test]
    fn an_unconfirmed_write_counts_towards_the_limit_but_not_as_a_fix() {
        let mut status = IndustrialPLCStatus::new(&spec_two_registers());
        status.mark_unconfirmed("conveyor-speed", 2500, Some(900));
        let register = status.register("conveyor-speed").unwrap();
        assert!(register.drifted());
        assert_eq!(register.corrections_applied, 0);
        assert_eq!(register.recent_corrections.len(), 1);
        assert!(register.last_correction_at.is_some());
    }

    /// The API server drops status fields that the CRD does not list, without an error.
    #[test]
    fn both_crd_files_keep_every_status_field() {
        let mut status = IndustrialPLCStatus::new(&spec_two_registers());
        status.set_error("example".into());
        status.mark_corrected("conveyor-speed", 2500);
        let status = serde_json::to_value(&status).unwrap();
        let register = &status["registers"][0];
        let correction = &register["recentCorrections"][0];
        for file in ["k8s/crd.yaml", "charts/setpoint/templates/crd.yaml"] {
            let path = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
            let crd = std::fs::read_to_string(path).unwrap();
            let schema = crd.split("            status:\n").nth(1).unwrap();
            for object in [&status, register, correction] {
                for field in object.as_object().unwrap().keys() {
                    assert!(schema.contains(&format!(" {field}:\n")), "{file}: {field}");
                }
            }
            assert!(!crd.contains("OpcUa") && !crd.contains("EtherNetIP"));
        }
    }

    #[test]
    fn mark_drift_on_one_register_does_not_affect_other() {
        let spec = spec_two_registers();
        let mut status = IndustrialPLCStatus::new(&spec);
        status.mark_synced("conveyor-speed", 2500);
        status.mark_synced("print-head-position", 1200);
        // Corrupt the alert register
        status.mark_drift("print-head-position", 1200, 9999);
        assert!(matches!(status.phase, PLCPhase::DriftDetected));
        assert!(status.message.contains("print-head-position"));
        assert!(!status.message.contains("conveyor-speed"));
        // Per-register state
        assert!(status.register("conveyor-speed").unwrap().in_sync);
        assert!(!status.register("print-head-position").unwrap().in_sync);
        assert_eq!(
            status.register("print-head-position").unwrap().drift_events,
            1
        );
        assert_eq!(
            status
                .register("print-head-position")
                .unwrap()
                .current_value,
            Some(9999)
        );
    }

    #[test]
    fn mark_corrected_increments_corrections_and_resyncs() {
        let spec = spec_two_registers();
        let mut status = IndustrialPLCStatus::new(&spec);
        status.mark_synced("conveyor-speed", 2500);
        status.mark_drift("conveyor-speed", 2500, 999);
        let rs = status.register("conveyor-speed").unwrap();
        assert_eq!(rs.drift_events, 1);
        assert_eq!(rs.corrections_applied, 0);
        status.mark_corrected("conveyor-speed", 2500);
        let rs = status.register("conveyor-speed").unwrap();
        assert!(rs.in_sync);
        assert_eq!(rs.corrections_applied, 1);
        assert!(rs.last_correction_at.is_some());
    }

    #[test]
    fn set_error_flips_phase_to_failed() {
        let spec = spec_two_registers();
        let mut status = IndustrialPLCStatus::new(&spec);
        status.set_error("modbus timeout".into());
        assert!(matches!(status.phase, PLCPhase::Failed));
        assert_eq!(status.last_error.as_deref(), Some("modbus timeout"));
    }
}
