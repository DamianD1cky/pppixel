use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pppixel_core::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent_api::{dispatch_command, ExecutionContext, SceneWorldCache};
use crate::headless::HeadlessRenderer;
use crate::protocol::{
    atomic_write_bytes, read_project_manifest, ApiEnvelope, CliFailure, EXIT_ASSET_OR_CONFLICT,
    EXIT_OK, EXIT_SCHEMA_OR_ARG,
};

pub const DAEMON_LOCK_FILE: &str = ".pppixeld.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonDescriptor {
    pub addr: String,
    pub pid: u32,
    pub token: String,
    pub backend: String,
    pub project_root: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRpcRequest {
    pub token: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRpcResponse {
    pub exit_code: i32,
    pub envelope: ApiEnvelope,
}

struct DaemonState {
    project_root: PathBuf,
    renderer: Option<HeadlessRenderer>,
    scene_cache: SceneWorldCache,
    backend_label: String,
    requests_served: u64,
}

pub struct RunningDaemon {
    pub descriptor: DaemonDescriptor,
    stop_flag: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl RunningDaemon {
    pub fn stop(mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.descriptor.addr);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(Path::new(&self.descriptor.project_root).join(DAEMON_LOCK_FILE));
    }
}

impl Drop for RunningDaemon {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.descriptor.addr);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(Path::new(&self.descriptor.project_root).join(DAEMON_LOCK_FILE));
    }
}

fn generate_session_token() -> String {
    let mut entropy = [0u8; 32];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(&mut entropy).is_ok() {
            return sha256_hex(&entropy);
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let seed = format!("pppixeld:{pid}:{nanos}:{:p}", &entropy);
    sha256_hex(seed.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Starts a loopback-only `pppixeld` server in a background thread with pre-warmed `wgpu`.
pub fn start_daemon_in_background(
    project_root: &Path,
    port: u16,
    prewarm_gpu: bool,
) -> Result<RunningDaemon, CliFailure> {
    let root_canon = fs::canonicalize(project_root).map_err(|e| {
        CliFailure::schema_error(
            format!("Invalid project root '{}': {e}", project_root.display()),
            "Run `pppixel project init` first or pass --project <dir>.",
        )
    })?;

    let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(bind_addr).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to bind loopback daemon at {bind_addr}: {e}"),
            "Choose a free port with --port <N> or 0 for an ephemeral port.",
        )
    })?;
    let actual_addr = listener.local_addr().map_err(|e| {
        CliFailure::asset_error(format!("Failed to query daemon socket addr: {e}"), "Retry startup.")
    })?;

    let (renderer, backend_label) = if prewarm_gpu {
        match HeadlessRenderer::new() {
            Ok(r) => {
                let label = r.backend_label().to_string();
                (Some(r), label)
            }
            Err(_) => (None, "unavailable".to_string()),
        }
    } else {
        (None, "lazy".to_string())
    };

    let token = generate_session_token();
    let descriptor = DaemonDescriptor {
        addr: actual_addr.to_string(),
        pid: std::process::id(),
        token: token.clone(),
        backend: backend_label.clone(),
        project_root: root_canon.display().to_string(),
    };

    let desc_path = root_canon.join(DAEMON_LOCK_FILE);
    let desc_bytes = serde_json::to_vec_pretty(&descriptor).map_err(|e| {
        CliFailure::schema_error(e.to_string(), "Failed to serialize daemon descriptor.")
    })?;
    atomic_write_bytes(&desc_path, &desc_bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&desc_path, fs::Permissions::from_mode(0o600));
    }

    let state = Arc::new(Mutex::new(DaemonState {
        project_root: root_canon.clone(),
        renderer,
        scene_cache: SceneWorldCache::new(),
        backend_label,
        requests_served: 0,
    }));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_flag);
    let token_clone = token;

    let join = thread::spawn(move || {
        for stream_res in listener.incoming() {
            if stop_clone.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream_res else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
            let should_stop = handle_connection(stream, &state, &token_clone);
            if should_stop {
                stop_clone.store(true, Ordering::SeqCst);
                break;
            }
        }
        let _ = fs::remove_file(root_canon.join(DAEMON_LOCK_FILE));
    });

    Ok(RunningDaemon {
        descriptor,
        stop_flag,
        join: Some(join),
    })
}

/// Runs `pppixeld` in the foreground until a `daemon stop` RPC arrives.
pub fn run_daemon_blocking(
    project_root: &Path,
    port: u16,
    prewarm_gpu: bool,
) -> Result<(), CliFailure> {
    let mut running = start_daemon_in_background(project_root, port, prewarm_gpu)?;
    let info = serde_json::to_string(&ApiEnvelope::ok(
        read_project_manifest(project_root).map(|m| m.revision).unwrap_or(0),
        running.descriptor.backend.clone(),
        json!({
            "status": "listening",
            "addr": running.descriptor.addr,
            "pid": running.descriptor.pid,
            "project_root": running.descriptor.project_root
        }),
    ))
    .unwrap_or_default();
    println!("{info}");
    if let Some(handle) = running.join.take() {
        let _ = handle.join();
    }
    let _ = fs::remove_file(Path::new(&running.descriptor.project_root).join(DAEMON_LOCK_FILE));
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<Mutex<DaemonState>>,
    expected_token: &str,
) -> bool {
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return false;
        }
    }

    let req: DaemonRpcRequest = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(err) => {
            let fail = CliFailure::new(
                EXIT_SCHEMA_OR_ARG,
                "INVALID_RPC_JSON",
                format!("Malformed RPC request: {err}"),
                "Send newline-delimited JSON {\"token\": ..., \"args\": [...]}.",
            );
            let resp = DaemonRpcResponse {
                exit_code: fail.exit_code,
                envelope: ApiEnvelope::from_failure(&fail),
            };
            let _ = write_json_line(&mut stream, &resp);
            return false;
        }
    };

    if !constant_time_eq(req.token.as_bytes(), expected_token.as_bytes()) {
        let fail = CliFailure::new(
            EXIT_ASSET_OR_CONFLICT,
            "UNAUTHORIZED",
            "Invalid or missing pppixeld session token.",
            "Read token from <project>/.pppixeld.json.",
        );
        let resp = DaemonRpcResponse {
            exit_code: fail.exit_code,
            envelope: ApiEnvelope::from_failure(&fail),
        };
        let _ = write_json_line(&mut stream, &resp);
        return false;
    }

    let mut guard = state.lock().unwrap();
    guard.requests_served += 1;

    if req.args.len() >= 2 && req.args[0] == "daemon" {
        match req.args[1].as_str() {
            "status" => {
                let rev = read_project_manifest(&guard.project_root)
                    .map(|m| m.revision)
                    .unwrap_or(0);
                let resp = DaemonRpcResponse {
                    exit_code: EXIT_OK,
                    envelope: ApiEnvelope::ok(
                        rev,
                        guard.backend_label.clone(),
                        json!({
                            "running": true,
                            "pid": std::process::id(),
                            "project_root": guard.project_root.display().to_string(),
                            "gpu_prewarmed": guard.renderer.is_some(),
                            "requests_served": guard.requests_served
                        }),
                    ),
                };
                let _ = write_json_line(&mut stream, &resp);
                return false;
            }
            "stop" => {
                let rev = read_project_manifest(&guard.project_root)
                    .map(|m| m.revision)
                    .unwrap_or(0);
                let resp = DaemonRpcResponse {
                    exit_code: EXIT_OK,
                    envelope: ApiEnvelope::ok(
                        rev,
                        guard.backend_label.clone(),
                        json!({ "stopped": true }),
                    ),
                };
                let _ = write_json_line(&mut stream, &resp);
                return true;
            }
            _ => {}
        }
    }

    let (exit_code, envelope) = {
        let DaemonState {
            project_root,
            renderer,
            scene_cache,
            ..
        } = &mut *guard;
        let mut exec_ctx = ExecutionContext {
            project_root: project_root.clone(),
            renderer,
            scene_cache,
        };
        dispatch_command(&mut exec_ctx, &req.args)
    };
    if let Some(ref r) = guard.renderer {
        guard.backend_label = r.backend_label().to_string();
    }
    let resp = DaemonRpcResponse { exit_code, envelope };
    let _ = write_json_line(&mut stream, &resp);
    false
}

fn write_json_line(stream: &mut TcpStream, resp: &DaemonRpcResponse) -> std::io::Result<()> {
    let mut line = serde_json::to_string(resp).unwrap_or_default();
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

/// Sends a single RPC command to an explicit daemon address + token.
pub fn send_rpc(
    addr: &str,
    token: &str,
    args: &[String],
) -> Result<DaemonRpcResponse, String> {
    let mut stream = TcpStream::connect(addr).map_err(|e| format!("Failed to connect to {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let req = DaemonRpcRequest {
        token: token.to_string(),
        args: args.to_vec(),
    };
    let mut payload = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("RPC write failed: {e}"))?;
    stream.flush().map_err(|e| format!("RPC flush failed: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("RPC read failed: {e}"))?;
    serde_json::from_str::<DaemonRpcResponse>(&line)
        .map_err(|e| format!("Invalid RPC response JSON: {e}"))
}

/// Attempts to discover `<project_root>/.pppixeld.json` and forward `args` to the running daemon.
pub fn try_forward_to_daemon(
    project_root: &Path,
    args: &[String],
) -> Option<Result<DaemonRpcResponse, String>> {
    let desc_path = project_root.join(DAEMON_LOCK_FILE);
    if !desc_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&desc_path).ok()?;
    let desc: DaemonDescriptor = serde_json::from_str(&raw).ok()?;
    match send_rpc(&desc.addr, &desc.token, args) {
        Ok(resp) => Some(Ok(resp)),
        Err(_) => None, // Stale lock file; caller falls back to direct in-process execution.
    }
}
