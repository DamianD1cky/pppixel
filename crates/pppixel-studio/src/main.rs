use std::env;
use std::path::PathBuf;
use std::process;

use pppixel_studio::launch_studio;

fn resolve_default_project_dir() -> PathBuf {
    let mut candidates = vec![PathBuf::from("templates/arpg_harbor_slice")];
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            // Windows installed / portable layout (`<app>/templates/arpg_harbor_slice`).
            candidates.push(dir.join("templates/arpg_harbor_slice"));
            // macOS `.app` bundle layout (`Contents/MacOS/pppixel-studio` -> `Contents/Resources/templates/...`).
            candidates.push(dir.join("../Resources/templates/arpg_harbor_slice"));
            // Running directly from `target/debug` or `target/release`.
            candidates.push(dir.join("../../templates/arpg_harbor_slice"));
        }
    }
    for cand in candidates {
        if cand.join("project.json").is_file() {
            return cand;
        }
    }

    // Portable fallback when double-clicked standalone without bundled templates:
    // auto-initialize a valid starter 2.5D project in user data/temp directory.
    let fallback = env::var_os("XDG_DATA_HOME")
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(env::temp_dir)
        .join("pppixel")
        .join("starter_arpg");
    if !fallback.join("project.json").is_file() {
        let init_argv = vec![
            "project".to_string(),
            "init".to_string(),
            fallback.display().to_string(),
            "--name".to_string(),
            "PPPixel Starter ARPG".to_string(),
        ];
        if let Err(err) = pppixel_cli::agent_api::dispatch_cli(&init_argv, None) {
            tracing::warn!(error = %err.error.message, "starter project auto-init failed");
        }
    }
    fallback
}

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("PPPixel 2.5D Studio\nUsage: pppixel-studio [<project_dir>]");
        return;
    }
    let project_dir = args
        .into_iter()
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from)
        .unwrap_or_else(resolve_default_project_dir);

    if let Err(err) = launch_studio(project_dir) {
        tracing::error!(error_code = err.error_code(), error = %err, "studio exited with error");
        eprintln!("error [{}]: {err}", err.error_code());
        process::exit(1);
    }
}
