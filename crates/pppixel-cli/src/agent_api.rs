use std::path::{Path, PathBuf};

use pppixel_core::{
    BodyKind, Collider2D, EntityPlacement, Facing8, InputFrame, ProjectManifestV5,
    ProjectSceneEntry, SceneDocument, StyleDnaV5, TimeOfDay, WorldPos25D,
};
use pppixel_gfx::{validate_all_wgsl_shaders, DebugViewMode};
use pppixel_runtime::{ProjectSource, ProjectStore, RuntimeEngine};
use serde_json::{json, Value};

use crate::bake_cmd::{
    bake_project_sources, build_desktop_bundle, import_aseprite_into_project,
    import_tiled_into_scene,
};
use crate::daemon::run_daemon_blocking;
use crate::headless::{
    derive_multi_debug_out_path, parse_debug_modes, parse_viewport, render_capture_to_png,
    CaptureLayer, HeadlessGpu,
};
use crate::protocol::{ApiEnvelope, CliFailure};

const DEFAULT_STARTER_SCRIPT: &str = concat!(
    "local M = {}\n\n",
    "function M.on_init(world, ctx)\n",
    "    ctx:bb_set(\"initialized\", true)\n",
    "    ctx:ui_set_slot(\"title\", \"PPPixel 2.5D ARPG\")\n",
    "end\n\n",
    "function M.on_fixed_step(world, ctx, input, dt)\n",
    "    local pid = world:player_id()\n",
    "    if pid then\n",
    "        local speed = 3.2\n",
    "        ctx:set_vel(pid, input.move_x * speed, input.move_y * speed)\n",
    "    end\n",
    "end\n\n",
    "function M.on_ui_intent(world, ctx, intent)\n",
    "    if intent.kind == \"dialogue_advance\" then\n",
    "        ctx:ui_clear_dialogue()\n",
    "    end\n",
    "end\n\n",
    "return M\n",
);

/// Dispatches a parsed CLI argument list (excluding binary name and global `--json` flag).
pub fn dispatch_cli(args: &[String], warm_gpu: Option<&HeadlessGpu>) -> Result<ApiEnvelope, CliFailure> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        return Ok(ApiEnvelope::ok(
            "help",
            json!({
                "usage": "pppixel [--json] <command> [args...]",
                "commands": [
                    "project init <dir> [--name <name>]",
                    "project info <dir>",
                    "asset bake <dir>",
                    "asset import-aseprite <dir> --file <sprite.aseprite> [--key <name>]",
                    "asset import-tiled <dir> --file <map.tmj> [--scene <rel>] [--tileset <key>] [--expected-revision N]",
                    "asset inspect <dir>",
                    "scene info <dir> [--scene <rel>]",
                    "scene add-entity <dir> --name <n> --asset <k> --x <f> --y <f> [--z <f>] [--player] [--expected-revision N]",
                    "scene set-time <dir> --mode day|dusk|night [--expected-revision N]",
                    "render capture <dir> [--layer stage|ui|composite] [--viewport WxH] [--debug mode[,mode...]] [--step N] [--seed N] --out <png>",
                    "sim verify <dir> [--frames N] [--strict-stateless] [--seed N]",
                    "build desktop <dir> --out <dir> [--player-bin <path>] [--allow-missing-player]",
                    "shaders validate",
                    "daemon start --project <dir> [--port N]"
                ]
            }),
        ));
    }

    match (args[0].as_str(), args.get(1).map(String::as_str)) {
        ("project", Some("init")) => cmd_project_init(&args[2..]),
        ("project", Some("info")) => cmd_project_info(&args[2..]),
        ("asset", Some("bake")) => cmd_asset_bake(&args[2..]),
        ("asset", Some("import-aseprite")) => cmd_asset_import_aseprite(&args[2..]),
        ("asset", Some("import-tiled")) => cmd_asset_import_tiled(&args[2..]),
        ("asset", Some("inspect")) => cmd_asset_inspect(&args[2..]),
        ("scene", Some("info")) => cmd_scene_info(&args[2..]),
        ("scene", Some("add-entity")) => cmd_scene_add_entity(&args[2..]),
        ("scene", Some("set-time")) => cmd_scene_set_time(&args[2..]),
        ("render", Some("capture")) => cmd_render_capture(&args[2..], warm_gpu),
        ("sim", Some("verify")) => cmd_sim_verify(&args[2..]),
        ("build", Some("desktop")) => cmd_build_desktop(&args[2..]),
        ("shaders", Some("validate")) => cmd_shaders_validate(),
        ("daemon", Some("start")) => cmd_daemon_start(&args[2..]),
        _ => Err(CliFailure::usage(
            args.join(" "),
            format!("unknown command '{}'; run `pppixel --help`", args.join(" ")),
        )),
    }
}

fn cmd_project_init(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("project init", "missing <dir>"))?;
    let name = flag_value(args, "--name")
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(dir)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("pppixel_arpg")
                .to_string()
        });
    let root = PathBuf::from(dir);
    std::fs::create_dir_all(&root).map_err(|source| {
        CliFailure::from_engine(
            "project init",
            &pppixel_core::EngineError::Io {
                path: root.clone(),
                source,
            },
        )
    })?;
    let mut store =
        ProjectStore::open(&root).map_err(|e| CliFailure::from_engine("project init", &e))?;

    let mut proj = ProjectManifestV5::new(&name, "main");
    proj.scenes.push(ProjectSceneEntry {
        name: "main".to_string(),
        scene_file: "scenes/main.scene.json".to_string(),
        script_file: "scripts/main.luau".to_string(),
    });
    store
        .save_project(&mut proj, None)
        .map_err(|e| CliFailure::from_engine("project init", &e))?;

    let style_json = serde_json::to_string_pretty(&StyleDnaV5::default())
        .map_err(|e| CliFailure::from_engine("project init", &e.into()))?;
    store
        .atomic_write_bytes("style.dna.json", style_json.as_bytes())
        .map_err(|e| CliFailure::from_engine("project init", &e))?;

    let mut scene = SceneDocument::default();
    scene.metadata.name = "main".to_string();
    let rev = store
        .save_scene("scenes/main.scene.json", &mut scene, None)
        .map_err(|e| CliFailure::from_engine("project init", &e))?;
    store
        .atomic_write_bytes("scripts/main.luau", DEFAULT_STARTER_SCRIPT.as_bytes())
        .map_err(|e| CliFailure::from_engine("project init", &e))?;
    std::fs::create_dir_all(root.join("assets/sources")).map_err(|source| {
        CliFailure::from_engine(
            "project init",
            &pppixel_core::EngineError::Io {
                path: root.join("assets/sources"),
                source,
            },
        )
    })?;

    Ok(ApiEnvelope::ok(
        "project init",
        json!({
            "project_dir": root.display().to_string(),
            "project_name": name,
            "schema_version": scene.schema_version,
            "scene_revision": rev,
        }),
    ))
}

fn cmd_project_info(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("project info", "missing <dir>"))?;
    let mut store =
        ProjectStore::open(dir).map_err(|e| CliFailure::from_engine("project info", &e))?;
    let proj = store
        .load_project()
        .map_err(|e| CliFailure::from_engine("project info", &e))?;
    Ok(ApiEnvelope::ok(
        "project info",
        serde_json::to_value(&proj).unwrap_or(Value::Null),
    ))
}

fn cmd_asset_bake(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("asset bake", "missing <dir>"))?;
    let report = bake_project_sources(Path::new(dir))
        .map_err(|e| CliFailure::from_engine("asset bake", &e))?;
    Ok(ApiEnvelope::ok(
        "asset bake",
        serde_json::to_value(&report).unwrap_or(Value::Null),
    ))
}

fn cmd_asset_import_tiled(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("asset import-tiled", "missing <dir>"))?;
    let file = flag_value(args, "--file")
        .ok_or_else(|| CliFailure::usage("asset import-tiled", "missing --file <map.tmj>"))?;
    let scene_rel = flag_value(args, "--scene");
    let tileset = flag_value(args, "--tileset");
    let expected_rev = parse_optional_u64(args, "--expected-revision", "asset import-tiled")?;
    let (scene_file, new_rev, chunk_count) =
        import_tiled_into_scene(Path::new(dir), Path::new(file), scene_rel, tileset, expected_rev)
            .map_err(|e| CliFailure::from_engine("asset import-tiled", &e))?;
    Ok(ApiEnvelope::ok(
        "asset import-tiled",
        json!({
            "scene_file": scene_file,
            "revision": new_rev,
            "chunks": chunk_count,
        }),
    ))
}

fn cmd_asset_import_aseprite(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("asset import-aseprite", "missing <dir>"))?;
    let file = flag_value(args, "--file").ok_or_else(|| {
        CliFailure::usage("asset import-aseprite", "missing --file <sprite.aseprite>")
    })?;
    let key_override = flag_value(args, "--key");
    let (asset_key, report) =
        import_aseprite_into_project(Path::new(dir), Path::new(file), key_override)
            .map_err(|e| CliFailure::from_engine("asset import-aseprite", &e))?;
    Ok(ApiEnvelope::ok(
        "asset import-aseprite",
        json!({
            "asset_key": asset_key,
            "bake_report": report,
        }),
    ))
}

fn cmd_asset_inspect(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("asset inspect", "missing <dir>"))?;
    let mut store =
        ProjectStore::open(dir).map_err(|e| CliFailure::from_engine("asset inspect", &e))?;
    let bundle = store
        .load_baked_bundle()
        .map_err(|e| CliFailure::from_engine("asset inspect", &e))?;
    let keys: Vec<&str> = bundle.registry.by_key.keys().map(String::as_str).collect();
    Ok(ApiEnvelope::ok(
        "asset inspect",
        json!({
            "asset_count": keys.len(),
            "asset_keys": keys,
            "atlas_pages": bundle.pages.len(),
            "swatch_slots": bundle.registry.swatch_table.len(),
            "anim_sets": bundle.anim_sets.keys().collect::<Vec<_>>(),
        }),
    ))
}

fn cmd_scene_info(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("scene info", "missing <dir>"))?;
    let mut store =
        ProjectStore::open(dir).map_err(|e| CliFailure::from_engine("scene info", &e))?;
    let scene_rel = resolve_scene_rel(&mut store, flag_value(args, "--scene"), "scene info")?;
    let doc = store
        .load_scene(&scene_rel)
        .map_err(|e| CliFailure::from_engine("scene info", &e))?;
    Ok(ApiEnvelope::ok(
        "scene info",
        json!({
            "scene_file": scene_rel,
            "name": doc.metadata.name,
            "schema_version": doc.schema_version,
            "revision": doc.metadata.revision,
            "placements": doc.placements.len(),
            "lights": doc.lights.len(),
            "water_zones": doc.water_zones.len(),
            "tile_chunks": doc.tilemap.chunks.len(),
            "time_of_day": doc.style_dna.time_of_day,
        }),
    ))
}

fn cmd_scene_add_entity(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("scene add-entity", "missing <dir>"))?;
    let name = flag_value(args, "--name")
        .ok_or_else(|| CliFailure::usage("scene add-entity", "missing --name"))?;
    let asset = flag_value(args, "--asset")
        .ok_or_else(|| CliFailure::usage("scene add-entity", "missing --asset"))?;
    let x = parse_required_f32(args, "--x", "scene add-entity")?;
    let y = parse_required_f32(args, "--y", "scene add-entity")?;
    let z = parse_optional_f32(args, "--z", "scene add-entity")?.unwrap_or(0.0);
    let is_player = has_flag(args, "--player");
    let expected_rev = parse_optional_u64(args, "--expected-revision", "scene add-entity")?;

    let mut store =
        ProjectStore::open(dir).map_err(|e| CliFailure::from_engine("scene add-entity", &e))?;
    let scene_rel = resolve_scene_rel(&mut store, flag_value(args, "--scene"), "scene add-entity")?;
    let mut doc = store
        .load_scene(&scene_rel)
        .map_err(|e| CliFailure::from_engine("scene add-entity", &e))?;
    let next_id = doc.placements.keys().next_back().copied().unwrap_or(0) + 1;
    doc.placements.insert(
        next_id,
        EntityPlacement {
            name: name.to_string(),
            asset_key: asset.to_string(),
            anim_set_key: None,
            pos: WorldPos25D::new(x, y, z),
            facing: Facing8::South,
            body_kind: if is_player {
                BodyKind::Dynamic
            } else {
                BodyKind::Static
            },
            collider: Collider2D::Circle { radius: 0.45 },
            tags: if is_player {
                vec!["player".to_string()]
            } else {
                Vec::new()
            },
            is_player,
        },
    );
    let rev = store
        .save_scene(&scene_rel, &mut doc, expected_rev)
        .map_err(|e| CliFailure::from_engine("scene add-entity", &e))?;
    Ok(ApiEnvelope::ok(
        "scene add-entity",
        json!({
            "scene_file": scene_rel,
            "stable_id": next_id,
            "revision": rev,
        }),
    ))
}

fn cmd_scene_set_time(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("scene set-time", "missing <dir>"))?;
    let mode_raw = flag_value(args, "--mode")
        .ok_or_else(|| CliFailure::usage("scene set-time", "missing --mode day|dusk|night"))?;
    let mode = match mode_raw.to_ascii_lowercase().as_str() {
        "day" => TimeOfDay::Day,
        "dusk" => TimeOfDay::Dusk,
        "night" => TimeOfDay::Night,
        _ => {
            return Err(CliFailure::usage(
                "scene set-time",
                format!("invalid --mode '{mode_raw}'"),
            ))
        }
    };
    let expected_rev = parse_optional_u64(args, "--expected-revision", "scene set-time")?;
    let mut store =
        ProjectStore::open(dir).map_err(|e| CliFailure::from_engine("scene set-time", &e))?;
    let scene_rel = resolve_scene_rel(&mut store, flag_value(args, "--scene"), "scene set-time")?;
    let mut doc = store
        .load_scene(&scene_rel)
        .map_err(|e| CliFailure::from_engine("scene set-time", &e))?;
    doc.style_dna.time_of_day = mode;
    let rev = store
        .save_scene(&scene_rel, &mut doc, expected_rev)
        .map_err(|e| CliFailure::from_engine("scene set-time", &e))?;
    Ok(ApiEnvelope::ok(
        "scene set-time",
        json!({
            "scene_file": scene_rel,
            "time_of_day": mode,
            "revision": rev,
        }),
    ))
}

fn cmd_render_capture(
    args: &[String],
    warm_gpu: Option<&HeadlessGpu>,
) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("render capture", "missing <dir>"))?;
    let out_raw = flag_value(args, "--out")
        .ok_or_else(|| CliFailure::usage("render capture", "missing --out <png>"))?;
    let layer = match flag_value(args, "--layer") {
        Some(l) => CaptureLayer::parse(l)?,
        None => CaptureLayer::Composite,
    };
    let viewport = match flag_value(args, "--viewport") {
        Some(v) => parse_viewport(v)?,
        None => [1280, 720],
    };
    let debug_modes = match flag_value(args, "--debug") {
        Some(d) => parse_debug_modes(d)?,
        None => vec![DebugViewMode::Final],
    };
    let steps = parse_optional_u32(args, "--step", "render capture")?.unwrap_or(2);
    let seed = parse_optional_u64(args, "--seed", "render capture")?.unwrap_or(42);

    let src = ProjectSource::Directory(PathBuf::from(dir));
    let mut engine = RuntimeEngine::load_from_source(&src, seed)
        .map_err(|e| CliFailure::from_engine("render capture", &e))?;
    let mut last_script_us = 0u64;
    for _ in 0..steps {
        let rep = engine
            .step_fixed(&InputFrame::default())
            .map_err(|e| CliFailure::from_engine("render capture", &e))?;
        last_script_us = rep.script_elapsed_us;
    }

    let owned_gpu;
    let gpu = match warm_gpu {
        Some(g) => g,
        None => {
            owned_gpu = HeadlessGpu::initialize()?;
            &owned_gpu
        }
    };
    if debug_modes.len() == 1 {
        let summary = render_capture_to_png(
            gpu,
            &mut engine,
            layer,
            viewport,
            debug_modes[0],
            last_script_us,
            Path::new(out_raw),
        )?;
        return Ok(ApiEnvelope::ok(
            "render capture",
            serde_json::to_value(&summary).unwrap_or(Value::Null),
        ));
    }
    let mut captures = Vec::with_capacity(debug_modes.len());
    for mode in debug_modes {
        let path = derive_multi_debug_out_path(Path::new(out_raw), mode);
        let summary = render_capture_to_png(
            gpu,
            &mut engine,
            layer,
            viewport,
            mode,
            last_script_us,
            &path,
        )?;
        captures.push(summary);
    }
    Ok(ApiEnvelope::ok(
        "render capture",
        json!({
            "captures": captures,
        }),
    ))
}

fn cmd_sim_verify(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("sim verify", "missing <dir>"))?;
    let frames = parse_optional_u32(args, "--frames", "sim verify")?.unwrap_or(120);
    let seed = parse_optional_u64(args, "--seed", "sim verify")?.unwrap_or(42);
    let strict_stateless = has_flag(args, "--strict-stateless");
    let src = ProjectSource::Directory(PathBuf::from(dir));
    let report = RuntimeEngine::verify_simulation(&src, frames, strict_stateless, seed)
        .map_err(|e| CliFailure::from_engine("sim verify", &e))?;
    Ok(ApiEnvelope::ok(
        "sim verify",
        serde_json::to_value(&report).unwrap_or(Value::Null),
    ))
}

fn cmd_build_desktop(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = first_positional(args)
        .ok_or_else(|| CliFailure::usage("build desktop", "missing <dir>"))?;
    let out = flag_value(args, "--out")
        .ok_or_else(|| CliFailure::usage("build desktop", "missing --out <dir>"))?;
    let player_bin = flag_value(args, "--player-bin").map(Path::new);
    let allow_missing_player = has_flag(args, "--allow-missing-player");
    let report = build_desktop_bundle(
        Path::new(dir),
        Path::new(out),
        player_bin,
        allow_missing_player,
    )
    .map_err(|e| CliFailure::from_engine("build desktop", &e))?;
    Ok(ApiEnvelope::ok(
        "build desktop",
        serde_json::to_value(&report).unwrap_or(Value::Null),
    ))
}

fn cmd_shaders_validate() -> Result<ApiEnvelope, CliFailure> {
    validate_all_wgsl_shaders().map_err(|e| CliFailure::from_engine("shaders validate", &e))?;
    Ok(ApiEnvelope::ok(
        "shaders validate",
        json!({ "validated": true }),
    ))
}

fn cmd_daemon_start(args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let dir = flag_value(args, "--project")
        .or_else(|| first_positional(args))
        .unwrap_or(".");
    let port = parse_optional_u16(args, "--port", "daemon start")?.unwrap_or(0);
    let prewarm = !has_flag(args, "--no-prewarm");
    run_daemon_blocking(Path::new(dir), port, prewarm)?;
    Ok(ApiEnvelope::ok("daemon start", json!({ "stopped": true })))
}

fn resolve_scene_rel(
    store: &mut ProjectStore,
    override_rel: Option<&str>,
    cmd: &str,
) -> Result<String, CliFailure> {
    if let Some(rel) = override_rel {
        return Ok(rel.to_string());
    }
    let proj = store
        .load_project()
        .map_err(|e| CliFailure::from_engine(cmd, &e))?;
    proj.scenes
        .iter()
        .find(|s| s.name == proj.active_scene_name)
        .or_else(|| proj.scenes.first())
        .map(|s| s.scene_file.clone())
        .ok_or_else(|| CliFailure::usage(cmd, "project.json has no scenes"))
}

fn first_positional(args: &[String]) -> Option<&str> {
    let mut idx = 0;
    while idx < args.len() {
        let a = args[idx].as_str();
        if a.starts_with("--") {
            if matches!(
                a,
                "--player"
                    | "--strict-stateless"
                    | "--no-prewarm"
                    | "--json"
                    | "--allow-missing-player"
            ) {
                idx += 1;
            } else {
                idx += 2;
            }
            continue;
        }
        return Some(a);
    }
    None
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn parse_optional_u64(args: &[String], flag: &str, cmd: &str) -> Result<Option<u64>, CliFailure> {
    match flag_value(args, flag) {
        Some(v) => v
            .parse::<u64>()
            .map(Some)
            .map_err(|_| CliFailure::usage(cmd, format!("invalid u64 for {flag}: '{v}'"))),
        None => Ok(None),
    }
}

fn parse_optional_u32(args: &[String], flag: &str, cmd: &str) -> Result<Option<u32>, CliFailure> {
    match flag_value(args, flag) {
        Some(v) => v
            .parse::<u32>()
            .map(Some)
            .map_err(|_| CliFailure::usage(cmd, format!("invalid u32 for {flag}: '{v}'"))),
        None => Ok(None),
    }
}

fn parse_optional_u16(args: &[String], flag: &str, cmd: &str) -> Result<Option<u16>, CliFailure> {
    match flag_value(args, flag) {
        Some(v) => v
            .parse::<u16>()
            .map(Some)
            .map_err(|_| CliFailure::usage(cmd, format!("invalid u16 for {flag}: '{v}'"))),
        None => Ok(None),
    }
}

fn parse_optional_f32(args: &[String], flag: &str, cmd: &str) -> Result<Option<f32>, CliFailure> {
    match flag_value(args, flag) {
        Some(v) => v
            .parse::<f32>()
            .map(Some)
            .map_err(|_| CliFailure::usage(cmd, format!("invalid f32 for {flag}: '{v}'"))),
        None => Ok(None),
    }
}

fn parse_required_f32(args: &[String], flag: &str, cmd: &str) -> Result<f32, CliFailure> {
    let raw = flag_value(args, flag)
        .ok_or_else(|| CliFailure::usage(cmd, format!("missing {flag}")))?;
    raw.parse::<f32>()
        .map_err(|_| CliFailure::usage(cmd, format!("invalid f32 for {flag}: '{raw}'")))
}
