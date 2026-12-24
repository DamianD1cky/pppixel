#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::env;
use std::path::PathBuf;
use std::process;

use pppixel_studio::run_studio_window;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!(
            "PPPixel Studio v3 — Native egui + wgpu Director Console\n\
             Usage:\n\
               pppixel-studio [<project-dir | scene.json | bundle.pppak>] [--scene <name>]"
        );
        process::exit(0);
    }

    let mut source_path: Option<PathBuf> = None;
    let mut scene_override: Option<String> = None;
    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--scene" => {
                if let Some(val) = args.get(idx + 1) {
                    scene_override = Some(val.clone());
                    idx += 2;
                    continue;
                }
            }
            other => {
                if !other.starts_with('-') && source_path.is_none() {
                    source_path = Some(PathBuf::from(other));
                }
            }
        }
        idx += 1;
    }

    if let Err(err) = run_studio_window(source_path, scene_override) {
        eprintln!("PPPixel Studio error: {err}");
        process::exit(1);
    }
}
