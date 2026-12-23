use std::fs;
use std::path::Path;

use pppixel_core::{ColliderLayer, StyleDna, VoxMeta, VoxSourceMeta, VoxelModel};
use pppixel_vox_compiler::assemble::{
    assemble_parts, build_vox_meta, inspect_voxel_model, AssemblePartSpec, AssembleSpec,
};
use pppixel_vox_compiler::build::{build_parametric_vox, sample_cottage_spec, VoxBuildSpec};
use pppixel_vox_compiler::carve::{carve_from_registered_views, CarveConfig};
use pppixel_vox_compiler::project::{project_views_onto_graybox, DeLightConfig, ProjectConfig};
use pppixel_vox_compiler::register::{
    register_views, split_grid_sheet, RegisterOptions, RegistrationReport, ViewAxis,
    DEFAULT_IOU_THRESHOLD,
};
use pppixel_vox_compiler::relief::{apply_explicit_masks, ReliefConfig};
use pppixel_vox_compiler::RgbaImage;
use serde_json::json;

use crate::agent_api::ExecutionContext;
use crate::protocol::{
    atomic_write_bytes, commit_project_manifest, read_project_manifest, safe_resolve_in_project,
    ApiEnvelope, CliFailure,
};

fn get_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .map(String::as_str)
}

fn get_all_flags<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx] == flag {
            if let Some(val) = args.get(idx + 1) {
                out.push(val.as_str());
                idx += 2;
                continue;
            }
        }
        idx += 1;
    }
    out
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn parse_f32_flag(args: &[String], flag: &str) -> Result<Option<f32>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val.parse::<f32>().map(Some).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid {flag} '{val}': {e}"),
                "Pass a valid floating-point number.",
            )
        }),
        None => Ok(None),
    }
}

fn parse_u32_flag(args: &[String], flag: &str) -> Result<Option<u32>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val.parse::<u32>().map(Some).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid {flag} '{val}': {e}"),
                "Pass a valid unsigned integer.",
            )
        }),
        None => Ok(None),
    }
}

fn parse_u64_flag(args: &[String], flag: &str) -> Result<Option<u64>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val.parse::<u64>().map(Some).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid {flag} '{val}': {e}"),
                "Pass a valid unsigned 64-bit integer.",
            )
        }),
        None => Ok(None),
    }
}

fn parse_u16_flag(args: &[String], flag: &str) -> Result<Option<u16>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val.parse::<u16>().map(Some).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid {flag} '{val}': {e}"),
                "Pass a valid unsigned 16-bit integer.",
            )
        }),
        None => Ok(None),
    }
}

fn parse_u8_flag(args: &[String], flag: &str) -> Result<Option<u8>, CliFailure> {
    match get_flag(args, flag) {
        Some(val) => val.parse::<u8>().map(Some).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid {flag} '{val}': {e}"),
                "Pass a valid unsigned 8-bit integer (0..=255).",
            )
        }),
        None => Ok(None),
    }
}

fn parse_collider_layer(s: Option<&str>) -> Result<ColliderLayer, CliFailure> {
    match s.unwrap_or("solid").trim().to_ascii_lowercase().as_str() {
        "solid" => Ok(ColliderLayer::Solid),
        "ground" => Ok(ColliderLayer::Ground),
        "decor" => Ok(ColliderLayer::Decor),
        "trigger" => Ok(ColliderLayer::Trigger),
        other => Err(CliFailure::schema_error(
            format!("Unknown --collider-layer '{other}'"),
            "Use one of: solid, ground, decor, trigger.",
        )),
    }
}

pub(crate) fn load_project_style(project_root: &Path, style_rel: &str) -> Result<StyleDna, CliFailure> {
    let style_path = safe_resolve_in_project(project_root, Path::new(style_rel))?;
    if !style_path.exists() {
        return Ok(StyleDna::default());
    }
    let raw = fs::read_to_string(&style_path).map_err(|e| {
        CliFailure::schema_error(
            format!("Failed to read '{}': {e}", style_path.display()),
            "Check style.dna.json permissions or initialize with `pppixel style init`.",
        )
    })?;
    let style: StyleDna = serde_json::from_str(&raw).map_err(|e| {
        CliFailure::schema_error(
            format!("Invalid style.dna.json: {e}"),
            "Run `pppixel style validate` to diagnose schema errors.",
        )
    })?;
    style
        .validate()
        .map_err(|errs| {
            CliFailure::schema_error(
                errs.join("; "),
                "Fix style.dna.json validation errors.",
            )
        })?;
    Ok(style)
}

fn load_png_in_project(project_root: &Path, rel_path: &str) -> Result<RgbaImage, CliFailure> {
    let full = safe_resolve_in_project(project_root, Path::new(rel_path))?;
    let bytes = fs::read(&full).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to read PNG '{}': {e}", full.display()),
            "Provide an existing PNG path inside the project root.",
        )
    })?;
    RgbaImage::decode_png(&bytes).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to decode PNG '{}': {e}", full.display()),
            "Ensure the file is a valid RGB/RGBA PNG image.",
        )
    })
}

pub(crate) fn load_vox_in_project(project_root: &Path, rel_path: &str) -> Result<VoxelModel, CliFailure> {
    let full = safe_resolve_in_project(project_root, Path::new(rel_path))?;
    let bytes = fs::read(&full).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to read VOX '{}': {e}", full.display()),
            "Provide an existing .vox file inside the project root.",
        )
    })?;
    let stem = full
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("voxel_asset");
    VoxelModel::from_vox_bytes(1, stem, &bytes).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to parse VOX '{}': {e}", full.display()),
            "Verify the file is a valid MagicaVoxel .vox asset.",
        )
    })
}

fn parse_grid_dims(raw: &str) -> Result<(u32, u32), CliFailure> {
    let parts: Vec<&str> = raw.split([',', 'x', 'X']).collect();
    if parts.len() != 2 {
        return Err(CliFailure::schema_error(
            format!("Invalid --grid '{raw}'"),
            "Use `<cols>,<rows>` such as `--grid 3,2`.",
        ));
    }
    let cols = parts[0].trim().parse::<u32>().map_err(|e| {
        CliFailure::schema_error(format!("Invalid grid cols in '{raw}': {e}"), "Use `--grid 3,2`.")
    })?;
    let rows = parts[1].trim().parse::<u32>().map_err(|e| {
        CliFailure::schema_error(format!("Invalid grid rows in '{raw}': {e}"), "Use `--grid 3,2`.")
    })?;
    Ok((cols, rows))
}

fn parse_size3(raw: &str) -> Result<[u16; 3], CliFailure> {
    let parts: Vec<&str> = raw.split([',', 'x', 'X']).collect();
    if parts.len() != 3 {
        return Err(CliFailure::schema_error(
            format!("Invalid --size '{raw}'"),
            "Use `<sx>,<sy>,<sz>` such as `--size 24,32,24`.",
        ));
    }
    let mut out = [0u16; 3];
    for (idx, p) in parts.iter().enumerate() {
        out[idx] = p.trim().parse::<u16>().map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid --size component '{p}': {e}"),
                "Use positive integers in 1..=256.",
            )
        })?;
    }
    Ok(out)
}

fn parse_view_order(raw: &str) -> Result<Vec<ViewAxis>, CliFailure> {
    let mut out = Vec::new();
    for token in raw.split(',') {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let axis = ViewAxis::parse(trimmed).ok_or_else(|| {
            CliFailure::schema_error(
                format!("Unknown view axis '{trimmed}' in --order"),
                "Allowed axes: front, back, left, right, top, diag45.",
            )
        })?;
        out.push(axis);
    }
    if out.is_empty() {
        return Err(CliFailure::schema_error(
            "Empty --order list",
            "Pass e.g. `--order front,right,back,left,top,diag45`.",
        ));
    }
    Ok(out)
}

fn load_explicit_views(
    project_root: &Path,
    args: &[String],
) -> Result<(Vec<(ViewAxis, RgbaImage)>, Vec<String>), CliFailure> {
    let mut views = Vec::new();
    let mut source_files = Vec::new();

    if let Some(sheet_rel) = get_flag(args, "--sheet") {
        let grid_raw = get_flag(args, "--grid").ok_or_else(|| {
            CliFailure::schema_error(
                "--sheet requires --grid <cols,rows> and --order <axes>",
                "Example: `--sheet sheet.png --grid 3,2 --order front,right,back,left,top,diag45`.",
            )
        })?;
        let order_raw = get_flag(args, "--order").ok_or_else(|| {
            CliFailure::schema_error(
                "--sheet requires explicit --order <axis1,axis2,...>",
                "Example: `--order front,right,back,left,top,diag45`.",
            )
        })?;
        let (cols, rows) = parse_grid_dims(grid_raw)?;
        let order = parse_view_order(order_raw)?;
        let sheet = load_png_in_project(project_root, sheet_rel)?;
        let split = split_grid_sheet(&sheet, cols, rows, &order).map_err(|e| {
            CliFailure::asset_error(e, "Check --grid dimensions and --order axis count.")
        })?;
        views.extend(split);
        source_files.push(sheet_rel.to_string());
    }

    let axis_flags: [(&str, ViewAxis); 6] = [
        ("--front", ViewAxis::Front),
        ("--back", ViewAxis::Back),
        ("--left", ViewAxis::Left),
        ("--right", ViewAxis::Right),
        ("--top", ViewAxis::Top),
        ("--diag45", ViewAxis::Diag45),
    ];
    for (flag, axis) in axis_flags {
        if let Some(rel) = get_flag(args, flag) {
            let img = load_png_in_project(project_root, rel)?;
            views.push((axis, img));
            source_files.push(rel.to_string());
        }
    }

    if views.is_empty() {
        return Err(CliFailure::schema_error(
            "No orthographic views provided.",
            "Pass explicit axis flags (`--front`, `--right`, `--back`, `--left`, `--top`, `--diag45`) or `--sheet <png> --grid <c,r> --order <axes>`.",
        ));
    }

    Ok((views, source_files))
}

fn parse_axis_mask_arg(
    project_root: &Path,
    raw: &str,
    flag: &str,
) -> Result<(ViewAxis, RgbaImage, String), CliFailure> {
    let Some((axis_str, path_rel)) = raw.split_once(':') else {
        return Err(CliFailure::schema_error(
            format!("Invalid {flag} '{raw}'"),
            "Use `<axis>:<rel-png-path>`, e.g. `front:assets/masks/emissive_front.png`.",
        ));
    };
    let axis = ViewAxis::parse(axis_str).ok_or_else(|| {
        CliFailure::schema_error(
            format!("Unknown axis '{axis_str}' in {flag}"),
            "Allowed axes: front, back, left, right, top, diag45.",
        )
    })?;
    let img = load_png_in_project(project_root, path_rel)?;
    Ok((axis, img, path_rel.to_string()))
}

fn load_relief_config(
    project_root: &Path,
    args: &[String],
    source_files: &mut Vec<String>,
) -> Result<ReliefConfig, CliFailure> {
    let mut cfg = ReliefConfig::default();
    if let Some(thresh) = parse_u8_flag(args, "--emissive-threshold")? {
        cfg.emissive_threshold = thresh;
    }
    if let Some(ramp) = parse_u8_flag(args, "--emissive-ramp")? {
        cfg.emissive_ramp_id = Some(ramp);
    }
    if has_flag(args, "--conservative-grayscale-relief") {
        cfg.conservative_grayscale_relief = true;
    }
    for raw in get_all_flags(args, "--emissive-mask") {
        let (axis, img, rel) = parse_axis_mask_arg(project_root, raw, "--emissive-mask")?;
        cfg.emissive_masks.push((axis, img));
        source_files.push(rel);
    }
    for raw in get_all_flags(args, "--relief-mask") {
        let (axis, img, rel) = parse_axis_mask_arg(project_root, raw, "--relief-mask")?;
        cfg.relief_masks.push((axis, img));
        source_files.push(rel);
    }
    Ok(cfg)
}

fn run_registration_gate(
    project_root: &Path,
    inputs: &[(ViewAxis, RgbaImage)],
    args: &[String],
    revision: u64,
) -> Result<RegistrationReport, CliFailure> {
    let mut opts = RegisterOptions::default();
    if let Some(t) = parse_f32_flag(args, "--iou-threshold")? {
        opts.iou_threshold = t.clamp(0.0, 1.0);
    } else {
        opts.iou_threshold = DEFAULT_IOU_THRESHOLD;
    }
    if has_flag(args, "--keep-outline") {
        opts.strip_outer_outline = false;
    }
    if let Some(tol) = parse_u8_flag(args, "--bg-tolerance")? {
        opts.bg_color_tolerance = tol;
    }

    match register_views(inputs, &opts) {
        Ok(report) => Ok(report),
        Err(err) => {
            let mut mismatch_written: Option<String> = None;
            if let Some(png_bytes) = &err.mismatch_png {
                if let Some(mismatch_rel) = get_flag(args, "--mismatch-out") {
                    let out_path = safe_resolve_in_project(project_root, Path::new(mismatch_rel))?;
                    atomic_write_bytes(&out_path, png_bytes)?;
                    mismatch_written = Some(out_path.display().to_string());
                }
            }
            let hint = match mismatch_written {
                Some(path) => format!(
                    "Inspect mismatch diagnostic image at '{path}', regenerate inconsistent views, or switch to the inverted graybox pipeline (`vox build` -> `render capture --mode guide` -> `vox project`)."
                ),
                None => "Pass `--mismatch-out <rel.png>` to inspect the RGB silhouette overlap, regenerate inconsistent views, or use the inverted graybox workflow (`vox build` -> `render capture --mode guide` -> `vox project`).".to_string(),
            };
            Err(CliFailure::asset_error(err.message, hint).with_revision(revision))
        }
    }
}

fn write_vox_and_meta(
    project_root: &Path,
    out_rel: &str,
    model: &VoxelModel,
    meta: &VoxMeta,
) -> Result<(String, String), CliFailure> {
    let out_path = safe_resolve_in_project(project_root, Path::new(out_rel))?;
    let meta_rel = VoxMeta::meta_path_for_vox(out_rel);
    let meta_path = safe_resolve_in_project(project_root, Path::new(&meta_rel))?;

    let vox_bytes = model.to_vox_bytes();
    let meta_bytes = serde_json::to_vec_pretty(meta).map_err(|e| {
        CliFailure::schema_error(
            format!("Failed to serialize VoxMeta: {e}"),
            "Verify VoxMeta fields.",
        )
    })?;
    atomic_write_bytes(&out_path, &vox_bytes)?;
    atomic_write_bytes(&meta_path, &meta_bytes)?;
    Ok((out_path.display().to_string(), meta_path.display().to_string()))
}

pub fn cmd_vox_build(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    let collider_layer = parse_collider_layer(get_flag(args, "--collider-layer"))?;

    let (spec, source_files) = if let Some(spec_rel) = get_flag(args, "--spec") {
        let spec_path = safe_resolve_in_project(&ctx.project_root, Path::new(spec_rel))?;
        let raw = fs::read_to_string(&spec_path).map_err(|e| {
            CliFailure::schema_error(
                format!("Failed to read build spec '{}': {e}", spec_path.display()),
                "Provide a valid JSON build spec path inside the project root.",
            )
            .with_revision(manifest.revision)
        })?;
        let spec: VoxBuildSpec = serde_json::from_str(&raw).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid VoxBuildSpec JSON: {e}"),
                "Check VoxBuildSpec fields (name, size/size_meters, ops).",
            )
            .with_revision(manifest.revision)
        })?;
        (spec, vec![spec_rel.to_string()])
    } else if let Some(preset) = get_flag(args, "--preset") {
        match preset.trim().to_ascii_lowercase().as_str() {
            "cottage" | "house" => (sample_cottage_spec(), vec!["preset:cottage".to_string()]),
            other => {
                return Err(CliFailure::schema_error(
                    format!("Unknown vox build preset '{other}'"),
                    "Use `--preset cottage` or pass `--spec <rel.json>`.",
                )
                .with_revision(manifest.revision));
            }
        }
    } else {
        return Err(CliFailure::schema_error(
            "Missing `--spec <rel.json>` or `--preset <name>` for `vox build`.",
            "Example: `pppixel vox build --preset cottage --out assets/vox/cottage.vox`.",
        )
        .with_revision(manifest.revision));
    };

    let model = build_parametric_vox(&spec, &style).map_err(|e| {
        CliFailure::asset_error(e, "Verify VoxBuildSpec bounds and operations.")
            .with_revision(manifest.revision)
    })?;

    let out_rel = get_flag(args, "--out")
        .map(String::from)
        .unwrap_or_else(|| format!("assets/vox/{}.vox", spec.name));
    let meta = build_vox_meta(
        &model,
        &out_rel,
        &style,
        collider_layer,
        0,
        None,
        VoxSourceMeta {
            kind: "parametric_build".to_string(),
            prompt: None,
            source_files,
        },
    );
    let (out_path, meta_path) = write_vox_and_meta(&ctx.project_root, &out_rel, &model, &meta)?;
    let rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "name": model.name,
            "out_rel": out_rel,
            "out_path": out_path,
            "meta_path": meta_path,
            "size": model.size,
            "non_empty_voxels": model.voxels.len(),
            "content_hash": model.content_hash,
            "vox_per_meter": style.scale.vox_per_meter,
            "palette_binding_version": meta.palette_binding_version
        }),
    ))
}

pub fn cmd_vox_project(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    let collider_layer = parse_collider_layer(get_flag(args, "--collider-layer"))?;

    let graybox_rel = get_flag(args, "--graybox").ok_or_else(|| {
        CliFailure::schema_error(
            "Missing `--graybox <rel.vox>` for `vox project`.",
            "Pass the parametric graybox .vox produced by `pppixel vox build`.",
        )
        .with_revision(manifest.revision)
    })?;
    let graybox = load_vox_in_project(&ctx.project_root, graybox_rel)?;
    let (raw_views, mut source_files) = load_explicit_views(&ctx.project_root, args)?;
    source_files.insert(0, graybox_rel.to_string());
    let relief_cfg = load_relief_config(&ctx.project_root, args, &mut source_files)?;

    let reg = run_registration_gate(&ctx.project_root, &raw_views, args, manifest.revision)?;

    let mut delight = DeLightConfig::default();
    if has_flag(args, "--no-delight") {
        delight.enabled = false;
    }
    if let Some(s) = parse_f32_flag(args, "--delight-strength")? {
        delight.strength = s.clamp(0.0, 1.0);
    }
    if let Some(r) = parse_u32_flag(args, "--delight-radius")? {
        delight.blur_radius = r.clamp(1, 32);
    }
    let proj_cfg = ProjectConfig {
        delight,
        snap_to_ramp_base_rgb: !has_flag(args, "--no-snap-ramp"),
        preserve_existing_emissive: !has_flag(args, "--overwrite-emissive"),
    };

    let (mut model, proj_stats) =
        project_views_onto_graybox(&graybox, &reg.views, &style, &proj_cfg).map_err(|e| {
            CliFailure::asset_error(e, "Verify graybox and registered views.")
                .with_revision(manifest.revision)
        })?;
    let relief_report = apply_explicit_masks(&mut model, &style, &relief_cfg).map_err(|e| {
        CliFailure::asset_error(e, "Check explicit emissive/relief mask images.")
            .with_revision(manifest.revision)
    })?;

    let out_rel = get_flag(args, "--out")
        .map(String::from)
        .unwrap_or_else(|| format!("assets/vox/{}_painted.vox", model.name));
    let meta = build_vox_meta(
        &model,
        &out_rel,
        &style,
        collider_layer,
        0,
        None,
        VoxSourceMeta {
            kind: "graybox_project".to_string(),
            prompt: get_flag(args, "--prompt").map(String::from),
            source_files,
        },
    );
    let (out_path, meta_path) = write_vox_and_meta(&ctx.project_root, &out_rel, &model, &meta)?;
    let rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "name": model.name,
            "out_rel": out_rel,
            "out_path": out_path,
            "meta_path": meta_path,
            "size": model.size,
            "non_empty_voxels": model.voxels.len(),
            "content_hash": model.content_hash,
            "registration": {
                "view_count": reg.views.len(),
                "min_iou": reg.min_iou,
                "mean_iou": reg.mean_iou,
                "pair_ious": reg.pair_ious
            },
            "project_stats": proj_stats,
            "relief": relief_report
        }),
    ))
}

pub fn cmd_vox_from_views(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;
    let collider_layer = parse_collider_layer(get_flag(args, "--collider-layer"))?;

    let name = get_flag(args, "--name").unwrap_or("carved_asset");
    let (raw_views, mut source_files) = load_explicit_views(&ctx.project_root, args)?;
    let relief_cfg = load_relief_config(&ctx.project_root, args, &mut source_files)?;

    let reg = run_registration_gate(&ctx.project_root, &raw_views, args, manifest.revision)?;

    let mut carve_cfg = CarveConfig::default();
    if let Some(size_raw) = get_flag(args, "--size") {
        carve_cfg.target_size = Some(parse_size3(size_raw)?);
    }
    if let Some(h) = parse_u16_flag(args, "--height-vox")? {
        carve_cfg.target_height_vox = h;
    }
    if let Some(vr) = parse_f32_flag(args, "--vote-ratio")? {
        carve_cfg.vote_ratio = vr;
    }
    if let Some(mt) = parse_u8_flag(args, "--min-thickness")? {
        carve_cfg.min_thickness_vox = mt;
    }
    if has_flag(args, "--no-delight") {
        carve_cfg.delight.enabled = false;
    }

    let (mut model, carve_report) =
        carve_from_registered_views(name, &reg.views, &style, &carve_cfg).map_err(|e| {
            CliFailure::asset_error(e, "Check registered views and carving parameters.")
                .with_revision(manifest.revision)
        })?;
    let relief_report = apply_explicit_masks(&mut model, &style, &relief_cfg).map_err(|e| {
        CliFailure::asset_error(e, "Check explicit emissive/relief mask images.")
            .with_revision(manifest.revision)
    })?;

    let out_rel = get_flag(args, "--out")
        .map(String::from)
        .unwrap_or_else(|| format!("assets/vox/{name}.vox"));
    let meta = build_vox_meta(
        &model,
        &out_rel,
        &style,
        collider_layer,
        0,
        None,
        VoxSourceMeta {
            kind: "from_views_carve".to_string(),
            prompt: get_flag(args, "--prompt").map(String::from),
            source_files,
        },
    );
    let (out_path, meta_path) = write_vox_and_meta(&ctx.project_root, &out_rel, &model, &meta)?;
    let rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "name": model.name,
            "out_rel": out_rel,
            "out_path": out_path,
            "meta_path": meta_path,
            "size": model.size,
            "non_empty_voxels": model.voxels.len(),
            "content_hash": model.content_hash,
            "registration": {
                "view_count": reg.views.len(),
                "min_iou": reg.min_iou,
                "mean_iou": reg.mean_iou,
                "pair_ious": reg.pair_ious
            },
            "carve_report": carve_report,
            "relief": relief_report
        }),
    ))
}

pub fn cmd_vox_assemble(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let mut manifest = read_project_manifest(&ctx.project_root)?;
    let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
    let expected_rev = parse_u64_flag(args, "--expected-revision")?;

    let mut spec: AssembleSpec = if let Some(spec_rel) = get_flag(args, "--spec") {
        let spec_path = safe_resolve_in_project(&ctx.project_root, Path::new(spec_rel))?;
        let raw = fs::read_to_string(&spec_path).map_err(|e| {
            CliFailure::schema_error(
                format!("Failed to read assemble spec '{}': {e}", spec_path.display()),
                "Provide a valid AssembleSpec JSON file inside the project root.",
            )
            .with_revision(manifest.revision)
        })?;
        serde_json::from_str(&raw).map_err(|e| {
            CliFailure::schema_error(
                format!("Invalid AssembleSpec JSON: {e}"),
                "Check AssembleSpec fields (name, parts, collider_layer, ground_align).",
            )
            .with_revision(manifest.revision)
        })?
    } else if let Some(parts_raw) = get_flag(args, "--parts") {
        let name = get_flag(args, "--name").unwrap_or("assembled_asset").to_string();
        let parts: Vec<AssemblePartSpec> = parts_raw
            .split(',')
            .enumerate()
            .filter_map(|(idx, p)| {
                let trimmed = p.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(AssemblePartSpec {
                        path: trimmed.to_string(),
                        part_id: (idx + 1) as u16,
                        offset: [0, 0, 0],
                        rot_y_deg: 0,
                        ramp_override: None,
                    })
                }
            })
            .collect();
        AssembleSpec {
            name,
            asset: String::new(),
            parts,
            collider_layer: parse_collider_layer(get_flag(args, "--collider-layer"))?,
            ground_align: !has_flag(args, "--no-ground-align"),
            override_vox_per_meter: parse_f32_flag(args, "--vox-per-meter")?,
            source_kind: "vox_assemble".to_string(),
            prompt: get_flag(args, "--prompt").map(String::from),
            source_files: Vec::new(),
        }
    } else {
        return Err(CliFailure::schema_error(
            "Missing `--spec <rel.json>` or `--parts <p1.vox,p2.vox>` for `vox assemble`.",
            "Pass an AssembleSpec JSON or comma-separated .vox part list.",
        )
        .with_revision(manifest.revision));
    };

    let out_rel = get_flag(args, "--out")
        .map(String::from)
        .or_else(|| {
            if spec.asset.is_empty() {
                None
            } else {
                Some(spec.asset.clone())
            }
        })
        .unwrap_or_else(|| format!("assets/vox/{}.vox", spec.name));
    spec.asset = out_rel.clone();

    let mut loaded_models = Vec::with_capacity(spec.parts.len());
    for part in &spec.parts {
        let model = load_vox_in_project(&ctx.project_root, &part.path)?;
        loaded_models.push(model);
    }
    let pairs: Vec<(&VoxelModel, &AssemblePartSpec)> = loaded_models
        .iter()
        .zip(spec.parts.iter())
        .collect();
    let (model, meta) = assemble_parts(&pairs, &spec, &style).map_err(|e| {
        CliFailure::asset_error(e, "Verify part offsets, rotations, and 256^3 size bounds.")
            .with_revision(manifest.revision)
    })?;

    let (out_path, meta_path) = write_vox_and_meta(&ctx.project_root, &out_rel, &model, &meta)?;
    let rev = commit_project_manifest(&ctx.project_root, &mut manifest, expected_rev)?;

    Ok(ApiEnvelope::ok(
        rev,
        "cpu",
        json!({
            "name": model.name,
            "out_rel": out_rel,
            "out_path": out_path,
            "meta_path": meta_path,
            "size": model.size,
            "non_empty_voxels": model.voxels.len(),
            "part_count": spec.parts.len(),
            "content_hash": model.content_hash,
            "meta": meta
        }),
    ))
}

pub fn cmd_vox_inspect(
    ctx: &mut ExecutionContext<'_>,
    args: &[String],
) -> Result<ApiEnvelope, CliFailure> {
    let manifest = read_project_manifest(&ctx.project_root)?;
    let style = load_project_style(&ctx.project_root, &manifest.style_dna)?;
    let strict = has_flag(args, "--strict");

    let vox_rel = get_flag(args, "--file")
        .or_else(|| args.iter().find(|a| !a.starts_with("--")).map(String::as_str))
        .ok_or_else(|| {
            CliFailure::schema_error(
                "Missing target `.vox` path for `vox inspect`.",
                "Usage: `pppixel vox inspect assets/vox/cottage.vox [--strict]`.",
            )
            .with_revision(manifest.revision)
        })?;

    let model = load_vox_in_project(&ctx.project_root, vox_rel)?;
    let meta_rel = VoxMeta::meta_path_for_vox(vox_rel);
    let meta = safe_resolve_in_project(&ctx.project_root, Path::new(&meta_rel))
        .ok()
        .filter(|p| p.exists())
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<VoxMeta>(&raw).ok());

    let report = inspect_voxel_model(&model, &style, meta.as_ref()).map_err(|e| {
        CliFailure::asset_error(e, "Verify voxel model integrity.")
            .with_revision(manifest.revision)
    })?;

    if strict && !report.passed {
        return Err(CliFailure::asset_error(
            format!(
                "VOX inspect failed for '{vox_rel}': floating_islands={}, warnings={}",
                report.floating_islands,
                report.warnings.join("; ")
            ),
            "Fix floating voxels, ground contact, or palette binding and re-run `pppixel vox inspect`.",
        )
        .with_revision(manifest.revision));
    }

    Ok(ApiEnvelope::ok(
        manifest.revision,
        "cpu",
        json!({
            "vox_rel": vox_rel,
            "meta_found": meta.is_some(),
            "report": report
        }),
    ))
}
