use std::env;
use std::path::PathBuf;
use std::process;

use pppixel_cli::daemon::run_daemon_blocking;
use pppixel_cli::protocol::ApiEnvelope;

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!(
            "PPPixel V5 Local Creation Daemon (pppixeld)\n\
             Usage: pppixeld [--project <dir>] [--port <u16>] [--no-prewarm]"
        );
        process::exit(0);
    }

    let project_root = args
        .iter()
        .position(|a| a == "--project" || a == "-p")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let port = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let prewarm = !args.iter().any(|a| a == "--no-prewarm");

    if let Err(failure) = run_daemon_blocking(&project_root, port, prewarm) {
        let env = ApiEnvelope::from_failure(&failure);
        eprintln!("{}", serde_json::to_string_pretty(&env).unwrap_or_default());
        process::exit(failure.exit_code);
    }
}
