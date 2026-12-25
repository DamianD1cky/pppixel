use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use pppixel_core::EngineError;
use pppixel_runtime::ProjectStore;
use serde::Deserialize;
use serde_json::json;

use crate::agent_api::dispatch_cli;
use crate::headless::HeadlessGpu;
use crate::protocol::{ApiEnvelope, CliFailure};

#[derive(Deserialize)]
struct RpcRequest {
    argv: Vec<String>,
}

/// Runs the local HTTP/JSON `pppixeld` daemon with a persistent warm wgpu device and unified
/// `ProjectStore`. Reports structured GPU init errors instead of silently degrading.
pub fn run_daemon_blocking(
    project_root: &Path,
    port: u16,
    prewarm_gpu: bool,
) -> Result<(), CliFailure> {
    let mut store = ProjectStore::open(project_root)
        .map_err(|e| CliFailure::from_engine("daemon.start", &e))?;
    if let Err(err) = store.scan_changes(None) {
        tracing::error!(error = %err, "pppixeld initial ProjectStore scan failed");
        return Err(CliFailure::from_engine("daemon.start", &err));
    }

    let (warm_gpu, gpu_init_error) = if prewarm_gpu {
        match HeadlessGpu::initialize() {
            Ok(gpu) => (Some(gpu), None),
            Err(err) => {
                tracing::error!(error_code = %err.error.code, message = %err.error.message, "pppixeld warm GPU initialization failed");
                (None, Some(err.error))
            }
        }
    } else {
        (None, None)
    };

    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|source| {
        CliFailure::from_engine(
            "daemon.start",
            &pppixel_core::EngineError::Io {
                path: project_root.to_path_buf(),
                source,
            },
        )
    })?;
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    tracing::info!(
        port = bound_port,
        project = %project_root.display(),
        gpu_ready = warm_gpu.is_some(),
        "pppixeld listening"
    );
    println!(
        "{}",
        serde_json::to_string(&json!({
            "daemon": "pppixeld",
            "port": bound_port,
            "project": project_root.display().to_string(),
            "gpu_ready": warm_gpu.is_some(),
            "gpu_error": gpu_init_error,
        }))
        .unwrap_or_default()
    );

    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            continue;
        };
        if handle_connection(&mut stream, &mut store, warm_gpu.as_ref(), gpu_init_error.as_ref()) {
            break;
        }
    }
    Ok(())
}

fn handle_connection(
    stream: &mut TcpStream,
    store: &mut ProjectStore,
    warm_gpu: Option<&HeadlessGpu>,
    gpu_error: Option<&crate::protocol::ApiError>,
) -> bool {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return false,
    });
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).is_err() || req_line.trim().is_empty() {
        return false;
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");

    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line == "\r\n" || line == "\n" || line.is_empty()
        {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0).min(4 * 1024 * 1024);
            }
        }
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() {
        return false;
    }

    if method == "GET" && path == "/health" {
        let (changed, scan_error) = match store.scan_changes(None) {
            Ok(c) => (c.len(), None),
            Err(err) => {
                tracing::warn!(error = %err, "pppixeld health ProjectStore scan error");
                (0, Some(err.to_string()))
            }
        };
        let env = ApiEnvelope::ok(
            "daemon.health",
            json!({
                "status": "ok",
                "gpu_ready": warm_gpu.is_some(),
                "gpu_backend": warm_gpu.map(|g| g.backend_name.as_str()),
                "gpu_error": gpu_error,
                "pending_file_changes": changed,
                "scan_error": scan_error,
            }),
        );
        write_http_json(stream, 200, &env);
        return false;
    }

    if method == "POST" && path == "/shutdown" {
        let env = ApiEnvelope::ok("daemon.shutdown", json!({ "shutting_down": true }));
        write_http_json(stream, 200, &env);
        return true;
    }

    if method == "POST" && path == "/rpc" {
        let env = match serde_json::from_slice::<RpcRequest>(&body) {
            Ok(rpc) => match scope_rpc_argv(&rpc.argv, store.root()) {
                Ok(scoped_argv) => {
                    let out = match dispatch_cli(&scoped_argv, warm_gpu) {
                        Ok(ok_env) => ok_env,
                        Err(fail) => ApiEnvelope::from_failure(&fail),
                    };
                    if let Err(err) = store.scan_changes(None) {
                        tracing::warn!(error = %err, "pppixeld post-RPC ProjectStore scan failed");
                    }
                    out
                }
                Err(fail) => ApiEnvelope::from_failure(&fail),
            },
            Err(err) => ApiEnvelope::from_failure(&CliFailure::usage(
                "daemon.rpc",
                format!("invalid RPC JSON payload: {err}"),
            )),
        };
        let status = if env.ok { 200 } else { 400 };
        write_http_json(stream, status, &env);
        return false;
    }

    let env = ApiEnvelope::from_failure(&CliFailure::usage(
        path,
        format!("unsupported route {method} {path}"),
    ));
    write_http_json(stream, 404, &env);
    false
}

fn write_http_json(stream: &mut TcpStream, status: u16, env: &ApiEnvelope) {
    let payload = serde_json::to_string(env).unwrap_or_else(|_| "{}".to_string());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// Resolves `raw_arg` strictly inside `canonical_root`, rejecting `..` escapes even when the
/// target path does not yet exist on disk, and checking symlink safety via `safe_resolve_in_project`.
fn resolve_scoped_path(raw_arg: &str, canonical_root: &Path) -> Result<PathBuf, CliFailure> {
    let raw = Path::new(raw_arg);
    let rel = if raw.is_absolute() {
        let mut normalized = PathBuf::new();
        for comp in raw.components() {
            match comp {
                std::path::Component::Prefix(p) => normalized.push(p.as_os_str()),
                std::path::Component::RootDir => normalized.push(comp.as_os_str()),
                std::path::Component::CurDir => {}
                std::path::Component::Normal(seg) => normalized.push(seg),
                std::path::Component::ParentDir => {
                    if !normalized.pop() {
                        return Err(CliFailure::from_engine(
                            "daemon.rpc",
                            &EngineError::PathTraversal {
                                path: raw.to_path_buf(),
                                root: canonical_root.to_path_buf(),
                            },
                        ));
                    }
                }
            }
        }
        let stripped = normalized.strip_prefix(canonical_root).map_err(|_| {
            CliFailure::from_engine(
                "daemon.rpc",
                &EngineError::PathTraversal {
                    path: raw.to_path_buf(),
                    root: canonical_root.to_path_buf(),
                },
            )
        })?;
        stripped.to_path_buf()
    } else {
        let mut normalized = PathBuf::new();
        for comp in raw.components() {
            match comp {
                std::path::Component::CurDir => {}
                std::path::Component::Normal(seg) => normalized.push(seg),
                std::path::Component::ParentDir => {
                    if !normalized.pop() {
                        return Err(CliFailure::from_engine(
                            "daemon.rpc",
                            &EngineError::PathTraversal {
                                path: raw.to_path_buf(),
                                root: canonical_root.to_path_buf(),
                            },
                        ));
                    }
                }
                std::path::Component::Prefix(_) | std::path::Component::RootDir => {
                    return Err(CliFailure::from_engine(
                        "daemon.rpc",
                        &EngineError::PathTraversal {
                            path: raw.to_path_buf(),
                            root: canonical_root.to_path_buf(),
                        },
                    ));
                }
            }
        }
        normalized
    };

    if rel.as_os_str().is_empty() {
        return Ok(canonical_root.to_path_buf());
    }
    pppixel_core::safe_resolve_in_project(canonical_root, &rel)
        .map_err(|e| CliFailure::from_engine("daemon.rpc", &e))
}

/// Enforces that project-scoped RPC commands stay within the daemon's `ProjectStore` root
/// (defaulting missing `<dir>` to `store.root()` and rejecting positional or flag paths outside
/// `store.root()`).
fn scope_rpc_argv(argv: &[String], project_root: &Path) -> Result<Vec<String>, CliFailure> {
    if argv.is_empty() {
        return Ok(Vec::new());
    }
    let verb = argv[0].as_str();
    if matches!(verb, "help" | "-h" | "--help" | "shaders") {
        return Ok(argv.to_vec());
    }
    if verb == "daemon" {
        return Err(CliFailure::usage(
            "daemon.rpc",
            "nested `daemon` commands are not permitted over /rpc",
        ));
    }
    let canonical_root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let mut out = argv.to_vec();
    if out.len() >= 2 {
        let mut idx = 2usize;
        let mut positional_idx = None;
        let mut path_flag_indices: Vec<usize> = Vec::new();
        while idx < out.len() {
            let arg = out[idx].clone();
            if let Some((flag, val)) = arg.split_once('=') {
                if matches!(flag, "--out" | "--file" | "--player-bin") {
                    let resolved = resolve_scoped_path(val, &canonical_root)?;
                    out[idx] = format!("{flag}={}", resolved.display());
                }
                idx += 1;
                continue;
            }
            if arg.starts_with("--") {
                if matches!(
                    arg.as_str(),
                    "--player"
                        | "--strict-stateless"
                        | "--no-prewarm"
                        | "--json"
                        | "--allow-missing-player"
                ) {
                    idx += 1;
                } else {
                    if matches!(arg.as_str(), "--out" | "--file" | "--player-bin") {
                        if idx + 1 >= out.len() {
                            return Err(CliFailure::usage(
                                "daemon.rpc",
                                format!("missing value for path flag '{arg}'"),
                            ));
                        }
                        path_flag_indices.push(idx + 1);
                    }
                    idx += 2;
                }
                continue;
            }
            if positional_idx.is_none() {
                positional_idx = Some(idx);
            }
            idx += 1;
        }
        for fidx in path_flag_indices {
            let resolved = resolve_scoped_path(&out[fidx], &canonical_root)?;
            out[fidx] = resolved.display().to_string();
        }
        if let Some(pidx) = positional_idx {
            let resolved = resolve_scoped_path(&out[pidx], &canonical_root)?;
            out[pidx] = resolved.display().to_string();
        } else {
            out.insert(2, canonical_root.display().to_string());
        }
    }
    Ok(out)
}
