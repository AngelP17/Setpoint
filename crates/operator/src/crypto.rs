use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

static LEDGER: OnceLock<Ledger> = OnceLock::new();

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditBlock {
    pub timestamp: String,
    pub namespace: String,
    pub uid: String,
    pub plc_name: String,
    pub registers: Vec<RegisterAuditState>,
    pub action_taken: String,
    pub prev_hash: String,
    pub hash: String,
    pub signature: String,
}

/// Kubernetes identity of one IndustrialPLC. Deletion retries reuse a block
/// only when namespace, name, and UID all match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceIdentity {
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

impl ResourceIdentity {
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.namespace, self.name, self.uid)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegisterAuditState {
    pub name: String,
    pub address: u16,
    pub desired_value: u16,
    pub current_value: Option<u16>,
    pub strategy: String,
}

#[derive(Debug)]
pub enum AuditError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Chain(String),
    Signature,
    AlreadyInit,
}

impl std::fmt::Display for AuditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuditError::Io(err) => write!(f, "audit ledger io: {err}"),
            AuditError::Json(err) => write!(f, "audit ledger json: {err}"),
            AuditError::Chain(msg) => write!(f, "audit chain: {msg}"),
            AuditError::Signature => write!(f, "audit signature verification failed"),
            AuditError::AlreadyInit => write!(f, "audit ledger was already initialized"),
        }
    }
}

impl std::error::Error for AuditError {}

impl From<std::io::Error> for AuditError {
    fn from(err: std::io::Error) -> Self {
        AuditError::Io(err)
    }
}

impl From<serde_json::Error> for AuditError {
    fn from(err: serde_json::Error) -> Self {
        AuditError::Json(err)
    }
}

pub struct SignedView<'a> {
    pub timestamp: &'a str,
    pub namespace: &'a str,
    pub uid: &'a str,
    pub plc_name: &'a str,
    pub registers: &'a [RegisterAuditState],
    pub action_taken: &'a str,
    pub prev_hash: &'a str,
    pub hash: &'a str,
    pub signature: &'a str,
}

pub struct Ledger {
    blocks: Mutex<BTreeMap<String, Vec<AuditBlock>>>,
    dir: Option<PathBuf>,
    signing_key: SigningKey,
}

impl Ledger {
    pub fn in_memory() -> Self {
        Self {
            blocks: Mutex::new(BTreeMap::new()),
            dir: None,
            signing_key: SigningKey::generate(&mut OsRng),
        }
    }

    /// Open a file-backed ledger. Blocks and the signing key survive process restart.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, AuditError> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let signing_key = load_or_create_key(&dir)?;
        let mut blocks = BTreeMap::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".jsonl") {
                continue;
            }
            let text = fs::read_to_string(entry.path())?;
            let mut chain = Vec::new();
            for line in text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                chain.push(serde_json::from_str::<AuditBlock>(line)?);
            }
            if chain.is_empty() {
                continue;
            }
            verify_chain(&chain, &signing_key.verifying_key())?;
            let key = block_key(&chain[0]);
            if chain.iter().any(|block| block_key(block) != key) {
                return Err(AuditError::Chain(format!(
                    "ledger file {name} mixes resource identities"
                )));
            }
            blocks.insert(key, chain);
        }
        Ok(Self {
            blocks: Mutex::new(blocks),
            dir: Some(dir),
            signing_key,
        })
    }

    #[cfg(test)]
    pub fn verifying_key_hex(&self) -> String {
        hex::encode(self.signing_key.verifying_key().to_bytes())
    }

    pub fn blocks(&self, plc_name: &str) -> Vec<AuditBlock> {
        self.blocks
            .lock()
            .expect("audit ledger lock")
            .values()
            .filter(|chain| chain.first().map(|block| block.plc_name.as_str()) == Some(plc_name))
            .flat_map(|chain| chain.clone())
            .collect()
    }

    pub fn append(
        &self,
        identity: &ResourceIdentity,
        registers: Vec<RegisterAuditState>,
        action_taken: String,
    ) -> Result<AuditBlock, AuditError> {
        let mut ledgers = self.blocks.lock().expect("audit ledger lock");
        let history = ledgers.entry(identity.key()).or_default();
        let prev_hash = history
            .last()
            .map(|b| b.hash.clone())
            .unwrap_or_else(|| GENESIS.to_string());
        let block = sign_block(
            &self.signing_key,
            identity,
            registers,
            action_taken,
            prev_hash,
        )?;
        persist_block(self.dir.as_deref(), &block)?;
        history.push(block.clone());
        Ok(block)
    }

    /// Record a deletion once for this namespace, name, and UID.
    /// A retry after a crash returns the stored block. A different UID does not.
    pub fn ensure_deletion(&self, identity: &ResourceIdentity) -> Result<AuditBlock, AuditError> {
        if let Some(existing) = self
            .blocks
            .lock()
            .expect("audit ledger lock")
            .get(&identity.key())
            .and_then(|history| history.last().cloned())
        {
            if existing.action_taken == "Deleted"
                && existing.namespace == identity.namespace
                && existing.plc_name == identity.name
                && existing.uid == identity.uid
            {
                return Ok(existing);
            }
        }
        self.append(identity, Vec::new(), "Deleted".to_string())
    }
}

/// Load `AUDIT_LEDGER_DIR` when it is set. Without it, the process keeps an
/// in-memory ledger and deletion retention depends on the Kubernetes ConfigMap.
pub fn init_durable_ledger() -> Result<(), AuditError> {
    if LEDGER.get().is_some() {
        return Err(AuditError::AlreadyInit);
    }
    let ledger = match std::env::var("AUDIT_LEDGER_DIR") {
        Ok(dir) if !dir.is_empty() => Ledger::open(dir)?,
        _ => Ledger::in_memory(),
    };
    LEDGER.set(ledger).map_err(|_| AuditError::AlreadyInit)?;
    Ok(())
}

/// Appends for a resource whose UID starts with this fail, as they do on a full disk.
#[cfg(test)]
pub const UNWRITABLE_AUDIT_UID: &str = "unwritable-audit-";

fn global() -> &'static Ledger {
    LEDGER.get_or_init(Ledger::in_memory)
}

pub fn get_verifying_key() -> VerifyingKey {
    global().signing_key.verifying_key()
}

pub fn get_ledger(plc_name: &str) -> Vec<AuditBlock> {
    global().blocks(plc_name)
}

pub fn generate_audit_block(
    identity: &ResourceIdentity,
    registers: Vec<RegisterAuditState>,
    action_taken: String,
) -> Result<AuditBlock, AuditError> {
    #[cfg(test)]
    if identity.uid.starts_with(UNWRITABLE_AUDIT_UID) {
        return Err(AuditError::Io(std::io::Error::other(
            "audit ledger is full",
        )));
    }
    global().append(identity, registers, action_taken)
}

pub fn ensure_deletion_block(identity: &ResourceIdentity) -> Result<AuditBlock, AuditError> {
    global().ensure_deletion(identity)
}

pub fn verify_signed(view: SignedView<'_>, verifying_key_hex: &str) -> Result<(), AuditError> {
    let key_bytes =
        hex::decode(verifying_key_hex).map_err(|err| AuditError::Chain(err.to_string()))?;
    let key_bytes: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| AuditError::Chain("verifying key must be 32 bytes".into()))?;
    let verifying_key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| AuditError::Signature)?;
    let payload = canonical_bytes(
        view.timestamp,
        view.namespace,
        view.uid,
        view.plc_name,
        view.registers,
        view.action_taken,
        view.prev_hash,
    )?;
    let digest = Sha256::digest(&payload);
    let hash = hex::encode(digest);
    if hash != view.hash {
        return Err(AuditError::Chain(
            "stored hash does not match payload".into(),
        ));
    }
    let signature_bytes =
        hex::decode(view.signature).map_err(|err| AuditError::Chain(err.to_string()))?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| AuditError::Signature)?;
    verifying_key
        .verify(digest.as_slice(), &signature)
        .map_err(|_| AuditError::Signature)?;
    Ok(())
}

fn sign_block(
    signing_key: &SigningKey,
    identity: &ResourceIdentity,
    registers: Vec<RegisterAuditState>,
    action_taken: String,
    prev_hash: String,
) -> Result<AuditBlock, AuditError> {
    let timestamp = chrono::Utc::now().to_rfc3339();
    let payload = canonical_bytes(
        &timestamp,
        &identity.namespace,
        &identity.uid,
        &identity.name,
        &registers,
        &action_taken,
        &prev_hash,
    )?;
    let digest = Sha256::digest(&payload);
    let hash = hex::encode(digest);
    let signature = hex::encode(signing_key.sign(digest.as_slice()).to_bytes());
    Ok(AuditBlock {
        timestamp,
        namespace: identity.namespace.clone(),
        uid: identity.uid.clone(),
        plc_name: identity.name.clone(),
        registers,
        action_taken,
        prev_hash,
        hash,
        signature,
    })
}

fn canonical_bytes(
    timestamp: &str,
    namespace: &str,
    uid: &str,
    plc_name: &str,
    registers: &[RegisterAuditState],
    action_taken: &str,
    prev_hash: &str,
) -> Result<Vec<u8>, AuditError> {
    #[derive(Serialize)]
    struct SignTarget<'a> {
        timestamp: &'a str,
        namespace: &'a str,
        uid: &'a str,
        plc_name: &'a str,
        registers: &'a [RegisterAuditState],
        action_taken: &'a str,
        prev_hash: &'a str,
    }
    Ok(serde_json::to_vec(&SignTarget {
        timestamp,
        namespace,
        uid,
        plc_name,
        registers,
        action_taken,
        prev_hash,
    })?)
}

fn block_key(block: &AuditBlock) -> String {
    format!("{}/{}/{}", block.namespace, block.plc_name, block.uid)
}

fn verify_chain(blocks: &[AuditBlock], verifying_key: &VerifyingKey) -> Result<(), AuditError> {
    let key_hex = hex::encode(verifying_key.to_bytes());
    let mut prev = GENESIS.to_string();
    for block in blocks {
        if block.prev_hash != prev {
            return Err(AuditError::Chain(format!(
                "prev hash mismatch at {}",
                block.hash
            )));
        }
        verify_signed(
            SignedView {
                timestamp: &block.timestamp,
                namespace: &block.namespace,
                uid: &block.uid,
                plc_name: &block.plc_name,
                registers: &block.registers,
                action_taken: &block.action_taken,
                prev_hash: &block.prev_hash,
                hash: &block.hash,
                signature: &block.signature,
            },
            &key_hex,
        )?;
        prev = block.hash.clone();
    }
    Ok(())
}

fn persist_block(dir: Option<&Path>, block: &AuditBlock) -> Result<(), AuditError> {
    let Some(dir) = dir else {
        return Ok(());
    };
    let path = dir.join(ledger_file_name(&block_key(block)));
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(block)?)?;
    file.sync_all()?;
    Ok(())
}

fn ledger_file_name(plc_name: &str) -> String {
    let mut safe: String = plc_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        safe = "plc".to_string();
    }
    format!("{safe}.jsonl")
}

fn load_or_create_key(dir: &Path) -> Result<SigningKey, AuditError> {
    let path = dir.join("signing-key.hex");
    if path.exists() {
        let text = fs::read_to_string(&path)?;
        let bytes = hex::decode(text.trim()).map_err(|err| AuditError::Chain(err.to_string()))?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| AuditError::Chain("signing key must be 32 bytes".into()))?;
        return Ok(SigningKey::from_bytes(&bytes));
    }
    let key = SigningKey::generate(&mut OsRng);
    fs::write(&path, hex::encode(key.to_bytes()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch(label: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "setpoint-audit-{label}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn identity(namespace: &str, name: &str, uid: &str) -> ResourceIdentity {
        ResourceIdentity {
            namespace: namespace.to_string(),
            name: name.to_string(),
            uid: uid.to_string(),
        }
    }

    #[test]
    fn deletion_event_survives_process_restart_and_verifies() {
        let dir = scratch("restart");
        let first = Ledger::open(&dir).unwrap();
        let plc = identity("factory", "line-1-printer-plc", "uid-1");
        let reconciled = first
            .append(
                &plc,
                vec![RegisterAuditState {
                    name: "conveyor-speed".into(),
                    address: 4001,
                    desired_value: 2500,
                    current_value: Some(2500),
                    strategy: "Auto".into(),
                }],
                "Reconciled".into(),
            )
            .unwrap();
        let deleted = first.ensure_deletion(&plc).unwrap();
        assert_eq!(deleted.action_taken, "Deleted");
        assert_eq!(deleted.prev_hash, reconciled.hash);
        drop(first);

        let reopened = Ledger::open(&dir).unwrap();
        let blocks = reopened.blocks(&plc.name);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].hash, deleted.hash);
        assert_eq!(blocks[1].action_taken, "Deleted");
        let again = reopened.ensure_deletion(&plc).unwrap();
        assert_eq!(again.hash, deleted.hash);
        assert_eq!(reopened.blocks(&plc.name).len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deletion_identity_includes_namespace_and_uid() {
        let ledger = Ledger::in_memory();
        let first = identity("factory-a", "pump-1", "uid-a");
        let other_namespace = identity("factory-b", "pump-1", "uid-b");
        let recreated = identity("factory-a", "pump-1", "uid-c");
        let deleted = ledger.ensure_deletion(&first).unwrap();
        let other = ledger.ensure_deletion(&other_namespace).unwrap();
        let again = ledger.ensure_deletion(&first).unwrap();
        let created_again = ledger.ensure_deletion(&recreated).unwrap();
        assert_eq!(again.hash, deleted.hash);
        assert_ne!(other.hash, deleted.hash);
        assert_ne!(created_again.hash, deleted.hash);
        assert_eq!(ledger.blocks("pump-1").len(), 3);
    }

    #[test]
    fn tampered_deletion_block_fails_to_load() {
        let dir = scratch("tamper");
        let ledger = Ledger::open(&dir).unwrap();
        let plc = identity("factory", "pump-1", "uid-1");
        ledger.ensure_deletion(&plc).unwrap();
        drop(ledger);

        let path = dir.join(ledger_file_name(&plc.key()));
        let raw = fs::read_to_string(&path).unwrap();
        fs::write(&path, raw.replace("Deleted", "Edited")).unwrap();
        match Ledger::open(&dir) {
            Err(err) => assert!(matches!(err, AuditError::Chain(_) | AuditError::Signature)),
            Ok(_) => panic!("tampered ledger must not load"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
