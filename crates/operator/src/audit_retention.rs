use crate::crypto::{verify_signed, AuditBlock, RegisterAuditState, SignedView};
use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, PostParams};
use kube::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DATA_KEY: &str = "deletions.json";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeletionRecord {
    pub namespace: String,
    pub uid: String,
    pub plc_name: String,
    pub timestamp: String,
    pub registers: Vec<RegisterAuditState>,
    pub action_taken: String,
    pub prev_hash: String,
    pub hash: String,
    pub signature: String,
    pub verifying_key: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeletionLog {
    pub records: Vec<DeletionRecord>,
}

impl DeletionRecord {
    pub fn from_block(namespace: &str, block: &AuditBlock, verifying_key: &str) -> Self {
        Self {
            namespace: namespace.to_string(),
            uid: block.uid.clone(),
            plc_name: block.plc_name.clone(),
            timestamp: block.timestamp.clone(),
            registers: block.registers.clone(),
            action_taken: block.action_taken.clone(),
            prev_hash: block.prev_hash.clone(),
            hash: block.hash.clone(),
            signature: block.signature.clone(),
            verifying_key: verifying_key.to_string(),
        }
    }

    pub fn verify(&self) -> Result<(), crate::crypto::AuditError> {
        verify_signed(
            SignedView {
                timestamp: &self.timestamp,
                namespace: &self.namespace,
                uid: &self.uid,
                plc_name: &self.plc_name,
                registers: &self.registers,
                action_taken: &self.action_taken,
                prev_hash: &self.prev_hash,
                hash: &self.hash,
                signature: &self.signature,
            },
            &self.verifying_key,
        )
    }
}

pub fn configmap_name() -> String {
    std::env::var("AUDIT_CONFIGMAP_NAME").unwrap_or_else(|_| "setpoint-audit-ledger".to_string())
}

pub fn operator_namespace() -> String {
    std::env::var("POD_NAMESPACE").unwrap_or_else(|_| "default".to_string())
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionedDocument {
    pub version: u64,
    pub body: String,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentCommit {
    Stored,
    Conflict,
}

/// Apply one deletion onto a document version. A stale version is a conflict
/// and does not change the document, so the caller can re-read and merge again.
#[cfg(test)]
pub fn commit_merged_record(
    document: &mut VersionedDocument,
    seen_version: u64,
    record: &DeletionRecord,
) -> Result<DocumentCommit, serde_json::Error> {
    if document.version != seen_version {
        return Ok(DocumentCommit::Conflict);
    }
    let updated = merge_deletion_json(&document.body, record)?;
    if updated != document.body {
        document.body = updated;
        document.version = document.version.saturating_add(1);
    }
    Ok(DocumentCommit::Stored)
}

/// Merge a deletion record into the ConfigMap document.
/// The same hash is stored once. Corrupt input is rejected so a retry cannot wipe history.
pub fn merge_deletion_json(
    existing: &str,
    record: &DeletionRecord,
) -> Result<String, serde_json::Error> {
    let mut log = if existing.trim().is_empty() {
        DeletionLog::default()
    } else {
        serde_json::from_str::<DeletionLog>(existing)?
    };
    if !log.records.iter().any(|stored| stored.hash == record.hash) {
        log.records.push(record.clone());
    }
    serde_json::to_string_pretty(&log)
}

/// Write the deletion record into the operator-namespace ConfigMap.
/// The controller removes the PLC finalizer only after this returns.
pub async fn retain_deletion_event(
    client: &Client,
    plc_namespace: &str,
    block: &AuditBlock,
) -> Result<(), String> {
    let verifying_key = hex::encode(crate::crypto::get_verifying_key().to_bytes());
    let record = DeletionRecord::from_block(plc_namespace, block, &verifying_key);
    record.verify().map_err(|err| err.to_string())?;

    let namespace = operator_namespace();
    let name = configmap_name();
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), &namespace);

    for _ in 0..5 {
        match api.get(&name).await {
            Ok(existing) => {
                let raw = existing
                    .data
                    .as_ref()
                    .and_then(|data| data.get(DATA_KEY))
                    .map(|value| value.as_str())
                    .unwrap_or("");
                let updated = merge_deletion_json(raw, &record).map_err(|err| err.to_string())?;
                if updated == raw {
                    return Ok(());
                }
                let mut data = existing.data.clone().unwrap_or_default();
                data.insert(DATA_KEY.to_string(), updated);
                let mut replaced = existing;
                replaced.data = Some(data);
                // PUT carries metadata.resourceVersion, so a concurrent writer gets 409
                // and this loop re-reads and merges instead of overwriting their record.
                match api.replace(&name, &PostParams::default(), &replaced).await {
                    Ok(_) => return Ok(()),
                    Err(kube::Error::Api(err)) if err.code == 409 => continue,
                    Err(err) => return Err(err.to_string()),
                }
            }
            Err(kube::Error::Api(err)) if err.code == 404 => {
                let updated = merge_deletion_json("", &record).map_err(|err| err.to_string())?;
                let mut data = BTreeMap::new();
                data.insert(DATA_KEY.to_string(), updated);
                let config_map = ConfigMap {
                    metadata: ObjectMeta {
                        name: Some(name.clone()),
                        namespace: Some(namespace.clone()),
                        ..Default::default()
                    },
                    data: Some(data),
                    ..Default::default()
                };
                match api.create(&PostParams::default(), &config_map).await {
                    Ok(_) => return Ok(()),
                    Err(kube::Error::Api(err)) if err.code == 409 => continue,
                    Err(err) => return Err(err.to_string()),
                }
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    Err("audit configmap update conflicted too many times".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Ledger;

    fn identity(namespace: &str, name: &str, uid: &str) -> crate::crypto::ResourceIdentity {
        crate::crypto::ResourceIdentity {
            namespace: namespace.to_string(),
            name: name.to_string(),
            uid: uid.to_string(),
        }
    }

    #[test]
    fn deletion_record_is_idempotent_and_independently_verifiable() {
        let ledger = Ledger::in_memory();
        let block = ledger
            .ensure_deletion(&identity("factory", "line-1-printer-plc", "uid-1"))
            .unwrap();
        let record = DeletionRecord::from_block("factory", &block, &ledger.verifying_key_hex());
        record.verify().unwrap();

        let once = merge_deletion_json("", &record).unwrap();
        let twice = merge_deletion_json(&once, &record).unwrap();
        let log: DeletionLog = serde_json::from_str(&twice).unwrap();
        assert_eq!(log.records.len(), 1);
        assert_eq!(log.records[0].action_taken, "Deleted");
        assert_eq!(log.records[0].namespace, "factory");
        assert_eq!(log.records[0].uid, "uid-1");
        log.records[0].verify().unwrap();
    }

    #[test]
    fn corrupt_ledger_document_is_not_replaced() {
        let ledger = Ledger::in_memory();
        let block = ledger
            .ensure_deletion(&identity("factory", "pump-1", "uid-1"))
            .unwrap();
        let record = DeletionRecord::from_block("factory", &block, &ledger.verifying_key_hex());
        let err = merge_deletion_json("{not-json", &record).unwrap_err();
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn concurrent_deletions_remerge_instead_of_overwriting() {
        let ledger = Ledger::in_memory();
        let first = DeletionRecord::from_block(
            "factory",
            &ledger
                .ensure_deletion(&identity("factory", "pump-1", "uid-a"))
                .unwrap(),
            &ledger.verifying_key_hex(),
        );
        let second = DeletionRecord::from_block(
            "factory",
            &ledger
                .ensure_deletion(&identity("factory", "pump-2", "uid-b"))
                .unwrap(),
            &ledger.verifying_key_hex(),
        );
        let mut document = VersionedDocument {
            version: 1,
            body: String::new(),
        };
        let seen = document.version;
        assert_eq!(
            commit_merged_record(&mut document, seen, &first).unwrap(),
            DocumentCommit::Stored
        );
        assert_eq!(
            commit_merged_record(&mut document, seen, &second).unwrap(),
            DocumentCommit::Conflict
        );
        let log: DeletionLog = serde_json::from_str(&document.body).unwrap();
        assert_eq!(log.records.len(), 1);
        let latest = document.version;
        assert_eq!(
            commit_merged_record(&mut document, latest, &second).unwrap(),
            DocumentCommit::Stored
        );
        let log: DeletionLog = serde_json::from_str(&document.body).unwrap();
        assert_eq!(log.records.len(), 2);
        assert!(log.records.iter().any(|record| record.uid == "uid-a"));
        assert!(log.records.iter().any(|record| record.uid == "uid-b"));
    }
}
