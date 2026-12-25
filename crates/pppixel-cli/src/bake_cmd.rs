use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pppixel_baker::atlas::{AtlasColorPlane, AtlasPageBuilder};
use pppixel_baker::pak::PppakV3Archive;
use pppixel_baker::tier0_png::build_tier0_surface;
use pppixel_baker::tier1_import::{
    build_tier1_sidecar, import_aseprite_bytes, import_tiled_json, SidecarInputs,
};
use pppixel_baker::tier2_blueprint::{bake_tier2_blueprint, center_resample_to_grid, Blueprint25D};
use pppixel_baker::{finalize_raw_asset, BakerConfig, FinalizeAssetInput, BAKER_VERSION};
use pppixel_core::{
    sha256_hex, AssetManifestV5, BakedAssetManifestEntry, Collider2D, CompiledAsset25D,
    CompiledTileSet, EngineError, EngineResult, ErrorStage, SceneSwatchTable, SemanticGroup,
    SurfaceEncoding, MAX_ATLAS_PAGE_SIZE,
};
use pppixel_runtime::{
    BakedAtlasPageRef, BakedBundleMeta, LoadedAtlasColor, LoadedAtlasPage, ProjectStore,
    BAKED_BUNDLE_VERSION,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakeReport {
    pub baked_assets: usize,
    pub atlas_pages: usize,
    pub swatch_slots: usize,
    pub total_vram_bytes: u64,
    pub asset_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBuildReport {
    pub out_dir: String,
    pub pak_path: String,
    pub pak_sha256: String,
    pub pak_bytes: usize,
    pub entry_count: usize,
    pub player_binary_copied: Option<String>,
}

struct BakePassOutput {
    swatch_table: SceneSwatchTable,
    atlas: AtlasPageBuilder,
    manifest: AssetManifestV5,
    compiled_assets: Vec<CompiledAsset25D>,
    compiled_tilesets: Vec<CompiledTileSet>,
    anim_sets: BTreeMap<String, pppixel_core::AnimAssetSet>,
}

fn bake_sources_with_page_size(
    project_root: &Path,
    files: &[PathBuf],
    page_size: u32,
) -> EngineResult<BakePassOutput> {
    let cfg = BakerConfig::default();
    let mut swatch_table = SceneSwatchTable::new();
    let mut atlas = AtlasPageBuilder::new(page_size);
    let mut manifest = AssetManifestV5::new(BAKER_VERSION);
    let mut compiled_assets: Vec<CompiledAsset25D> = Vec::new();
    let mut compiled_tilesets: Vec<CompiledTileSet> = Vec::new();
    let mut anim_sets = BTreeMap::new();
    let mut blueprint_images_consumed: BTreeMap<PathBuf, bool> = BTreeMap::new();

    // Pass 1: Tier 2 blueprints (`*.blueprint.json`)
    for path in files {
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !fname.ends_with(".blueprint.json") {
            continue;
        }
        let raw = std::fs::read_to_string(path).map_err(|source| EngineError::Io {
            path: path.clone(),
            source,
        })?;
        let bp: Blueprint25D = serde_json::from_str(&raw)?;
        let img_path = path.with_file_name(fname.replace(".blueprint.json", ".png"));
        let bp_stem = fname.trim_end_matches(".blueprint.json").to_string();
        let img = image::open(&img_path)
            .map_err(|err| EngineError::InvalidAssetInput {
                path: img_path.display().to_string(),
                reason: format!("failed to open blueprint source PNG: {err}"),
            })?
            .to_rgba8();
        blueprint_images_consumed.insert(img_path.clone(), true);

        let (mut body_raw, mut canopy_raw) = bake_tier2_blueprint(&bp, &img, cfg.alpha_threshold)?;
        if let Some(em_img) = load_optional_sidecar(&img_path, &bp_stem, "_emissive")? {
            let em_grid = center_resample_to_grid(&em_img, bp.canvas_width, bp.canvas_height);
            for y in 0..bp.canvas_height {
                for x in 0..bp.canvas_width {
                    let idx = (y as usize) * (bp.canvas_width as usize) + (x as usize);
                    let em_px = em_grid.get_pixel(x, y).0;
                    let em_val = if em_px[3] >= cfg.alpha_threshold {
                        em_px[0]
                    } else {
                        0
                    };
                    if body_raw.albedo_rgba[idx][3] > 0 {
                        body_raw.emissive_flags[idx] = em_val;
                    }
                    if let Some(ref mut c_raw) = canopy_raw {
                        if c_raw.albedo_rgba[idx][3] > 0 {
                            c_raw.emissive_flags[idx] = em_val;
                        }
                    }
                }
            }
        }
        let out = finalize_raw_asset(
            FinalizeAssetInput {
                key: bp.key.clone(),
                raw_source_for_gates: Some(&img),
                body_raw: &body_raw,
                canopy_raw: canopy_raw.as_ref(),
                collider: bp.footprint_collider,
                sockets: bp.sockets.clone(),
                anim_set: None,
            },
            &cfg,
            &mut swatch_table,
            &mut atlas,
        )?;
        let asset_vram = estimate_asset_vram(&out.compiled);
        manifest.entries.insert(
            out.compiled.key.clone(),
            BakedAssetManifestEntry {
                key: out.compiled.key.clone(),
                tier: 2,
                source_path: rel_display(project_root, path),
                output_path: "assets/baked/bundle.json".to_string(),
                content_sha256: out.compiled.content_sha256.clone(),
                atlas_page: out.compiled.body.atlas_rect.page,
                vram_bytes: asset_vram,
            },
        );
        compiled_assets.push(out.compiled);
    }

    // Pass 2: Tier 1C `.aseprite`/`.ase`, Tier 1A sidecar PNGs, and standalone Tier 0 `.png`
    for path in files {
        if blueprint_images_consumed.contains_key(path) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("asset")
            .to_string();
        if ext == "aseprite" || ext == "ase" {
            let bytes = std::fs::read(path).map_err(|source| EngineError::Io {
                path: path.clone(),
                source,
            })?;
            let group = infer_semantic_group(&stem);
            let mut imported =
                import_aseprite_bytes(&stem, &bytes, cfg.alpha_threshold, 1.35, group)?;
            if !imported.frames.is_empty() {
                let mut frame_rects = Vec::with_capacity(imported.frames.len());
                let mut frame_pivots = Vec::with_capacity(imported.frames.len());
                let mut total_anim_vram = 0u64;
                let mut primary_compiled: Option<CompiledAsset25D> = None;

                for (fi, frame_surf) in imported.frames.iter().enumerate() {
                    let frame_key = if fi == 0 {
                        stem.clone()
                    } else {
                        format!("{stem}__f{fi}")
                    };
                    let canopy_surf = imported.canopy_frames.get(fi).and_then(|c| c.as_ref());
                    let out = finalize_raw_asset(
                        FinalizeAssetInput {
                            key: frame_key,
                            raw_source_for_gates: None,
                            body_raw: frame_surf,
                            canopy_raw: canopy_surf,
                            collider: Collider2D::Circle { radius: 0.45 },
                            sockets: if fi == 0 {
                                imported.sockets.clone()
                            } else {
                                Vec::new()
                            },
                            anim_set: None,
                        },
                        &cfg,
                        &mut swatch_table,
                        &mut atlas,
                    )?;
                    total_anim_vram =
                        total_anim_vram.saturating_add(estimate_asset_vram(&out.compiled));
                    frame_rects.push(out.compiled.body.atlas_rect);
                    frame_pivots.push(out.compiled.body.pivot_px);
                    if fi == 0 {
                        primary_compiled = Some(out.compiled);
                    }
                }

                // Remap every AnimFrame placeholder rect to its actual packed atlas rect.
                for clip in imported.anim_set.clips.values_mut() {
                    for track in clip.tracks.values_mut() {
                        for frame in track.iter_mut() {
                            let fi = frame
                                .atlas_rect
                                .x
                                .checked_div(frame.atlas_rect.width)
                                .unwrap_or(0) as usize;
                            if let Some(&packed_rect) = frame_rects.get(fi) {
                                frame.atlas_rect = packed_rect;
                                frame.pivot_px = frame_pivots[fi];
                            }
                        }
                    }
                }

                if let Some(primary) = primary_compiled {
                    anim_sets.insert(stem.clone(), imported.anim_set);
                    manifest.entries.insert(
                        primary.key.clone(),
                        BakedAssetManifestEntry {
                            key: primary.key.clone(),
                            tier: 1,
                            source_path: rel_display(project_root, path),
                            output_path: "assets/baked/bundle.json".to_string(),
                            content_sha256: primary.content_sha256.clone(),
                            atlas_page: primary.body.atlas_rect.page,
                            vram_bytes: total_anim_vram,
                        },
                    );
                    compiled_assets.push(primary);
                }
            }
        } else if ext == "png" {
            if is_sidecar_stem(&stem) {
                continue;
            }
            if path.with_extension("aseprite").is_file() || path.with_extension("ase").is_file() {
                continue;
            }
            let img = image::open(path)
                .map_err(|err| EngineError::InvalidAssetInput {
                    path: path.display().to_string(),
                    reason: format!("failed to open PNG: {err}"),
                })?
                .to_rgba8();
            let group = infer_semantic_group(&stem);
            let normal_sidecar = load_optional_sidecar(path, &stem, "_normal")?;
            let height_sidecar = load_optional_sidecar(path, &stem, "_height")?;
            let mat_sidecar = load_optional_sidecar(path, &stem, "_mat")?;
            let emissive_sidecar = load_optional_sidecar(path, &stem, "_emissive")?;
            let canopy_sidecar = load_optional_sidecar(path, &stem, "_canopy")?;
            let has_sidecars = normal_sidecar.is_some()
                || height_sidecar.is_some()
                || mat_sidecar.is_some()
                || emissive_sidecar.is_some()
                || canopy_sidecar.is_some();

            let tile_height_scale = if stem.ends_with("_tiles") {
                if height_sidecar.is_some() {
                    1.6
                } else {
                    0.04
                }
            } else {
                1.0
            };
            let (mut body_raw, canopy_raw, collider, tier) = if has_sidecars {
                let (body, canopy) = build_tier1_sidecar(&SidecarInputs {
                    albedo: &img,
                    normal: normal_sidecar.as_ref(),
                    height: height_sidecar.as_ref(),
                    material: mat_sidecar.as_ref(),
                    emissive: emissive_sidecar.as_ref(),
                    canopy_mask: canopy_sidecar.as_ref(),
                    canopy_artwork: None,
                    alpha_threshold: cfg.alpha_threshold,
                    height_scale: tile_height_scale,
                    default_group: group,
                })?;
                (body, canopy, Collider2D::Circle { radius: 0.45 }, 1u8)
            } else {
                let (body, col) =
                    build_tier0_surface(&img, cfg.alpha_threshold, group, 0, tile_height_scale, 32.0)?;
                (body, None, col, 0u8)
            };
            if stem.ends_with("_tiles") && !has_sidecars {
                let flat_up = pppixel_core::encode_oct_normal_rg8(glam::Vec3::Z);
                body_raw.normal_rg.fill(flat_up);
                body_raw.height_u8.fill(8);
            }
            let out = finalize_raw_asset(
                FinalizeAssetInput {
                    key: stem.clone(),
                    raw_source_for_gates: Some(&img),
                    body_raw: &body_raw,
                    canopy_raw: canopy_raw.as_ref(),
                    collider,
                    sockets: Vec::new(),
                    anim_set: None,
                },
                &cfg,
                &mut swatch_table,
                &mut atlas,
            )?;
            let asset_vram = estimate_asset_vram(&out.compiled);
            manifest.entries.insert(
                out.compiled.key.clone(),
                BakedAssetManifestEntry {
                    key: out.compiled.key.clone(),
                    tier,
                    source_path: rel_display(project_root, path),
                    output_path: "assets/baked/bundle.json".to_string(),
                    content_sha256: out.compiled.content_sha256.clone(),
                    atlas_page: out.compiled.body.atlas_rect.page,
                    vram_bytes: asset_vram,
                },
            );
            if stem.ends_with("_tiles") && img.width() >= 32 && img.height() >= 32 {
                let tile_w = 32u32;
                let tile_h = 32u32;
                let cols = (img.width() / tile_w).max(1);
                let rows = (img.height() / tile_h).max(1);
                compiled_tilesets.push(CompiledTileSet {
                    key: out.compiled.key.clone(),
                    tile_width: tile_w,
                    tile_height: tile_h,
                    columns: cols,
                    tile_count: cols * rows,
                    atlas_rect: out.compiled.body.atlas_rect,
                    content_sha256: out.compiled.content_sha256.clone(),
                });
            }
            compiled_assets.push(out.compiled);
        }
    }

    Ok(BakePassOutput {
        swatch_table,
        atlas,
        manifest,
        compiled_assets,
        compiled_tilesets,
        anim_sets,
    })
}

/// Bakes all Tier 0 PNGs, Tier 2 blueprints (`*.blueprint.json` + matching `.png`), and Tier 1
/// `.aseprite` files discovered under `assets/sources/` into `assets/baked/bundle.json` and
/// `assets/baked/manifest.json`.
pub fn bake_project_sources(project_root: &Path) -> EngineResult<BakeReport> {
    let mut store = ProjectStore::open(project_root)?;
    let sources_dir = store.resolve("assets/sources")?;
    if !sources_dir.exists() {
        return Err(EngineError::Validation {
            stage: ErrorStage::Baker,
            message: format!(
                "no 'assets/sources' directory found in project '{}'",
                project_root.display()
            ),
        });
    }

    let mut files = Vec::new();
    collect_all_files(&sources_dir, &mut files)?;
    files.sort();

    let candidates = [512u32, 1024, 2048, MAX_ATLAS_PAGE_SIZE];
    let mut chosen: Option<BakePassOutput> = None;
    for (idx, &size) in candidates.iter().enumerate() {
        let is_last = idx + 1 == candidates.len();
        match bake_sources_with_page_size(project_root, &files, size) {
            Ok(output) => {
                let has_indexed = output
                    .atlas
                    .pages
                    .iter()
                    .any(|p| p.encoding == SurfaceEncoding::Indexed16);
                let has_direct = output
                    .atlas
                    .pages
                    .iter()
                    .any(|p| p.encoding == SurfaceEncoding::DirectRgba8);
                let distinct_encodings = usize::from(has_indexed) + usize::from(has_direct);
                if output.atlas.pages.len() <= distinct_encodings.max(1) || is_last {
                    chosen = Some(output);
                    break;
                }
            }
            Err(EngineError::AtlasOverflow { .. }) if !is_last => continue,
            Err(err) => return Err(err),
        }
    }
    let BakePassOutput {
        swatch_table,
        atlas,
        mut manifest,
        compiled_assets,
        compiled_tilesets,
        anim_sets,
    } = chosen.ok_or_else(|| EngineError::Validation {
        stage: ErrorStage::Baker,
        message: "atlas packing failed across all page sizes".to_string(),
    })?;

    let mut page_refs = Vec::with_capacity(atlas.pages.len());
    let mut loaded_pages = Vec::with_capacity(atlas.pages.len());
    for (idx, p) in atlas.pages.iter().enumerate() {
        let color_file = format!("assets/baked/page_{idx}.color.bin");
        let normal_mat_file = format!("assets/baked/page_{idx}.normal.bin");
        let height_file = format!("assets/baked/page_{idx}.height.bin");
        let (encoding, color) = match &p.color {
            AtlasColorPlane::Indexed16(v) => {
                (SurfaceEncoding::Indexed16, LoadedAtlasColor::Indexed16(v.clone()))
            }
            AtlasColorPlane::DirectRgba8(v) => (
                SurfaceEncoding::DirectRgba8,
                LoadedAtlasColor::DirectRgba8(v.clone()),
            ),
        };
        page_refs.push(BakedAtlasPageRef {
            page_index: idx as u16,
            width: p.width,
            height: p.height,
            encoding,
            color_file,
            normal_mat_file,
            height_file,
        });
        loaded_pages.push(LoadedAtlasPage {
            width: p.width,
            height: p.height,
            color,
            normal_mat_rgba: p.normal_mat_rgba.clone(),
            height_u8: p.height_u8.clone(),
        });
    }

    let asset_keys: Vec<String> = compiled_assets.iter().map(|a| a.key.clone()).collect();
    let meta = BakedBundleMeta {
        version: BAKED_BUNDLE_VERSION,
        swatch_entries: swatch_table.entries.clone(),
        assets: compiled_assets,
        tilesets: compiled_tilesets,
        anim_sets,
        pages: page_refs,
    };
    store.save_baked_bundle(&meta, &loaded_pages)?;

    manifest.total_vram_bytes = atlas.total_vram_bytes();
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    store.atomic_write_bytes("assets/baked/manifest.json", manifest_json.as_bytes())?;

    Ok(BakeReport {
        baked_assets: asset_keys.len(),
        atlas_pages: atlas.pages.len(),
        swatch_slots: swatch_table.len(),
        total_vram_bytes: atlas.total_vram_bytes(),
        asset_keys,
    })
}

/// Copies a Tier 1 `.aseprite`/`.ase` source into `assets/sources/` and bakes the project bundle.
pub fn import_aseprite_into_project(
    project_root: &Path,
    ase_path: &Path,
    key_override: Option<&str>,
) -> EngineResult<(String, BakeReport)> {
    if !ase_path.is_file() {
        return Err(EngineError::Io {
            path: ase_path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "aseprite file not found"),
        });
    }
    let ext = ase_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("aseprite");
    let raw_key = key_override
        .map(str::to_string)
        .or_else(|| ase_path.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .ok_or_else(|| EngineError::InvalidAssetInput {
            path: ase_path.display().to_string(),
            reason: "cannot infer asset key from Aseprite filename".to_string(),
        })?;
    if raw_key.is_empty()
        || !raw_key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(EngineError::InvalidAssetInput {
            path: ase_path.display().to_string(),
            reason: format!("invalid Aseprite asset key '{raw_key}'"),
        });
    }
    let bytes = std::fs::read(ase_path).map_err(|source| EngineError::Io {
        path: ase_path.to_path_buf(),
        source,
    })?;
    let _ = import_aseprite_bytes(&raw_key, &bytes, 128, 1.0, infer_semantic_group(&raw_key))?;
    let mut store = ProjectStore::open(project_root)?;
    let dest_rel = format!("assets/sources/{raw_key}.{ext}");
    store.atomic_write_bytes(&dest_rel, &bytes)?;
    let report = bake_project_sources(project_root)?;
    Ok((raw_key, report))
}

/// Imports a Tiled `.tmj` map directly into the active (or specified) scene document atomically.
pub fn import_tiled_into_scene(
    project_root: &Path,
    tmj_path: &Path,
    scene_rel_override: Option<&str>,
    tileset_key_override: Option<&str>,
    expected_revision: Option<u64>,
) -> EngineResult<(String, u64, usize)> {
    let mut store = ProjectStore::open(project_root)?;
    let proj = store.load_project()?;
    let scene_rel = match scene_rel_override {
        Some(r) => r.to_string(),
        None => proj
            .scenes
            .iter()
            .find(|s| s.name == proj.active_scene_name)
            .or_else(|| proj.scenes.first())
            .map(|s| s.scene_file.clone())
            .ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Schema,
                message: "project has no scenes".to_string(),
            })?,
    };
    let raw_tmj = std::fs::read_to_string(tmj_path).map_err(|source| EngineError::Io {
        path: tmj_path.to_path_buf(),
        source,
    })?;
    let mut doc = store.load_scene(&scene_rel)?;
    let inferred_tileset = tileset_key_override
        .map(str::to_string)
        .or_else(|| infer_tmj_tileset_key(&raw_tmj))
        .or_else(|| {
            if !doc.tilemap.tileset_key.is_empty() {
                Some(doc.tilemap.tileset_key.clone())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "default_tileset".to_string());
    let tilemap = import_tiled_json(&raw_tmj, &inferred_tileset, 1.0)?;
    let chunk_count = tilemap.chunks.len();
    doc.tilemap = tilemap;
    let new_rev = store.save_scene(&scene_rel, &mut doc, expected_revision)?;
    Ok((scene_rel, new_rev, chunk_count))
}

/// Packages a project into a deterministic `PPPAK v3` desktop distribution directory (`game.pppak`,
/// `build_manifest.json`, and `pppixel-player` binary).
pub fn build_desktop_bundle(
    project_root: &Path,
    out_dir: &Path,
    player_bin_override: Option<&Path>,
    allow_missing_player: bool,
) -> EngineResult<DesktopBuildReport> {
    let mut store = ProjectStore::open(project_root)?;
    let project = store.load_project()?;
    project.validate()?;

    let baked_bundle_abs = store.resolve("assets/baked/bundle.json")?;
    if !baked_bundle_abs.is_file() {
        return Err(EngineError::Validation {
            stage: ErrorStage::Baker,
            message: format!(
                "missing baked asset bundle '{}' — run `pppixel asset bake` before `build desktop`",
                baked_bundle_abs.display()
            ),
        });
    }

    let mut archive = PppakV3Archive::new();
    let mut rel_files = Vec::new();
    for top in ["project.json", "style.dna.json"] {
        if let Ok(p) = store.resolve(top) {
            if p.is_file() {
                rel_files.push(top.to_string());
            }
        }
    }
    for dir in ["scenes", "scripts", "assets/baked"] {
        if let Ok(abs) = store.resolve(dir) {
            if abs.is_dir() {
                let mut found = Vec::new();
                collect_all_files(&abs, &mut found)?;
                for f in found {
                    rel_files.push(rel_display(project_root, &f));
                }
            }
        }
    }
    rel_files.sort();
    rel_files.dedup();

    for rel in &rel_files {
        let bytes = store.read_bytes(rel)?;
        archive.insert(rel.clone(), bytes)?;
    }

    let pak_bytes = archive.to_bytes()?;
    let pak_sha256 = sha256_hex(&pak_bytes);

    std::fs::create_dir_all(out_dir).map_err(|source| EngineError::Io {
        path: out_dir.to_path_buf(),
        source,
    })?;
    let pak_path = out_dir.join("game.pppak");
    std::fs::write(&pak_path, &pak_bytes).map_err(|source| EngineError::Io {
        path: pak_path.clone(),
        source,
    })?;

    let exe_name = if cfg!(windows) {
        "pppixel-player.exe"
    } else {
        "pppixel-player"
    };
    let player_src = find_player_binary(player_bin_override, exe_name);
    let copied_player = match player_src {
        Some(candidate) => {
            let dst = out_dir.join(exe_name);
            std::fs::copy(&candidate, &dst).map_err(|source| EngineError::Io {
                path: dst.clone(),
                source,
            })?;
            Some(dst.display().to_string())
        }
        None if allow_missing_player => None,
        None => {
            return Err(EngineError::Validation {
                stage: ErrorStage::Store,
                message: format!(
                    "could not locate '{exe_name}' binary; build `pppixel-player` first or pass `--player-bin <path>`"
                ),
            });
        }
    };

    let report = DesktopBuildReport {
        out_dir: out_dir.display().to_string(),
        pak_path: pak_path.display().to_string(),
        pak_sha256,
        pak_bytes: pak_bytes.len(),
        entry_count: archive.entries.len(),
        player_binary_copied: copied_player,
    };
    let manifest_path = out_dir.join("build_manifest.json");
    let manifest_json = serde_json::to_string_pretty(&report)?;
    std::fs::write(&manifest_path, manifest_json).map_err(|source| EngineError::Io {
        path: manifest_path,
        source,
    })?;
    Ok(report)
}

fn infer_semantic_group(key: &str) -> SemanticGroup {
    let k = key.to_ascii_lowercase();
    if k.contains("tree") || k.contains("bush") || k.contains("foliage") || k.contains("leaf") {
        SemanticGroup::Foliage
    } else if k.contains("wood") || k.contains("tavern") || k.contains("crate") || k.contains("dock") {
        SemanticGroup::Wood
    } else if k.contains("stone") || k.contains("wall") || k.contains("rock") || k.contains("pillar") {
        SemanticGroup::Stone
    } else if k.contains("knight") || k.contains("sword") || k.contains("armor") || k.contains("iron") {
        SemanticGroup::Metal
    } else if k.contains("lantern") || k.contains("torch") || k.contains("fire") {
        SemanticGroup::EmissiveAccent
    } else {
        SemanticGroup::Default
    }
}

fn rel_display(root: &Path, path: &Path) -> String {
    let c_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let c_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    c_path
        .strip_prefix(&c_root)
        .unwrap_or(&c_path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_all_files(dir: &Path, out: &mut Vec<PathBuf>) -> EngineResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|source| EngineError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| EngineError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let p = entry.path();
        let meta = std::fs::symlink_metadata(&p).map_err(|source| EngineError::Io {
            path: p.clone(),
            source,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_all_files(&p, out)?;
        } else if meta.is_file() {
            out.push(p);
        }
    }
    Ok(())
}
fn is_sidecar_stem(stem: &str) -> bool {
    stem.ends_with("_normal")
        || stem.ends_with("_height")
        || stem.ends_with("_mat")
        || stem.ends_with("_emissive")
        || stem.ends_with("_canopy")
}

fn load_optional_sidecar(
    base_path: &Path,
    stem: &str,
    suffix: &str,
) -> EngineResult<Option<image::RgbaImage>> {
    let candidate = base_path.with_file_name(format!("{stem}{suffix}.png"));
    if !candidate.is_file() {
        return Ok(None);
    }
    let img = image::open(&candidate)
        .map_err(|err| EngineError::InvalidAssetInput {
            path: candidate.display().to_string(),
            reason: format!("failed to open Tier 1 sidecar '{suffix}': {err}"),
        })?
        .to_rgba8();
    Ok(Some(img))
}

fn estimate_asset_vram(compiled: &CompiledAsset25D) -> u64 {
    let bpp: u64 = match compiled.encoding {
        SurfaceEncoding::Indexed16 => 2 + 4 + 1,
        SurfaceEncoding::DirectRgba8 => 4 + 4 + 1,
    };
    let body_px = (compiled.body.atlas_rect.width as u64)
        .saturating_mul(compiled.body.atlas_rect.height as u64);
    let canopy_px = compiled
        .canopy
        .as_ref()
        .map(|c| (c.atlas_rect.width as u64).saturating_mul(c.atlas_rect.height as u64))
        .unwrap_or(0);
    body_px.saturating_add(canopy_px).saturating_mul(bpp)
}

fn infer_tmj_tileset_key(raw_tmj: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(raw_tmj).ok()?;
    let first = val.get("tilesets")?.as_array()?.first()?;
    if let Some(name) = first.get("name").and_then(|v| v.as_str()) {
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    if let Some(src) = first.get("source").and_then(|v| v.as_str()) {
        if let Some(stem) = Path::new(src).file_stem().and_then(|s| s.to_str()) {
            if !stem.is_empty() {
                return Some(stem.to_string());
            }
        }
    }
    None
}

fn find_player_binary(explicit: Option<&Path>, exe_name: &str) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.is_file().then(|| p.to_path_buf());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            let direct = bin_dir.join(exe_name);
            if direct.is_file() {
                return Some(direct);
            }
            if let Some(parent_dir) = bin_dir.parent() {
                let up = parent_dir.join(exe_name);
                if up.is_file() {
                    return Some(up);
                }
            }
        }
    }
    [
        PathBuf::from("target/release").join(exe_name),
        PathBuf::from("target/debug").join(exe_name),
    ]
    .into_iter()
    .find(|fallback| fallback.is_file())
}
