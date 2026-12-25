use std::env;
use std::path::PathBuf;
use std::process;

use pppixel_player::{resolve_default_source_path, run_player, PlayerLaunchConfig};

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "PPPixel 2.5D Desktop Player\n\
             Usage: pppixel-player [<project_dir_or_pppak>] [--seed N] [--width W] [--height H]"
        );
        return;
    }

    let mut explicit_source: Option<PathBuf> = None;
    let mut cfg = PlayerLaunchConfig::default();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--seed" => {
                let Some(raw) = args.get(idx + 1) else {
                    eprintln!("error [E_USAGE]: --seed requires a u64 argument");
                    process::exit(2);
                };
                match raw.parse::<u64>() {
                    Ok(v) => {
                        cfg.seed = v;
                        idx += 2;
                        continue;
                    }
                    Err(_) => {
                        eprintln!("error [E_USAGE]: invalid --seed '{raw}' (expected u64)");
                        process::exit(2);
                    }
                }
            }
            "--width" => {
                let Some(raw) = args.get(idx + 1) else {
                    eprintln!("error [E_USAGE]: --width requires a u32 argument");
                    process::exit(2);
                };
                match raw.parse::<u32>() {
                    Ok(v) => {
                        cfg.window_width = v.max(320);
                        idx += 2;
                        continue;
                    }
                    Err(_) => {
                        eprintln!("error [E_USAGE]: invalid --width '{raw}' (expected u32)");
                        process::exit(2);
                    }
                }
            }
            "--height" => {
                let Some(raw) = args.get(idx + 1) else {
                    eprintln!("error [E_USAGE]: --height requires a u32 argument");
                    process::exit(2);
                };
                match raw.parse::<u32>() {
                    Ok(v) => {
                        cfg.window_height = v.max(240);
                        idx += 2;
                        continue;
                    }
                    Err(_) => {
                        eprintln!("error [E_USAGE]: invalid --height '{raw}' (expected u32)");
                        process::exit(2);
                    }
                }
            }
            other if !other.starts_with('-') && explicit_source.is_none() => {
                explicit_source = Some(PathBuf::from(other));
            }
            other => {
                eprintln!("error [E_USAGE]: unexpected argument '{other}'");
                process::exit(2);
            }
        }
        idx += 1;
    }
    cfg.source_path = resolve_default_source_path(explicit_source);

    if let Err(err) = run_player(cfg) {
        tracing::error!(error_code = err.error_code(), error = %err, "pppixel-player exited with error");
        eprintln!("error [{}]: {err}", err.error_code());
        process::exit(1);
    }
}
