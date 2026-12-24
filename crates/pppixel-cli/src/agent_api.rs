use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use pppixel_core::physics::resolve_entity_world_transform;
use pppixel_core::{
    CameraMode, ColliderLayer, DebugView, PointLight, ProjectManifest, ProjectSceneEntry,
    ScriptCommand, StyleDna, TileMap, VoxMeta, World,
};
use pppixel_player::{
    load_world_from_source, pack_project_dir, verify_and_simulate_scene_with_script,
};
use pppixel_script::{ScriptConfig, DEFAULT_PLAYABLE_SCRIPT};
use serde_json::json;

use crate::headless::{CaptureMode, CaptureOptions, HeadlessRenderer};
use crate::protocol::{
    atomic_write_bytes, commit_project_manifest, read_project_manifest, safe_resolve_in_project,
    ApiEnvelope, CliFailure, EXIT_OK,
};
use crate::vox_api::{
    cmd_vox_assemble, cmd_vox_build, cmd_vox_from_views, cmd_vox_inspect, cmd_vox_project,
    load_project_style, load_vox_in_project,
};

pub type SceneWorldCache = HashMap<
    PathBuf,
    (
        Option<SystemTime>,
        Option<SystemTime>,
        Option<SystemTime>,
        World,
        Option<String>,
    ),
>;

pub struct ExecutionContext<'a> {
    pub project_root: PathBuf,
    pub renderer: &'a mut Option<HeadlessRenderer>,
    pub scene_cache: &'a mut SceneWorldCache,
}

fn get_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .map(String::as_str)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn parse_f32_flag(args: &[String], flag: &str) -> Result<Option<f32>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val
            .parse::<f32>()
            .map(Some)
            .map_err(|e| CliFailure::schema_error(format!("Invalid {flag} '{val}': {e}"), "Pass a valid float number.")),
        None => Ok(None),
    }
}

fn parse_u32_flag(args: &[String], flag: &str) -> Result<Option<u32>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val
            .parse::<u32>()
            .map(Some)
            .map_err(|e| CliFailure::schema_error(format!("Invalid {flag} '{val}': {e}"), "Pass a valid unsigned integer.")),
        None => Ok(None),
    }
}

fn parse_u64_flag(args: &[String], flag: &str) -> Result<Option<u64>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val
            .parse::<u64>()
            .map(Some)
            .map_err(|e| CliFailure::schema_error(format!("Invalid {flag} '{val}': {e}"), "Pass a valid unsigned 64-bit integer.")),
        None => Ok(None),
    }
}

fn parse_bool_flag(args: &[String], flag: &str) -> Result<Option<bool>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => match val.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(Some(true)),
            "false" | "0" | "no" | "off" => Ok(Some(false)),
            other => Err(CliFailure::schema_error(
                format!("Invalid boolean for {flag}: '{other}'"),
                "Use true or false.",
            )),
        },
        None => Ok(None),
    }
}

fn style_preset_by_name(preset: &str) -> Result<StyleDna, CliFailure> {
    match preset.trim().to_ascii_lowercase().as_str() {
        "cozy-pastel" | "cozy_pastel" | "default" => Ok(StyleDna::default()),
        "neon-noir" | "neon_noir" => Ok(StyleDna::preset_neon_noir()),
        "dungeon-ember" | "dungeon_ember" => Ok(StyleDna::preset_dungeon_ember()),
        other => Err(CliFailure::schema_error(
            format!("Unknown style preset '{other}'"),
            "Use one of: cozy-pastel, neon-noir, dungeon-ember.",
        )),
    }
}

fn parse_debug_view(s: &str) -> Result<DebugView, CliFailure> {
    match s.trim().to_ascii_lowercase().as_str() {
        "lit" => Ok(DebugView::Lit),
        "normals" => Ok(DebugView::Normals),
        "depth" => Ok(DebugView::Depth),
        "albedo" => Ok(DebugView::Albedo),
        "wetness" => Ok(DebugView::Wetness),
        other => Err(CliFailure::schema_error(
            format!("Unknown debug view '{other}'"),
            "Use one of: lit, normals, depth, albedo, wetness.",
        )),
    }
}

fn resolve_scene_entry<'a>(
    manifest: &'a ProjectManifest,
    scene_opt: Option<&str>,
) -> Result<&'a ProjectSceneEntry, CliFailure> {
    let name = scene_opt.unwrap_or(&manifest.active_scene_name);
    manifest
        .scenes
        .iter()
        .find(|s| s.name == name)
        .or_else(|| manifest.scenes.first())
        .ok_or_else(|| {
            CliFailure::schema_error(
                format!("Scene '{name}' not found in project.pppixel.json"),
                "Check manifest.scenes or create a scene with `pppixel scene create <name>`.",
            )
            .with_revision(manifest.revision)
        })
}

/// Dispatches `<domain> <verb> ...` commands and returns `(exit_code, ApiEnvelope)`.
pub fn dispatch_command(ctx: &mut ExecutionContext<'_>, args: &[String]) -> (i32, ApiEnvelope) {
    match dispatch_inner(ctx, args) {
        Ok(env) => (EXIT_OK, env),
        Err(failure) => (failure.exit_code, ApiEnvelope::from_failure(&failure)),
    }
}

fn dispatch_inner(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    if args.is_empty() {
        return Err(CliFailure::schema_error(
            "Expected `<domain> <verb>` command.",
            "Examples: `project init`, `style validate`, `scene place`, `render capture`, `sim verify`, `build pack`.",
        ));
    }
    let domain = args[0].as_str();
    if domain == "play" {
        return cmd_play(ctx, &args[1..]);
    }
    if args.len() < 2 {
        return Err(CliFailure::schema_error(
            format!("Missing verb for domain `{domain}`"),
            "Examples: `project init`, `style validate`, `scene place`, `render capture`, `sim verify`, `build pack`.",
        ));
    }
    let verb = args[1].as_str();
    let rest = &args[2..];

    match (domain, verb) {
        ("project", "init") => cmd_project_init(ctx, rest),
        ("style", "init") => cmd_style_init(ctx, rest),
        ("style", "validate") => cmd_style_validate(ctx, rest),
        ("scene", "create") => cmd_scene_create(ctx, rest),
        ("scene", "place") => cmd_scene_place(ctx, rest),
        ("scene", "transform") => cmd_scene_transform(ctx, rest),
        ("scene", "lighting") => cmd_scene_lighting(ctx, rest),
        ("scene", "wind") => cmd_scene_wind(ctx, rest),
        ("scene", "validate") => cmd_scene_validate(ctx, rest),
        ("render", "capture") => cmd_render_capture(ctx, rest),
        ("sim", "verify") => cmd_sim_verify(ctx, rest),
        ("build", "pack") => cmd_build_pack(ctx, rest),
        ("build", "native") => cmd_build_native(ctx, rest),
        ("vox", "build") => cmd_vox_build(ctx, rest),
        ("vox", "project") => cmd_vox_project(ctx, rest),
        ("vox", "from-views") => cmd_vox_from_views(ctx, rest),
        ("vox", "assemble") => cmd_vox_assemble(ctx, rest),
        ("vox", "inspect") => cmd_vox_inspect(ctx, rest),
        _ => Err(CliFailure::schema_error(
            format!("Unknown command `{domain} {verb}`"),
            "Supported domains: project, style, scene, vox, render, sim, build, play, daemon.",
        )),
    }
}

fn cmd_project_init(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let target_dir = get_flag(args, "--dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.project_root.clone());
    fs::create_dir_all(&target_dir).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to create project dir '{}': {e}", target_dir.display()),
            "Verify path permissions.",
        )
    })?;
    ctx.project_root = fs::canonicalize(&target_dir).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to canonicalize '{}': {e}", target_dir.display()),
            "Verify directory exists.",
        )
    })?;

    let name = get_flag(args, "--name").unwrap_or("PPPixelProject");
    let template = get_flag(args, "--template").unwrap_or("arpg");
    let style_name = get_flag(args, "--style").unwrap_or("cozy-pastel");
    let style = style_preset_by_name(style_name)?;
    style
        .validate()
        .map_err(|errs| CliFailure::schema_error(errs.join("; "), "Fix style preset."))?;

    for sub in ["scenes", "scripts", "assets/vox", "shaders", "captures"] {
        fs::create_dir_all(ctx.project_root.join(sub)).map_err(|e| {
            CliFailure::asset_error(format!("Failed to create {sub}: {e}"), "Check permissions.")
        })?;
    }

    let mut world = World::from_template(template);
    world.style = style.clone();
    let scene_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize initial scene."))?;

    let style_path = safe_resolve_in_project(&ctx.project_root, Path::new("style.dna.json"))?;
    let scene_path =
        safe_resolve_in_project(&ctx.project_root, Path::new("scenes/main.scene.json"))?;
    let script_path = safe_resolve_in_project(&ctx.project_root, Path::new("scripts/main.luau"))?;
    let manifest_path =
        safe_resolve_in_project(&ctx.project_root, Path::new("project.pppixel.json"))?;

    let style_bytes = serde_json::to_vec_pretty(&style)
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Style serialization failed."))?;
    atomic_write_bytes(&style_path, &style_bytes)?;
    atomic_write_bytes(&scene_path, scene_json.as_bytes())?;
    atomic_write_bytes(&script_path, DEFAULT_PLAYABLE_SCRIPT.as_bytes())?;

    let mut manifest = ProjectManifest::new(name, "Main");
    manifest.scenes.push(ProjectSceneEntry {
        name: "Main".to_string(),
        scene_file: "scenes/main.scene.json".to_string(),
        script_file: "scripts/main.luau".to_string(),
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Manifest serialization failed."))?;
    atomic_write_bytes(&manifest_path, &manifest_bytes)?;

    Ok(ApiEnvelope::ok(
        manifest.revision,
        "cpu",
        json!({
            "project_root": ctx.project_root.display().to_string(),
            "project_name": manifest.project_name,
            "style_preset": style.name,
            "active_scene": manifest.active_scene_name,
            "scene_file": "scenes/main.scene.json",
            "script_file": "scripts/main.luau"
        }),
    ))
}

fn cmd_style_init(ctx: &mut ExecutionContext<'_>, args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let preset = get_flag(args, "--preset").unwrap_or("cozy-pastel");
    let style = style_preset_by_name(preset)?;
    style
        .validate()
        .map_err(|errs| CliFailure::schema_error(errs.join("; "), "Fix style preset."))?;
    let style_rel = if manifest.style_dna.trim().is_empty() {
        "style.dna.json".to_string()
    } else {
        manifest.style_dna.clone()
    };
    let style_path = safe_resolve_in_project(&ctx.project_root, Path::new(&style_rel))?;
    let bytes = serde_json::to_vec_pretty(&style)
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Style serialization failed."))?;
    atomic_write_bytes(&style_path, &bytes)?;
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        new_rev,
        "cpu",
        json!({
            "style_file": style_rel,
            "preset": style.name,
            "vox_per_meter": style.scale.vox_per_meter,
            "ramp_count": style.palette.ramps.len()
        }),
    ))
}

fn cmd_style_validate(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root).ok();
    let rev = manifest.as_ref().map(|m| m.revision).unwrap_or(0);
    let rel = get_flag(args, "--file")
        .or_else(|| manifest.as_ref().map(|m| m.style_dna.as_str()))
        .unwrap_or("style.dna.json");
    let style_path = safe_resolve_in_project(&ctx.project_root, Path::new(rel))?;
    let raw = fs::read_to_string(&style_path).map_err(|e| {
        CliFailure::schema_error(
            format!("Failed to read style file '{}': {e}", style_path.display()),
            "Run `pppixel style init` first.",
        )
        .with_revision(rev)
    })?;
    let style: StyleDna = serde_json::from_str(&raw).map_err(|e| {
        CliFailure::schema_error(
            format!("Invalid style DNA JSON: {e}"),
            "Check JSON fields against StyleDna schema.",
        )
        .with_revision(rev)
    })?;
    if let Err(errs) = style.validate() {
        return Err(CliFailure::schema_error(
            format!("Style DNA validation failed: {}", errs.join("; ")),
            "Adjust invalid StyleDna fields.",
        )
        .with_revision(rev));
    }
    let lut = style.palette.build_shading_lut().map_err(|e| {
        CliFailure::schema_error(e, "Fix palette ramps in style.dna.json.").with_revision(rev)
    })?;
    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "valid": true,
            "name": style.name,
            "vox_per_meter": style.scale.vox_per_meter,
            "virtual_resolution": style.camera.virtual_resolution,
            "lut_width": lut.width,
            "lut_ramps": lut.height
        }),
    ))
}

fn cmd_scene_create(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let scene_name = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .ok_or_else(|| {
            CliFailure::schema_error("Missing <name> for `scene create`", "Usage: pppixel scene create <name> [--template arpg]")
        })?;
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let template = get_flag(args, "--template").unwrap_or("arpg");
    let slug: String = scene_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    let scene_rel = format!("scenes/{slug}.scene.json");
    let script_rel = get_flag(args, "--script")
        .map(str::to_string)
        .unwrap_or_else(|| format!("scripts/{slug}.luau"));

    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_rel))?;
    let script_path = safe_resolve_in_project(&ctx.project_root, Path::new(&script_rel))?;

    let mut world = World::from_template(template);
    if let Ok(style_path) = safe_resolve_in_project(&ctx.project_root, Path::new(&manifest.style_dna)) {
        if let Ok(raw) = fs::read_to_string(&style_path) {
            if let Ok(style) = serde_json::from_str::<StyleDna>(&raw) {
                if style.validate().is_ok() {
                    world.style = style;
                }
            }
        }
    }
    let scene_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize scene."))?;
    atomic_write_bytes(&scene_path, scene_json.as_bytes())?;
    if !script_path.exists() {
        atomic_write_bytes(&script_path, DEFAULT_PLAYABLE_SCRIPT.as_bytes())?;
    }

    if let Some(existing) = manifest.scenes.iter_mut().find(|s| s.name == *scene_name) {
        existing.scene_file = scene_rel.clone();
        existing.script_file = script_rel.clone();
    } else {
        manifest.scenes.push(ProjectSceneEntry {
            name: scene_name.clone(),
            scene_file: scene_rel.clone(),
            script_file: script_rel.clone(),
        });
    }
    if has_flag(args, "--activate") {
        manifest.active_scene_name = scene_name.clone();
    }
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        new_rev,
        "cpu",
        json!({
            "scene_name": scene_name,
            "scene_file": scene_rel,
            "script_file": script_rel,
            "entity_count": world.entities.len()
        }),
    ))
}

fn cmd_scene_place(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let entity_name = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .ok_or_else(|| {
            CliFailure::schema_error(
                "Missing <entity-name> for `scene place`",
                "Usage: pppixel scene place <name> [--x 4.0 --z 5.0 --prefab crate]",
            )
        })?;
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?.clone();
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let raw = fs::read_to_string(&scene_path).map_err(|e| {
        CliFailure::schema_error(format!("Failed to read scene: {e}"), "Check scene_file in manifest.")
    })?;
    let mut world = World::migrate_from_json(&raw)
        .map_err(|e| CliFailure::schema_error(e, "Fix scene JSON."))?;

    let x = parse_f32_flag(args, "--x")?.unwrap_or(4.0);
    let y = parse_f32_flag(args, "--y")?;
    let z = parse_f32_flag(args, "--z")?.unwrap_or(4.0);
    let yaw = parse_f32_flag(args, "--yaw")?.unwrap_or(0.0);
    let scale = parse_f32_flag(args, "--scale")?.unwrap_or(1.0).max(0.05);
    let prefab = get_flag(args, "--prefab").unwrap_or("crate").to_string();
    let tag = get_flag(args, "--tag").unwrap_or("prop").to_string();
    let vox_asset = get_flag(args, "--vox-asset").map(str::to_string);
    if let Some(ref asset_rel) = vox_asset {
        let _ = safe_resolve_in_project(&ctx.project_root, Path::new(asset_rel))?;
    }

    let before_max_id = world.entities.iter().map(|e| e.id).max().unwrap_or(0);
    world.apply_commands(&[ScriptCommand::SpawnEntity {
        name: entity_name.clone(),
        prefab,
        x,
        z,
        scale,
        color: [0.8, 0.72, 0.62],
        tag,
        vox_asset: vox_asset.clone(),
    }]);
    let new_ent = world
        .entities
        .iter_mut()
        .find(|e| e.id > before_max_id)
        .ok_or_else(|| CliFailure::schema_error("Failed to spawn entity", "Check SpawnEntity parameters."))?;
    if let Some(y_val) = y {
        new_ent.pos[1] = y_val;
    }
    new_ent.yaw_deg = yaw;
    if let Some(solid_str) = get_flag(args, "--solid") {
        new_ent.solid = solid_str.eq_ignore_ascii_case("true") || solid_str == "1";
    }
    let placed_id = new_ent.id;
    let placed_pos = new_ent.pos;

    let out_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize scene."))?;
    atomic_write_bytes(&scene_path, out_json.as_bytes())?;
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        new_rev,
        "cpu",
        json!({
            "scene": scene_entry.name,
            "entity_id": placed_id,
            "name": entity_name,
            "pos": placed_pos,
            "yaw_deg": yaw,
            "scale": scale,
            "vox_asset": vox_asset
        }),
    ))
}

fn cmd_scene_transform(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let id_str = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .ok_or_else(|| {
            CliFailure::schema_error(
                "Missing <entity-id> for `scene transform`",
                "Usage: pppixel scene transform <id> [--x F --y F --z F --yaw F --scale F]",
            )
        })?;
    let entity_id = id_str.parse::<u32>().map_err(|e| {
        CliFailure::schema_error(format!("Invalid entity-id '{id_str}': {e}"), "Pass a numeric entity ID.")
    })?;

    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?.clone();
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let raw = fs::read_to_string(&scene_path)
        .map_err(|e| CliFailure::schema_error(format!("Failed to read scene: {e}"), "Check manifest."))?;
    let mut world = World::migrate_from_json(&raw)
        .map_err(|e| CliFailure::schema_error(e, "Fix scene JSON."))?;

    let ent = world
        .entities
        .iter_mut()
        .find(|e| e.id == entity_id)
        .ok_or_else(|| {
            CliFailure::schema_error(
                format!("Entity ID {entity_id} not found in scene '{}'", scene_entry.name),
                "Inspect entity IDs in scene JSON.",
            )
            .with_revision(manifest.revision)
        })?;

    if let Some(v) = parse_f32_flag(args, "--x")? {
        ent.pos[0] = v;
    }
    if let Some(v) = parse_f32_flag(args, "--y")? {
        ent.pos[1] = v;
    }
    if let Some(v) = parse_f32_flag(args, "--z")? {
        ent.pos[2] = v;
    }
    if let Some(v) = parse_f32_flag(args, "--yaw")? {
        ent.yaw_deg = v;
    }
    if let Some(v) = parse_f32_flag(args, "--pitch")? {
        ent.pitch_deg = v;
    }
    if let Some(v) = parse_f32_flag(args, "--roll")? {
        ent.roll_deg = v;
    }
    if let Some(v) = parse_f32_flag(args, "--scale")? {
        ent.scale = v.max(0.05);
    }
    let updated = json!({
        "entity_id": ent.id,
        "pos": ent.pos,
        "yaw_deg": ent.yaw_deg,
        "pitch_deg": ent.pitch_deg,
        "roll_deg": ent.roll_deg,
        "scale": ent.scale
    });

    let out_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize scene."))?;
    atomic_write_bytes(&scene_path, out_json.as_bytes())?;
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(new_rev, "cpu", updated))
}

fn cmd_scene_lighting(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?.clone();
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let raw = fs::read_to_string(&scene_path)
        .map_err(|e| CliFailure::schema_error(format!("Failed to read scene: {e}"), "Check manifest."))?;
    let mut world = World::migrate_from_json(&raw)
        .map_err(|e| CliFailure::schema_error(e, "Fix scene JSON."))?;

    if let Some(v) = parse_f32_flag(args, "--night")? {
        world.settings.night = v.clamp(0.0, 1.0);
    }
    if let Some(v) = parse_f32_flag(args, "--time-of-day")? {
        world.settings.time_of_day = Some(v.clamp(0.0, 1.0));
    }
    if let Some(v) = parse_f32_flag(args, "--global-wetness")? {
        world.settings.global_wetness = v.clamp(0.0, 1.0);
    }
    if let Some(v) = parse_f32_flag(args, "--sun-azimuth")? {
        world.settings.sun_azimuth_deg = v;
    }
    if let Some(v) = parse_f32_flag(args, "--sun-elevation")? {
        world.settings.sun_elevation_deg = v.clamp(5.0, 89.0);
    }
    if let Some(pos_str) = get_flag(args, "--add-light-pos") {
        let parts: Vec<f32> = pos_str
            .split(',')
            .map(|p| p.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                CliFailure::schema_error(
                    format!("Invalid --add-light-pos '{pos_str}': {e}"),
                    "Use comma-separated X,Y,Z coordinates.",
                )
            })?;
        if parts.len() != 3 {
            return Err(CliFailure::schema_error(
                "--add-light-pos requires 3 coordinates X,Y,Z",
                "Example: --add-light-pos 4.0,1.2,5.0",
            ));
        }
        let next_lid = world.lights.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        let radius = parse_f32_flag(args, "--add-light-radius")?.unwrap_or(4.5);
        let intensity = parse_f32_flag(args, "--add-light-intensity")?.unwrap_or(1.8);
        world.lights.push(PointLight::new_omni(
            next_lid,
            format!("Light_{next_lid}"),
            [parts[0], parts[1], parts[2]],
            [1.0, 0.72, 0.36],
            radius,
            intensity,
            0.1,
        ));
    }

    let out_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize scene."))?;
    atomic_write_bytes(&scene_path, out_json.as_bytes())?;
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        new_rev,
        "cpu",
        json!({
            "scene": scene_entry.name,
            "night": world.settings.night,
            "time_of_day": world.settings.time_of_day,
            "global_wetness": world.settings.global_wetness,
            "sun_azimuth_deg": world.settings.sun_azimuth_deg,
            "sun_elevation_deg": world.settings.sun_elevation_deg,
            "light_count": world.lights.len()
        }),
    ))
}

fn cmd_scene_wind(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    if let Some(exp) = expected_rev {
        if manifest.revision != exp {
            return Err(CliFailure::revision_conflict(exp, manifest.revision));
        }
    }
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?.clone();
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let raw = fs::read_to_string(&scene_path)
        .map_err(|e| CliFailure::schema_error(format!("Failed to read scene: {e}"), "Check manifest."))?;
    let mut world = World::migrate_from_json(&raw)
        .map_err(|e| CliFailure::schema_error(e, "Fix scene JSON."))?;

    if let Some(v) = parse_bool_flag(args, "--enabled")? {
        world.spatial_field.enabled = v;
    }
    if let Some(v) = parse_f32_flag(args, "--strength")? {
        world.spatial_field.strength_scale = v.clamp(0.0, 10.0);
    }
    if let Some(v) = parse_f32_flag(args, "--dir-x")? {
        world.spatial_field.direction_xz[0] = v;
    }
    if let Some(v) = parse_f32_flag(args, "--dir-z")? {
        world.spatial_field.direction_xz[1] = v;
    }
    if let Some(v) = parse_f32_flag(args, "--wave-speed")? {
        world.spatial_field.wave_speed = v.clamp(0.0, 40.0);
    }

    let out_json = world
        .to_persistent_json()
        .map_err(|e| CliFailure::schema_error(e.to_string(), "Failed to serialize scene."))?;
    atomic_write_bytes(&scene_path, out_json.as_bytes())?;
    let new_rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        new_rev,
        "cpu",
        json!({
            "scene": scene_entry.name,
            "enabled": world.spatial_field.enabled,
            "strength_scale": world.spatial_field.strength_scale,
            "direction_xz": world.spatial_field.direction_xz,
            "wave_speed": world.spatial_field.wave_speed
        }),
    ))
}

fn resolve_entity_collider_layer(
    project_root: &Path,
    ent: &pppixel_core::Entity,
) -> (ColliderLayer, Option<VoxMeta>) {
    if let Some(ref asset_rel) = ent.vox_asset {
        let meta_rel = VoxMeta::meta_path_for_vox(asset_rel);
        if let Ok(meta_path) = safe_resolve_in_project(project_root, Path::new(&meta_rel)) {
            if let Ok(raw) = fs::read_to_string(&meta_path) {
                if let Ok(meta) = serde_json::from_str::<VoxMeta>(&raw) {
                    return (meta.collider.layer, Some(meta));
                }
            }
        }
    }
    if ent.is_trigger {
        (ColliderLayer::Trigger, None)
    } else if !ent.solid {
        (ColliderLayer::Decor, None)
    } else {
        (ColliderLayer::Solid, None)
    }
}

fn cmd_scene_validate(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?;
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let loaded = load_world_from_source(&scene_path, None).map_err(|e| {
        CliFailure::asset_error(e, "Verify scene JSON and referenced assets.")
            .with_revision(manifest.revision)
    })?;
    let world = &loaded.world;

    let mut errors = Vec::<String>::new();
    let mut warnings = Vec::<String>::new();

    let mut layers: Vec<(u32, ColliderLayer, [f32; 3], f32)> = Vec::new();
    let mut sorted_ids: Vec<usize> = (0..world.entities.len()).collect();
    sorted_ids.sort_unstable_by_key(|&i| world.entities[i].id);

    for idx in sorted_ids {
        let ent = &world.entities[idx];
        if !ent.active {
            continue;
        }
        if let Some(ref asset_rel) = ent.vox_asset {
            if !asset_rel.starts_with("embedded://") {
                match safe_resolve_in_project(&ctx.project_root, Path::new(asset_rel)) {
                    Ok(full) if !full.is_file() => {
                        errors.push(format!(
                            "Entity {} ('{}') references missing vox asset '{}'",
                            ent.id, ent.name, asset_rel
                        ));
                    }
                    Err(err) => {
                        errors.push(format!(
                            "Entity {} ('{}') has invalid asset path '{}': {}",
                            ent.id, ent.name, asset_rel, err.error.message
                        ));
                    }
                    _ => {}
                }
            }
        }

        let (layer, meta_opt) = resolve_entity_collider_layer(&ctx.project_root, ent);
        if let Some(meta) = meta_opt {
            if let Some(override_vpm) = meta.override_vox_per_meter {
                warnings.push(format!(
                    "Entity {} ('{}') asset '{}' uses override_vox_per_meter={override_vpm} (project style={})",
                    ent.id, ent.name, meta.asset, world.style.scale.vox_per_meter
                ));
            }
            if !meta.is_palette_compatible(&world.style.palette) {
                warnings.push(format!(
                    "Entity {} ('{}') asset '{}' palette_binding_version '{}' differs from project style",
                    ent.id, ent.name, meta.asset, meta.palette_binding_version
                ));
            }
        }

        if let Some(wt) = resolve_entity_world_transform(&world.entities, ent.id) {
            let r = (ent.radius * wt.scale).max(0.05);
            layers.push((ent.id, layer, wt.pos, r));
        }
    }

    for i in 0..layers.len() {
        let (id_a, layer_a, pos_a, rad_a) = layers[i];
        if layer_a != ColliderLayer::Solid {
            continue;
        }
        for j in (i + 1)..layers.len() {
            let (id_b, layer_b, pos_b, rad_b) = layers[j];
            if layer_b != ColliderLayer::Solid {
                continue;
            }
            let dy = (pos_a[1] - pos_b[1]).abs();
            if dy > 1.2 {
                continue;
            }
            let dx = pos_a[0] - pos_b[0];
            let dz = pos_a[2] - pos_b[2];
            let dist = (dx * dx + dz * dz).sqrt();
            let pen = (rad_a + rad_b) - dist;
            if pen > 0.08 {
                errors.push(format!(
                    "Illegal Solid-vs-Solid interpenetration between entities {id_a} and {id_b} (overlap={pen:.3}m)"
                ));
            }
        }
    }

    if !errors.is_empty() {
        return Err(CliFailure::asset_error(
            format!("Scene validation failed with {} error(s): {}", errors.len(), errors.join(" | ")),
            "Move overlapping solid entities apart or fix missing vox_asset paths.",
        )
        .with_revision(manifest.revision));
    }

    Ok(ApiEnvelope::ok(
        manifest.revision,
        "cpu",
        json!({
            "valid": true,
            "scene": scene_entry.name,
            "entity_count": world.entities.len(),
            "warnings": warnings
        }),
    ))
}

fn cmd_render_capture(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let mode_str = get_flag(args, "--mode").unwrap_or("beauty");
    let mode = CaptureMode::parse(mode_str).ok_or_else(|| {
        CliFailure::schema_error(
            format!("Unknown capture mode '{mode_str}'"),
            "Use one of: beauty, turntable, guide, debug.",
        )
        .with_revision(manifest.revision)
    })?;
    let debug_view = match get_flag(args, "--debug-view") {
        Some(v) => parse_debug_view(v)?,
        None => DebugView::Lit,
    };
    let width = parse_u32_flag(args, "--width")?;
    let height = parse_u32_flag(args, "--height")?;
    let disable_gi = has_flag(args, "--disable-gi");
    let frames = parse_u32_flag(args, "--frames")?.unwrap_or(0);
    let seed = parse_u64_flag(args, "--seed")?.unwrap_or(1);
    let script_override = if let Some(rel) = get_flag(args, "--script") {
        let p = safe_resolve_in_project(&ctx.project_root, Path::new(rel))?;
        let src = fs::read_to_string(&p).map_err(|e| {
            CliFailure::asset_error(
                format!("Failed to read capture script '{}': {e}", p.display()),
                "Verify the --script path.",
            )
            .with_revision(manifest.revision)
        })?;
        Some(src)
    } else {
        None
    };

    let (target_label, standalone_world) = if let Some(vox_rel) = get_flag(args, "--vox") {
        let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
        let model = load_vox_in_project(&ctx.project_root, vox_rel)?;
        let vox_m = style.scale.voxel_world_size();
        let wx = (model.size[0] as f32) * vox_m;
        let wy = (model.size[1] as f32) * vox_m;
        let wz = (model.size[2] as f32) * vox_m;
        let max_dim = wx.max(wy).max(wz).max(0.6);

        let mut studio = World::from_template("arpg");
        studio.style = style;
        studio.tilemap = TileMap::new(10, 10, 0);
        studio.tilemap.revision = 1;
        studio.entities.clear();
        studio.lights.clear();
        studio.emitters.clear();
        studio.zones.clear();
        studio.occlusion_volumes.clear();
        studio.selected_entity = None;
        studio.selected_light = None;
        studio.selected_emitter = None;
        studio.settings.night = 0.08;
        studio.settings.show_grid = false;
        studio.settings.show_light_radii = false;
        studio.camera.mode = CameraMode::Ortho3D;
        studio.camera.target = [5.0, 5.0];
        studio.camera.yaw_deg = 32.0;
        studio.camera.elevation_deg = 30.0;
        studio.camera.zoom = (4.6 / max_dim).clamp(0.45, 3.5);

        studio.vox_registry.register_model(vox_rel.to_string(), model);
        let ent_id = studio.add_vox_asset_entity(vox_rel, 5.0, 5.0, 0.0, 1.0);
        if let Some(ent) = studio.entities.iter_mut().find(|e| e.id == ent_id) {
            ent.pos[1] = 0.0;
        }
        if mode != CaptureMode::Guide {
            studio.lights.push(PointLight::new_omni(
                1,
                "studio_key",
                [5.0 + max_dim * 1.4, (wy + 1.2).max(1.8), 5.0 + max_dim * 1.4],
                [1.0, 0.96, 0.90],
                (max_dim * 4.5).max(6.0),
                1.65,
                0.0,
            ));
            studio.lights.push(PointLight::new_omni(
                2,
                "studio_fill",
                [5.0 - max_dim * 1.4, (wy * 0.7 + 0.8).max(1.2), 5.0 - max_dim * 1.1],
                [0.76, 0.86, 1.0],
                (max_dim * 4.0).max(5.5),
                0.85,
                0.0,
            ));
        }
        (format!("vox:{vox_rel}"), Some(studio))
    } else {
        let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?;
        let scene_path =
            safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
        let scene_mtime = fs::metadata(&scene_path).and_then(|m| m.modified()).ok();
        let style_mtime = safe_resolve_in_project(&ctx.project_root, Path::new(&manifest.style_dna))
            .ok()
            .and_then(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
        let script_mtime = if !scene_entry.script_file.trim().is_empty() {
            safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.script_file))
                .ok()
                .and_then(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
        } else {
            None
        };
        let cached_hit = ctx
            .scene_cache
            .get(&scene_path)
            .is_some_and(|(sm, stm, scm, _, _)| {
                *sm == scene_mtime && *stm == style_mtime && *scm == script_mtime
            });
        if !cached_hit {
            let loaded = load_world_from_source(&scene_path, None).map_err(|e| {
                CliFailure::asset_error(e, "Verify scene file and assets.")
                    .with_revision(manifest.revision)
            })?;
            ctx.scene_cache.insert(
                scene_path.clone(),
                (
                    scene_mtime,
                    style_mtime,
                    script_mtime,
                    loaded.world,
                    loaded.script_source,
                ),
            );
        }
        (scene_entry.name.clone(), None)
    };

    let (cached_world_ref, cached_script_source) = if standalone_world.is_none() {
        let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?;
        let scene_path =
            safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
        let entry = ctx.scene_cache.get(&scene_path).unwrap();
        (Some(&entry.3), entry.4.clone())
    } else {
        (None, None)
    };
    let world_ref: &World = match (&standalone_world, cached_world_ref) {
        (Some(w), _) => w,
        (None, Some(w)) => w,
        (None, None) => unreachable!(),
    };
    let script_source = script_override.or(cached_script_source);

    if ctx.renderer.is_none() {
        *ctx.renderer = Some(HeadlessRenderer::new()?);
    }
    let renderer = ctx.renderer.as_mut().unwrap();
    let capture = renderer.capture_world(
        world_ref,
        &CaptureOptions {
            mode,
            debug_view,
            width,
            height,
            disable_gi,
            frames,
            seed,
            script_source,
        },
    )?;

    let out_rel = get_flag(args, "--out").unwrap_or("captures/frame.png");
    let out_path = safe_resolve_in_project(&ctx.project_root, Path::new(out_rel))?;
    atomic_write_bytes(&out_path, &capture.png_bytes)?;

    Ok(ApiEnvelope::ok(
        manifest.revision,
        capture.backend,
        json!({
            "scene": target_label,
            "mode": mode_str,
            "out_path": out_path.display().to_string(),
            "width": capture.width,
            "height": capture.height,
            "frames": frames,
            "seed": seed,
            "png_bytes": capture.png_bytes.len(),
            "pixel_sha256": capture.pixel_sha256,
            "draw_calls": capture.draw_calls,
            "render_ms": capture.render_ms
        }),
    ))
}

fn cmd_sim_verify(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let (rev, scene_path, script_source_default) = if let Ok(manifest) =
        read_project_manifest(&ctx.project_root)
    {
        let entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?;
        let sp = safe_resolve_in_project(&ctx.project_root, Path::new(&entry.scene_file))?;
        let script_src = if !entry.script_file.trim().is_empty()
            && entry.script_file.to_ascii_lowercase().ends_with(".luau")
        {
            let sc_path = safe_resolve_in_project(&ctx.project_root, Path::new(&entry.script_file))?;
            fs::read_to_string(&sc_path).ok()
        } else {
            None
        };
        (manifest.revision, sp, script_src)
    } else if let Some(scene_arg) = get_flag(args, "--scene") {
        let sp = safe_resolve_in_project(&ctx.project_root, Path::new(scene_arg))?;
        (0, sp, None)
    } else {
        return Err(CliFailure::schema_error(
            "No project.pppixel.json found and no --scene provided.",
            "Run inside a project directory or pass --scene <file>.",
        ));
    };

    let script_override = match get_flag(args, "--script") {
        Some(rel) => {
            let p = safe_resolve_in_project(&ctx.project_root, Path::new(rel))?;
            Some(fs::read_to_string(&p).map_err(|e| {
                CliFailure::schema_error(
                    format!("Failed to read script '{}': {e}", p.display()),
                    "Check --script path.",
                )
                .with_revision(rev)
            })?)
        }
        None => script_source_default,
    };

    let frames = parse_u32_flag(args, "--frames")?.unwrap_or(60);
    let seed = parse_u64_flag(args, "--seed")?.unwrap_or(ScriptConfig::default().seed);
    let repeat = parse_u32_flag(args, "--repeat")?.unwrap_or(1).max(1);
    let expect_min_entities = parse_u32_flag(args, "--expect-min-entities")?;
    let expect_max_collisions = parse_u32_flag(args, "--expect-max-collisions")?;

    let raw_scene = fs::read_to_string(&scene_path).map_err(|e| {
        CliFailure::schema_error(format!("Failed to read scene: {e}"), "Check scene path.")
            .with_revision(rev)
    })?;

    let mut first_report = None;
    for run_idx in 0..repeat {
        let report = verify_and_simulate_scene_with_script(
            &raw_scene,
            script_override.as_deref(),
            frames,
            seed,
        )
        .map_err(|e| {
            CliFailure::sim_error(e, "Check Luau script syntax, Watchdog budget, or scene physics.")
                .with_revision(rev)
        })?;

        if let Some(ref prev) = first_report {
            let prev: &pppixel_player::SimulationReport = prev;
            if prev.state_hash != report.state_hash {
                return Err(CliFailure::sim_error(
                    format!(
                        "Determinism violation on repeat #{}: hash {} != {}",
                        run_idx + 1,
                        report.state_hash,
                        prev.state_hash
                    ),
                    "Remove non-deterministic state from script or physics.",
                )
                .with_revision(rev));
            }
        } else {
            first_report = Some(report);
        }
    }

    let report = first_report.unwrap();
    if let Some(min_ent) = expect_min_entities {
        if (report.entity_count as u32) < min_ent {
            return Err(CliFailure::sim_error(
                format!("Expected >= {min_ent} entities, got {}", report.entity_count),
                "Check scene entity spawn/removal logic.",
            )
            .with_revision(rev));
        }
    }
    if let Some(max_col) = expect_max_collisions {
        if (report.collision_count as u32) > max_col {
            return Err(CliFailure::sim_error(
                format!("Expected <= {max_col} collisions, got {}", report.collision_count),
                "Adjust entity positions or colliders.",
            )
            .with_revision(rev));
        }
    }

    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "deterministic": true,
            "repeats": repeat,
            "seed": seed,
            "report": report
        }),
    ))
}

fn cmd_build_pack(ctx: &mut ExecutionContext<'_>, args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let out_rel = get_flag(args, "--out").unwrap_or("dist/game.pppak");
    let out_path = safe_resolve_in_project(&ctx.project_root, Path::new(out_rel))?;
    let bytes = pack_project_dir(&ctx.project_root).map_err(|e| {
        CliFailure::asset_error(e, "Fix invalid project manifest, style DNA, or missing assets.")
            .with_revision(manifest.revision)
    })?;
    atomic_write_bytes(&out_path, &bytes)?;
    Ok(ApiEnvelope::ok(
        manifest.revision,
        "cpu",
        json!({
            "out_path": out_path.display().to_string(),
            "bytes": bytes.len(),
            "format": "PPPAK v2"
        }),
    ))
}

fn cmd_build_native(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let out_rel = get_flag(args, "--out").unwrap_or("dist/native");
    let out_dir = safe_resolve_in_project(&ctx.project_root, Path::new(out_rel))?;
    fs::create_dir_all(&out_dir).map_err(|e| {
        CliFailure::asset_error(format!("Failed to create native dist dir: {e}"), "Check permissions.")
            .with_revision(manifest.revision)
    })?;

    let pak_bytes = pack_project_dir(&ctx.project_root).map_err(|e| {
        CliFailure::asset_error(e, "Fix project assets before packaging.")
            .with_revision(manifest.revision)
    })?;
    let pak_path = out_dir.join("game.pppak");
    atomic_write_bytes(&pak_path, &pak_bytes)?;

    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let player_bin_name = format!("pppixel-player{exe_suffix}");
    let mut player_copied = false;
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let candidate = dir.join(&player_bin_name);
            if candidate.is_file() {
                let dst = out_dir.join(&player_bin_name);
                fs::copy(&candidate, &dst).map_err(|e| {
                    CliFailure::asset_error(
                        format!("Failed to copy {}: {e}", candidate.display()),
                        "Build pppixel-player first with `cargo build -p pppixel-player`.",
                    )
                    .with_revision(manifest.revision)
                })?;
                player_copied = true;
            }
        }
    }

    let launcher_meta = json!({
        "project_name": manifest.project_name,
        "bundle": "game.pppak",
        "player_binary": player_bin_name,
        "player_bundled": player_copied,
        "launch_command": format!("./{player_bin_name} play game.pppak")
    });
    atomic_write_bytes(
        &out_dir.join("bundle.meta.json"),
        serde_json::to_vec_pretty(&launcher_meta).unwrap().as_slice(),
    )?;

    Ok(ApiEnvelope::ok(
        manifest.revision,
        "cpu",
        json!({
            "out_dir": out_dir.display().to_string(),
            "pak_bytes": pak_bytes.len(),
            "player_bundled": player_copied
        }),
    ))
}

fn cmd_play(ctx: &mut ExecutionContext<'_>, args: &[String]) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let scene_entry = resolve_scene_entry(&manifest, get_flag(args, "--scene"))?;
    let scene_path = safe_resolve_in_project(&ctx.project_root, Path::new(&scene_entry.scene_file))?;
    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let player_bin = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(format!("pppixel-player{exe_suffix}"))))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(format!("pppixel-player{exe_suffix}")));

    let status = Command::new(&player_bin)
        .arg("play")
        .arg(&scene_path)
        .status()
        .map_err(|e| {
            CliFailure::asset_error(
                format!("Failed to launch {}: {e}", player_bin.display()),
                "Build pppixel-player first with `cargo build -p pppixel-player`.",
            )
            .with_revision(manifest.revision)
        })?;

    Ok(ApiEnvelope::ok(
        manifest.revision,
        "native",
        json!({
            "player": player_bin.display().to_string(),
            "scene": scene_entry.name,
            "exit_code": status.code()
        }),
    ))
}
