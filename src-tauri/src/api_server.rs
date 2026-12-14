use crate::adb_bridge;

use crate::config::Config;
use crate::device::DeviceStore;
use crate::emulator::EmulatorStore;
use crate::extras::{self, RecordingStore};
use crate::fingerprint;
use crate::paths;
use crate::sdk;
use crate::set_proxy::ProxyStore;

use actix_web::{web, App, HttpResponse, HttpServer};
use bytes::Bytes;
use futures::Stream;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::sync::mpsc;

// ── Shared application state ─────────────────────────────────────────────────

pub struct AppState {
    pub device_store: Arc<DeviceStore>,
    pub emulator_store: Arc<EmulatorStore>,
    pub config: Arc<Mutex<Config>>,
    pub proxy_store: Arc<ProxyStore>,
    pub rec_store: Arc<RecordingStore>,
}

// ── Request / Response types ─────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct AdbRequest {
    pub cmd: String,
}

#[derive(Serialize)]
struct ApiError {
    success: bool,
    error: String,
}

fn err(msg: &str) -> HttpResponse {
    HttpResponse::BadRequest().json(ApiError {
        success: false,
        error: msg.to_string(),
    })
}

fn not_found(msg: &str) -> HttpResponse {
    HttpResponse::NotFound().json(ApiError {
        success: false,
        error: msg.to_string(),
    })
}

fn ok_json<T: Serialize>(data: T) -> HttpResponse {
    HttpResponse::Ok().json(data)
}

// ── Route handlers ───────────────────────────────────────────────────────────

use serde_json::{json, Value};
async fn dispatch(
    state: web::Data<AppState>,
    op: &'static str,
    id: String,
    v: Value,
) -> HttpResponse {
    match web::block(move || state.execute(op, &id, v)).await {
        Ok(Ok(data)) => ok_json(data),
        Ok(Err(e)) if e == "Device not found" => not_found(&e),
        Ok(Err(e)) => err(&e),
        Err(e) => err(&e.to_string()),
    }
}
async fn list_devices(state: web::Data<AppState>) -> HttpResponse {
    match state.device_store.list() {
        Ok(devices) => ok_json(devices),
        Err(e) => err(&e),
    }
}
async fn create_device(state: web::Data<AppState>, body: web::Json<Value>) -> HttpResponse {
    dispatch(state, "create", String::new(), body.into_inner()).await
}
async fn clone_device(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<Value>,
) -> HttpResponse {
    dispatch(
        state,
        "clone",
        path.into_inner(),
        json!({"name":body["target_name"]}),
    )
    .await
}
async fn start_device(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    dispatch(state, "start", path.into_inner(), json!({"headless":true})).await
}
async fn stop_device(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    dispatch(state, "stop", path.into_inner(), Value::Null).await
}
async fn delete_device(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    dispatch(state, "delete", path.into_inner(), Value::Null).await
}
async fn snapshot(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<Value>,
) -> HttpResponse {
    dispatch(state, "snapshot", path.into_inner(), body.into_inner()).await
}
async fn events(state: web::Data<AppState>) -> HttpResponse {
    let feed = futures::stream::unfold(state, |s| async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let data = match s.device_store.list() {
            Ok(list) => json!(list),
            Err(e) => json!({"error":e}),
        };
        Some((
            Ok::<_, actix_web::Error>(Bytes::from(format!("data: {data}\n\n"))),
            s,
        ))
    });
    HttpResponse::Ok()
        .content_type("text/event-stream")
        .streaming(feed)
}
// POST /api/devices/{id}/adb
async fn adb_shell(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<AdbRequest>,
) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match state.config.lock().unwrap().sdk_path.clone() {
        Some(p) => PathBuf::from(p),
        None => return err("SDK not configured"),
    };
    let dev = match state.device_store.get(&id) {
        Some(d) => d,
        None => return not_found("Device not found"),
    };
    if dev.status != "running" {
        return err("Device must be running");
    }
    let serial = format!("emulator-{}", dev.port);
    match adb_bridge::shell(&sdk_path, &serial, &body.cmd) {
        Ok(output) => ok_json(serde_json::json!({ "output": output })),
        Err(e) => err(&e),
    }
}

// GET /api/profiles
async fn list_profiles() -> HttpResponse {
    let profiles = fingerprint::list_profiles(&paths::profiles_dir());
    ok_json(profiles)
}

// ── SSE logcat stream ────────────────────────────────────────────────────────

/// A simple Stream wrapper around an mpsc receiver.
struct MpscStream {
    rx: mpsc::Receiver<Bytes>,
}

impl Stream for MpscStream {
    type Item = Result<Bytes, actix_web::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx).map(|opt| opt.map(Ok))
    }
}

// GET /api/devices/{id}/logcat  (SSE)
async fn logcat_stream(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    let id = path.into_inner();

    let sdk_path = match state.config.lock().unwrap().sdk_path.clone() {
        Some(p) => PathBuf::from(p),
        None => return err("SDK not configured"),
    };
    let dev = match state.device_store.get(&id) {
        Some(d) => d,
        None => return not_found("Device not found"),
    };

    if dev.status != "running" {
        return err("Device must be running");
    }
    let serial = format!("emulator-{}", dev.port);
    let adb = sdk::get_adb_path(&sdk_path);

    let (tx, rx) = mpsc::channel::<Bytes>(32);

    // Spawn a blocking thread to run `adb logcat` and forward lines as SSE events.
    std::thread::spawn(move || {
        use std::io::BufRead;
        use std::process::Stdio;

        let mut child = match sdk::new_command(&adb)
            .args(["-s", &serial, "logcat"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.blocking_send(Bytes::from(format!("event: error\ndata: {}\n\n", e)));
                return;
            }
        };

        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => return,
        };

        let reader = std::io::BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    let sse = format!("data: {}\n\n", text);
                    if tx.blocking_send(Bytes::from(sse)).is_err() {
                        break; // client disconnected
                    }
                }
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    });

    HttpResponse::Ok()
        .content_type("text/event-stream")
        .insert_header(("Cache-Control", "no-cache"))
        .insert_header(("Connection", "keep-alive"))
        .streaming(MpscStream { rx })
}

// ── Control endpoints (identity, install, gps, proxy, hide-root, screenshot, record) ──

fn sdk_path_of(state: &AppState) -> Result<PathBuf, String> {
    match state.config.lock().unwrap().sdk_path.clone() {
        Some(p) => Ok(PathBuf::from(p)),
        None => Err("SDK not configured".into()),
    }
}

fn resolve_serial(state: &AppState, id: &str) -> Result<String, String> {
    let dev = state.device_store.get(id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    Ok(format!("emulator-{}", dev.port))
}

#[derive(Deserialize)]
struct IdentityRequest {
    profile_name: String,
}

#[derive(Deserialize)]
struct InstallRequest {
    apk_path: String,
}

#[derive(Deserialize)]
struct GpsRequest {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct HideRootRequest {
    #[serde(default)]
    packages: Vec<String>,
}

// POST /api/devices/{id}/identity — apply a fingerprint profile
async fn apply_identity(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<IdentityRequest>,
) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    let profiles = fingerprint::list_profiles(&paths::profiles_dir());
    let profile = match profiles.into_iter().find(|p| p.name == body.profile_name) {
        Some(p) => p,
        None => return not_found("Profile not found"),
    };
    match fingerprint::apply_to_device(&sdk_path, &serial, &profile) {
        Ok(summary) => ok_json(serde_json::json!({ "summary": summary })),
        Err(e) => err(&e),
    }
}

// POST /api/devices/{id}/install — install an APK
async fn install_apk(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<InstallRequest>,
) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    match adb_bridge::install_apk(&sdk_path, &serial, &body.apk_path) {
        Ok(out) => ok_json(serde_json::json!({ "output": out })),
        Err(e) => err(&e),
    }
}

// POST /api/devices/{id}/gps — mock GPS location
async fn gps_set(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<GpsRequest>,
) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    match extras::set_gps(&sdk_path, &serial, body.lat, body.lon) {
        Ok(()) => ok_json(serde_json::json!({ "status": "ok" })),
        Err(e) => err(&e),
    }
}

// POST /api/devices/{id}/proxy — set per-device HTTP proxy
async fn set_proxy(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<Value>,
) -> HttpResponse {
    dispatch(state, "proxy", path.into_inner(), body.into_inner()).await
}
// POST /api/devices/{id}/hide-root — Magisk DenyList + Zygisk + NoHello
async fn hide_root(
    state: web::Data<AppState>,
    path: web::Path<String>,
    body: web::Json<HideRootRequest>,
) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    match adb_bridge::hide_root_core(&sdk_path, &serial, &body.packages) {
        Ok(summary) => ok_json(serde_json::json!({ "summary": summary })),
        Err(e) => err(&e),
    }
}

// GET /api/devices/{id}/screenshot — capture a PNG screenshot
async fn screenshot(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    match web::block(move || {
        crate::emulator::adb(
            &sdk_path,
            &["-s", &serial, "exec-out", "screencap", "-p"],
            10,
        )
    })
    .await
    {
        Ok(Ok(bytes)) => HttpResponse::Ok().content_type("image/png").body(bytes),
        Ok(Err(e)) => err(&e),
        Err(e) => err(&e.to_string()),
    }
}

// POST /api/devices/{id}/record/start
async fn record_start(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    match extras::start_recording(&sdk_path, &serial, &id, &state.rec_store) {
        Ok(()) => ok_json(serde_json::json!({ "status": "recording" })),
        Err(e) => err(&e),
    }
}

// POST /api/devices/{id}/record/stop
async fn record_stop(state: web::Data<AppState>, path: web::Path<String>) -> HttpResponse {
    let id = path.into_inner();
    let sdk_path = match sdk_path_of(&state) {
        Ok(p) => p,
        Err(e) => return err(&e),
    };
    let serial = match resolve_serial(&state, &id) {
        Ok(s) => s,
        Err(e) => return err(&e),
    };
    let out_dir = std::env::temp_dir();
    match extras::stop_recording(&sdk_path, &serial, &id, &state.rec_store, &out_dir) {
        Ok(local) => ok_json(serde_json::json!({ "path": local.to_string_lossy() })),
        Err(e) => err(&e),
    }
}

// ── Route configuration ──────────────────────────────────────────────────────

pub(crate) fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api")
            .guard(actix_web::guard::fn_guard(token_guard))
            .route("/events", web::get().to(events))
            .route("/devices/{id}/snapshot", web::post().to(snapshot))
            .route(
                "/openapi.json",
                web::get().to(|| async {
                    HttpResponse::Ok()
                        .content_type("application/json")
                        .body(include_str!("../../openapi.json"))
                }),
            )
            .route("/devices", web::post().to(create_device))
            .route("/devices", web::get().to(list_devices))
            .route("/devices/{id}/start", web::post().to(start_device))
            .route("/devices/{id}/stop", web::post().to(stop_device))
            .route("/devices/{id}", web::delete().to(delete_device))
            .route("/devices/{id}/clone", web::post().to(clone_device))
            .route("/devices/{id}/adb", web::post().to(adb_shell))
            .route("/devices/{id}/logcat", web::get().to(logcat_stream))
            .route("/devices/{id}/identity", web::post().to(apply_identity))
            .route("/devices/{id}/install", web::post().to(install_apk))
            .route("/devices/{id}/gps", web::post().to(gps_set))
            .route("/devices/{id}/proxy", web::post().to(set_proxy))
            .route("/devices/{id}/hide-root", web::post().to(hide_root))
            .route("/devices/{id}/screenshot", web::get().to(screenshot))
            .route("/devices/{id}/record/start", web::post().to(record_start))
            .route("/devices/{id}/record/stop", web::post().to(record_stop))
            .route("/profiles", web::get().to(list_profiles)),
    );
}

// ── Server lifecycle management ──────────────────────────────────────────────

/// Auth token for the REST API. Populated when the server starts, cleared on stop.
/// Every /api route is gated on the `x-api-token` header matching this value,
/// which blocks cross-site (CSRF) requests from arbitrary web pages.
pub(crate) static API_TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn token_guard(ctx: &actix_web::guard::GuardContext) -> bool {
    let Ok(guard) = API_TOKEN.lock() else {
        return false;
    };
    let Some(token) = guard.as_deref() else {
        return false;
    };
    ctx.head()
        .headers()
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == token)
        .unwrap_or(false)
}

static SERVER_HANDLE: Mutex<Option<actix_web::dev::ServerHandle>> = Mutex::new(None);

/// Start the REST API server on the given port.  Spawns the server onto a
/// dedicated OS thread so the Tauri main thread stays unblocked.
pub fn start_api_server(state: Arc<AppState>, port: u16) -> Result<(), String> {
    let mut guard = SERVER_HANDLE.lock().map_err(|e| e.to_string())?;
    if guard.is_some() {
        return Err("API server is already running".to_string());
    }

    // Publish the auth token so the route guard can enforce it.
    let token = state
        .config
        .lock()
        .map_err(|e| e.to_string())?
        .api_token
        .clone();
    if token.is_empty() {
        return Err("Missing API token".into());
    }

    let server = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::from(state.clone()))
            .configure(configure_routes)
    })
    .disable_signals()
    .shutdown_timeout(2)
    .bind(("127.0.0.1", port))
    .map_err(|e| format!("Failed to bind port {}: {}", port, e))?
    .run();

    *API_TOKEN.lock().map_err(|e| e.to_string())? = Some(token);
    let handle = server.handle();
    *guard = Some(handle);

    // Run the server on a dedicated thread.
    std::thread::spawn(move || {
        let rt = actix_rt::System::new();
        rt.block_on(server).ok();
    });

    Ok(())
}

/// Stop a running REST API server.
pub fn stop_api_server() -> Result<(), String> {
    let mut guard = SERVER_HANDLE.lock().map_err(|e| e.to_string())?;
    match guard.take() {
        Some(handle) => {
            std::thread::spawn(move || actix_rt::System::new().block_on(handle.stop(true)))
                .join()
                .map_err(|_| "Failed to shut down server")?;
            *API_TOKEN.lock().map_err(|e| e.to_string())? = None;
            Ok(())
        }
        None => Err("API server is not running".to_string()),
    }
}

pub fn running() -> bool {
    SERVER_HANDLE.lock().is_ok_and(|g| g.is_some())
}
