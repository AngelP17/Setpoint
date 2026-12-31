//! Runs the real `reconcile` against a small in-process Kubernetes API and Modbus peer.

use crate::controller::{reconcile, Context, Error};
use crate::crd::IndustrialPLC;
use crate::metrics::OperatorMetrics;
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use kube::runtime::controller::Action;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// One IndustrialPLC as the API server stores it. Patches are JSON merge patches.
type Stored = Arc<Mutex<Value>>;

/// What the small Kubernetes API holds. `other_client` is a patch that someone else, such as
/// another replica, gets in just before the next status patch arrives.
#[derive(Clone)]
struct ApiServer {
    plc: Stored,
    other_client: Arc<Mutex<Option<Value>>>,
}

/// Leadership is one flag per process, so passes of different tests take turns.
static PASS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn merge(target: &mut Value, patch: Value) {
    match patch {
        Value::Object(fields) => {
            if !target.is_object() {
                *target = json!({});
            }
            for (key, value) in fields {
                if value.is_null() {
                    target.as_object_mut().unwrap().remove(&key);
                } else {
                    merge(&mut target[key.as_str()], value);
                }
            }
        }
        value => *target = value,
    }
}

fn save(plc: &mut Value, patch: Value) {
    merge(plc, patch);
    let version = plc["metadata"]["resourceVersion"].as_str().unwrap();
    let next = version.parse::<u64>().unwrap() + 1;
    plc["metadata"]["resourceVersion"] = json!(next.to_string());
}

async fn api(
    State(server): State<ApiServer>,
    method: Method,
    uri: axum::http::Uri,
    body: String,
) -> Response {
    let plc = server.plc;
    let path = uri.path();
    if path.ends_with("/events") {
        return Json(serde_json::from_str::<Value>(&body).unwrap()).into_response();
    }
    if path.ends_with("/industrialplcs") {
        return Json(json!({
            "apiVersion": "setpoint.io/v1", "kind": "IndustrialPLCList",
            "metadata": {}, "items": [plc.lock().unwrap().clone()],
        }))
        .into_response();
    }
    let mut plc = plc.lock().unwrap();
    if method == Method::PATCH {
        if path.ends_with("/status") {
            if let Some(theirs) = server.other_client.lock().unwrap().take() {
                save(&mut plc, theirs);
            }
        }
        let patch: Value = serde_json::from_str(&body).unwrap();
        let expected = &patch["metadata"]["resourceVersion"];
        if !expected.is_null() && *expected != plc["metadata"]["resourceVersion"] {
            let refused = json!({
                "kind": "Status", "status": "Failure", "reason": "Conflict", "code": 409,
                "message": "the object has been modified",
            });
            return (StatusCode::CONFLICT, Json(refused)).into_response();
        }
        save(&mut plc, patch);
    }
    Json(plc.clone()).into_response()
}

/// A register that takes writes. `answer_writes` off is a lost reply, `accept_writes`
/// off is a device that keeps its own value. `write_ends_leadership` lets the operator's
/// leadership run out during the write.
struct Device {
    value: AtomicU16,
    writes: AtomicU32,
    answer_writes: AtomicBool,
    accept_writes: AtomicBool,
    write_ends_leadership: AtomicBool,
}

async fn modbus(listener: TcpListener, device: Arc<Device>) {
    while let Ok((mut socket, _)) = listener.accept().await {
        let device = Arc::clone(&device);
        tokio::spawn(async move {
            let mut buf = [0_u8; 260];
            while matches!(socket.read(&mut buf).await, Ok(12..)) {
                if buf[7] == 3 {
                    let [high, low] = device.value.load(Ordering::SeqCst).to_be_bytes();
                    let reply = [buf[0], buf[1], 0, 0, 0, 5, buf[6], 3, 2, high, low];
                    let _ = socket.write_all(&reply).await;
                } else {
                    device.writes.fetch_add(1, Ordering::SeqCst);
                    if device.write_ends_leadership.load(Ordering::SeqCst) {
                        crate::leader::set_leadership_for_test(false);
                    }
                    if device.accept_writes.load(Ordering::SeqCst) {
                        let value = u16::from_be_bytes([buf[10], buf[11]]);
                        device.value.store(value, Ordering::SeqCst);
                    }
                    if !device.answer_writes.load(Ordering::SeqCst) {
                        return;
                    }
                    let _ = socket.write_all(&buf[..12]).await;
                }
            }
        });
    }
}

struct Cluster {
    stored: Stored,
    other_client: Arc<Mutex<Option<Value>>>,
    device: Arc<Device>,
    ctx: Arc<Context>,
}

impl Cluster {
    async fn start(registers: Value) -> Self {
        let device = Arc::new(Device {
            value: AtomicU16::new(900),
            writes: AtomicU32::new(0),
            answer_writes: AtomicBool::new(true),
            accept_writes: AtomicBool::new(true),
            write_ends_leadership: AtomicBool::new(false),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(modbus(listener, Arc::clone(&device)));

        let stored: Stored = Arc::new(Mutex::new(json!({
            "apiVersion": "setpoint.io/v1", "kind": "IndustrialPLC",
            "metadata": {
                "name": "line-1", "namespace": "factory", "uid": format!("uid-{port}"),
                "generation": 1, "resourceVersion": "1", "finalizers": ["setpoint.io/finalizer"],
            },
            "spec": { "deviceAddress": "127.0.0.1", "port": port, "registers": registers },
        })));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let other_client = Arc::default();
        let app = Router::new().fallback(any(api)).with_state(ApiServer {
            plc: Arc::clone(&stored),
            other_client: Arc::clone(&other_client),
        });
        tokio::spawn(async move { axum::serve(listener, app).await });

        let client = kube::Client::try_from(kube::Config::new(url.parse().unwrap())).unwrap();
        let ctx = Arc::new(Context {
            client,
            metrics: Arc::new(OperatorMetrics::new().unwrap()),
            reporter: "test".to_string().into(),
        });
        Self {
            stored,
            other_client,
            device,
            ctx,
        }
    }

    /// One pass over the resource as it is stored now.
    async fn pass(&self) {
        self.try_pass().await.unwrap();
    }

    async fn try_pass(&self) -> Result<Action, Error> {
        let plc = self.stored.lock().unwrap().clone();
        self.pass_from(&plc).await
    }

    /// One pass that is handed `plc`, as the controller does with the copy in its watch cache.
    async fn pass_from(&self, plc: &Value) -> Result<Action, Error> {
        let _turn = PASS.lock().await;
        crate::leader::set_leadership_for_test(true);
        let plc: IndustrialPLC = serde_json::from_value(plc.clone()).unwrap();
        reconcile(Arc::new(plc), Arc::clone(&self.ctx)).await
    }

    fn status(&self) -> Value {
        self.stored.lock().unwrap()["status"].clone()
    }
}

fn register(name: &str, address: u16) -> Value {
    json!({
        "name": name, "address": address, "desiredValue": 2500,
        "remediation": { "strategy": "Auto", "cooldownSecs": 0, "maxCorrectionsPerHour": 2 },
    })
}

#[tokio::test]
async fn a_write_without_a_reply_counts_towards_the_hourly_limit() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.device.answer_writes.store(false, Ordering::SeqCst);
    cluster.device.accept_writes.store(false, Ordering::SeqCst);
    for _ in 0..5 {
        cluster.pass().await;
    }
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 2);
    let speed = &cluster.status()["registers"][0];
    assert_eq!(speed["correctionsApplied"], 0);
    assert_eq!(speed["inSync"], false);
}

#[tokio::test]
async fn a_write_counts_towards_the_hourly_limit_when_the_audit_block_cannot_be_saved() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.device.accept_writes.store(false, Ordering::SeqCst);
    cluster.stored.lock().unwrap()["metadata"]["uid"] =
        json!(format!("{}1", crate::crypto::UNWRITABLE_AUDIT_UID));
    for _ in 0..5 {
        let error = cluster.try_pass().await.unwrap_err();
        assert!(matches!(error, Error::Audit(_)), "{error}");
    }
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_write_counts_towards_the_hourly_limit_when_leadership_ends_after_it() {
    let cluster = Cluster::start(json!([register("speed", 1), register("other", 2)])).await;
    cluster.device.accept_writes.store(false, Ordering::SeqCst);
    cluster
        .device
        .write_ends_leadership
        .store(true, Ordering::SeqCst);
    for _ in 0..5 {
        cluster.pass().await;
    }
    // Two for each register: the first uses up its limit, then the second gets its turn.
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_pass_that_lost_leadership_does_not_undo_what_the_new_leader_saved() {
    let mut other = register("other", 2);
    other["desiredValue"] = json!(3000);
    let cluster = Cluster::start(json!([register("speed", 1), other])).await;
    cluster
        .device
        .write_ends_leadership
        .store(true, Ordering::SeqCst);
    cluster.pass().await;
    assert_eq!(cluster.status()["registers"][0]["correctionsApplied"], 1);
    // The register drifts and the next pass corrects it again. Before that can be saved, the
    // new leader saves a correction of its own. Its clock is an hour behind.
    cluster.device.value.store(900, Ordering::SeqCst);
    let mut newer = cluster.status();
    let theirs = json!({ "timestamp": chrono::Utc::now().to_rfc3339(), "value": 2500 });
    let writes = newer["registers"][0]["recentCorrections"].as_array_mut();
    writes.unwrap().push(theirs.clone());
    newer["registers"][0]["correctionsApplied"] = json!(2);
    let behind = chrono::Utc::now() - chrono::Duration::hours(1);
    newer["lastUpdate"] = json!(behind.to_rfc3339());
    newer["message"] = json!("saved by the new leader");
    *cluster.other_client.lock().unwrap() = Some(json!({ "status": newer }));
    cluster.pass().await;

    let status = cluster.status();
    assert_eq!(status["message"], "saved by the new leader");
    let writes = status["registers"][0]["recentCorrections"].as_array();
    let writes = writes.unwrap();
    assert!(writes.contains(&theirs), "{writes:#?}");
    assert_eq!(writes.len(), 3, "{writes:#?}");
    assert_eq!(status["registers"][0]["correctionsApplied"], 3);
    assert_eq!(
        status["registers"][0]["lastCorrectionAt"],
        writes[2]["timestamp"]
    );
}

#[tokio::test]
async fn a_pass_that_ends_late_does_not_undo_what_the_new_leader_saved() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.device.value.store(2500, Ordering::SeqCst);
    cluster.pass().await;
    // The register drifts and a pass corrects it, but stalls before it saves its status. By
    // then a new leader has corrected it too: two corrections, which is the hourly limit.
    cluster.device.value.store(900, Ordering::SeqCst);
    let mut newer = cluster.status();
    let theirs = json!({ "timestamp": chrono::Utc::now().to_rfc3339(), "value": 2500 });
    newer["registers"][0]["recentCorrections"] = json!([theirs]);
    newer["registers"][0]["correctionsApplied"] = json!(1);
    newer["message"] = json!("saved by the new leader");
    *cluster.other_client.lock().unwrap() = Some(json!({ "status": newer }));
    cluster.pass().await;
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 1);

    // It drifts again. A third correction would exceed the limit.
    let status = cluster.status();
    cluster.device.value.store(900, Ordering::SeqCst);
    cluster.pass().await;
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 1);
    assert_eq!(status["registers"][0]["correctionsApplied"], 2);
    assert_eq!(status["message"], "saved by the new leader");
}

#[tokio::test]
async fn passes_from_an_old_cached_copy_keep_the_limit_and_the_status_current() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    let cached = cluster.stored.lock().unwrap().clone();
    for _ in 0..5 {
        cluster.device.value.store(900, Ordering::SeqCst);
        cluster.pass_from(&cached).await.unwrap();
    }
    assert_eq!(cluster.device.writes.load(Ordering::SeqCst), 2);
    assert_eq!(cluster.status()["phase"], "DriftDetected");
}

#[tokio::test]
async fn a_write_to_an_added_register_counts_when_an_older_status_was_saved_meanwhile() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.device.value.store(2500, Ordering::SeqCst);
    cluster.pass().await;
    // A register is added. Before the pass that corrects it saves, another replica saves a
    // status that does not know the register yet.
    let mut older = cluster.status();
    older["message"] = json!("saved by the other replica");
    let mut added = register("added", 2);
    added["desiredValue"] = json!(3000);
    cluster.stored.lock().unwrap()["spec"]["registers"] = json!([register("speed", 1), added]);
    *cluster.other_client.lock().unwrap() = Some(json!({ "status": older }));
    cluster.pass().await;
    let status = cluster.status();
    assert_eq!(status["message"], "saved by the other replica");
    assert_eq!(status["registers"][1]["name"], "added");
    assert_eq!(status["registers"][1]["correctionsApplied"], 1);
}

#[tokio::test]
async fn a_spec_edited_during_a_pass_ends_with_its_own_registers() {
    let cluster = Cluster::start(json!([register("speed", 1), register("old", 2)])).await;
    cluster.pass().await;
    *cluster.other_client.lock().unwrap() = Some(json!({
        "metadata": { "generation": 2 },
        "spec": { "registers": [register("speed", 7), register("added", 3)] },
    }));
    cluster.pass().await;
    // The edit starts the next pass.
    cluster.pass().await;
    let status = cluster.status();
    let registers = status["registers"].as_array().unwrap();
    let found: Vec<_> = registers
        .iter()
        .map(|r| (&r["name"], &r["address"]))
        .collect();
    assert_eq!(
        found,
        [(&json!("speed"), &json!(7)), (&json!("added"), &json!(3))]
    );
    assert_eq!(status["phase"], "Connected", "{}", status["message"]);
}

#[tokio::test]
async fn a_write_that_landed_without_a_reply_is_confirmed_by_the_readback() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.device.answer_writes.store(false, Ordering::SeqCst);
    cluster.pass().await;
    let status = cluster.status();
    assert_eq!(status["registers"][0]["correctionsApplied"], 1);
    assert_eq!(status["registers"][0]["inSync"], true);
    assert_eq!(status["phase"], "Connected");
}

#[tokio::test]
async fn a_register_removed_from_the_spec_leaves_the_status() {
    let cluster = Cluster::start(json!([register("speed", 1), register("old", 2)])).await;
    cluster.device.value.store(2500, Ordering::SeqCst);
    cluster.pass().await;
    assert_eq!(cluster.status()["phase"], "Connected");

    // The device was unreachable once, then the register was removed.
    cluster.stored.lock().unwrap()["status"]["registers"][1]["currentValue"] = Value::Null;
    cluster.stored.lock().unwrap()["status"]["registers"][1]["inSync"] = json!(false);
    cluster.stored.lock().unwrap()["spec"]["registers"] = json!([register("speed", 1)]);
    cluster.pass().await;
    let status = cluster.status();
    assert_eq!(status["phase"], "Connected", "{}", status["message"]);
    assert_eq!(status["registers"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_changed_address_or_strategy_reaches_the_status() {
    let cluster = Cluster::start(json!([register("speed", 1)])).await;
    cluster.pass().await;
    let mut halt = register("speed", 7);
    halt["remediation"]["strategy"] = json!("Halt");
    cluster.stored.lock().unwrap()["spec"]["registers"] = json!([halt, register("other", 2)]);
    cluster.device.value.store(900, Ordering::SeqCst);
    cluster.pass().await;
    let status = cluster.status();
    assert_eq!(status["registers"][0]["address"], 7);
    assert_eq!(status["registers"][0]["strategy"], "Halt");
}
