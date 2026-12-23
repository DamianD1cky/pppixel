use std::env;
use std::fs;
use std::path::Path;
use std::process;

use pppixel_core::World;
use pppixel_player::{pack_project_dir, unpack_archive_to_dir, window::run_native_player};

fn print_usage() {
    eprintln!(
        "PPPixel Native Player & Project Packager v3.0\n\
         Usage:\n\
           pppixel-player play <scene.json | bundle.pppak> [--scene <name>]\n\
           pppixel-player pack <project-dir> --out <bundle.pppak>\n\
           pppixel-player unpack <bundle.pppak> --out <dir>\n\
           pppixel-player template <arpg|tactics|platformer|night_raid> --out <scene.json>"
    );
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return Err("Missing subcommand".to_string());
    }

    match args[0].as_str() {
        "play" => {
            let source_path = args
                .get(1)
                .ok_or("Missing <scene.json | bundle.pppak>")?;
            let scene_override = args
                .iter()
                .position(|a| a == "--scene")
                .and_then(|pos| args.get(pos + 1))
                .map(String::as_str);
            run_native_player(Path::new(source_path), scene_override)
        }
        "check" => {
            Err("Subcommand `check` has migrated to `pppixel sim verify` (pppixel-cli).".to_string())
        }
        "pack" => {
            let dir = args.get(1).ok_or("Missing <project-dir>")?;
            let out_pos = args
                .iter()
                .position(|a| a == "--out")
                .ok_or("Missing --out <bundle.pppak>")?;
            let out_path = args.get(out_pos + 1).ok_or("Missing output file path")?;
            let bytes = pack_project_dir(Path::new(dir))?;
            fs::write(out_path, &bytes)
                .map_err(|e| format!("Failed to write {out_path}: {e}"))?;
            println!("Packed {} bytes -> {}", bytes.len(), out_path);
            Ok(())
        }
        "unpack" => {
            let pak = args.get(1).ok_or("Missing <bundle.pppak>")?;
            let out_pos = args
                .iter()
                .position(|a| a == "--out")
                .ok_or("Missing --out <dir>")?;
            let out_dir = args.get(out_pos + 1).ok_or("Missing output dir")?;
            let bytes = fs::read(pak).map_err(|e| format!("Failed to read {pak}: {e}"))?;
            let manifest = unpack_archive_to_dir(&bytes, Path::new(out_dir))?;
            println!(
                "Unpacked project '{}' ({} scenes) -> {}",
                manifest.project_name,
                manifest.scenes.len(),
                out_dir
            );
            Ok(())
        }
        "template" => {
            let name = args.get(1).ok_or("Missing template name")?;
            let out_pos = args
                .iter()
                .position(|a| a == "--out")
                .ok_or("Missing --out <scene.json>")?;
            let out_path = args.get(out_pos + 1).ok_or("Missing output file path")?;
            let world = World::from_template(name);
            let json = world.to_persistent_json().map_err(|e| e.to_string())?;
            fs::write(out_path, json).map_err(|e| format!("Failed to write {out_path}: {e}"))?;
            println!("Exported template '{}' (Schema v{}) -> {}", name, world.schema_version, out_path);
            Ok(())
        }
        other => {
            print_usage();
            Err(format!("Unknown subcommand: {other}"))
        }
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err}");
        process::exit(1);
    }
}
