use std::path::PathBuf;

use image::{Rgba, RgbaImage};
use pppixel_baker::atlas::AtlasPageBuilder;
use pppixel_baker::gates::{
    render_cpu_25d_relight_preview, render_diagnostic_sheet, PreviewPointLight,
    PreviewSpritePlacement,
};
use pppixel_baker::pak::{PppakV3Archive, MAX_ENTRY_DECOMPRESSED_BYTES, PPPAK_MAGIC};
use pppixel_baker::swatch_pool::{append_surface_to_arena, build_compact_scene_pool};
use pppixel_baker::tier0_png::build_tier0_surface;
use pppixel_baker::tier1_import::{
    build_tier1_layered_relief, import_aseprite_bytes, import_ldtk_json, import_tiled_json,
};
use pppixel_baker::tier2_blueprint::{
    bake_tier2_blueprint, export_blueprint_guides, Blueprint25D, ElevationBand,
};
use pppixel_baker::{finalize_raw_asset, BakerConfig, FinalizeAssetInput};
use pppixel_core::{
    decode_oct_normal_rg8, AnimFrameEvent, Collider2D, EngineError, Facing8, SceneSwatchTable,
    SemanticGroup, SocketDef, StyleDnaV5, SurfaceEncoding, SwatchEntry, TileLayer, TimeOfDay,
};

/// Synthesizes a valid binary `.aseprite` file in memory (2 frames, 2 named layers `albedo` & `emissive`,
/// 2 animation tags `idle` & `attack`, and 1 slice `weapon_hand`) to empirically verify `asefile 0.3`.
fn build_minimal_valid_aseprite_bytes() -> Vec<u8> {
    fn push_ase_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    fn make_chunk(chunk_type: u16, body: &[u8]) -> Vec<u8> {
        let size = (6 + body.len()) as u32;
        let mut c = Vec::with_capacity(size as usize);
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&chunk_type.to_le_bytes());
        c.extend_from_slice(body);
        c
    }
    fn make_layer_chunk(name: &str) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&1u16.to_le_bytes()); // flags: visible
        body.extend_from_slice(&0u16.to_le_bytes()); // type: normal image layer
        body.extend_from_slice(&0u16.to_le_bytes()); // child level
        body.extend_from_slice(&0u16.to_le_bytes()); // default width
        body.extend_from_slice(&0u16.to_le_bytes()); // default height
        body.extend_from_slice(&0u16.to_le_bytes()); // blend mode: normal
        body.push(255u8); // opacity
        body.extend_from_slice(&[0u8; 3]); // reserved
        push_ase_str(&mut body, name);
        make_chunk(0x2004, &body)
    }
    fn make_raw_cel_chunk(layer_idx: u16, w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&layer_idx.to_le_bytes());
        body.extend_from_slice(&0i16.to_le_bytes()); // x
        body.extend_from_slice(&0i16.to_le_bytes()); // y
        body.push(255u8); // opacity
        body.extend_from_slice(&0u16.to_le_bytes()); // cel type: 0 = raw image
        body.extend_from_slice(&0i16.to_le_bytes()); // z-index
        body.extend_from_slice(&[0u8; 5]); // reserved
        body.extend_from_slice(&w.to_le_bytes());
        body.extend_from_slice(&h.to_le_bytes());
        body.extend_from_slice(rgba);
        make_chunk(0x2005, &body)
    }
    fn make_tags_chunk() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&2u16.to_le_bytes()); // 2 tags
        body.extend_from_slice(&[0u8; 8]); // reserved
        for (name, from, to) in [("idle", 0u16, 0u16), ("attack", 1u16, 1u16)] {
            body.extend_from_slice(&from.to_le_bytes());
            body.extend_from_slice(&to.to_le_bytes());
            body.push(0u8); // forward
            body.extend_from_slice(&0u16.to_le_bytes()); // repeat
            body.extend_from_slice(&[0u8; 6]);
            body.extend_from_slice(&[200, 100, 50, 0]); // tag color + extra byte
            push_ase_str(&mut body, name);
        }
        make_chunk(0x2018, &body)
    }
    fn make_slice_chunk() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_le_bytes()); // 1 key
        body.extend_from_slice(&0u32.to_le_bytes()); // flags
        body.extend_from_slice(&0u32.to_le_bytes()); // reserved
        push_ase_str(&mut body, "weapon_hand");
        body.extend_from_slice(&0u32.to_le_bytes()); // frame 0
        body.extend_from_slice(&10i32.to_le_bytes()); // x
        body.extend_from_slice(&12i32.to_le_bytes()); // y
        body.extend_from_slice(&4u32.to_le_bytes()); // w
        body.extend_from_slice(&4u32.to_le_bytes()); // h
        make_chunk(0x2022, &body)
    }
    fn make_frame(duration_ms: u16, chunks: &[Vec<u8>]) -> Vec<u8> {
        let chunk_bytes: usize = chunks.iter().map(Vec::len).sum();
        let frame_size = (16 + chunk_bytes) as u32;
        let mut f = Vec::with_capacity(frame_size as usize);
        f.extend_from_slice(&frame_size.to_le_bytes());
        f.extend_from_slice(&0xF1FAu16.to_le_bytes());
        f.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        f.extend_from_slice(&duration_ms.to_le_bytes());
        f.extend_from_slice(&[0u8; 2]);
        f.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        for c in chunks {
            f.extend_from_slice(c);
        }
        f
    }

    let (w, h) = (16u16, 20u16);
    let mut f0_albedo = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut f0_emissive = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut f1_albedo = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 2..19u16 {
        for x in 4..12u16 {
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            // Hero cloak + tunic + helmet
            let col = if y < 7 {
                [175, 185, 198, 255] // steel helm
            } else if y < 14 {
                [168, 58, 48, 255] // crimson cloak
            } else {
                [72, 62, 54, 255] // boots
            };
            f0_albedo[i..i + 4].copy_from_slice(&col);
            f1_albedo[i..i + 4].copy_from_slice(&col);
        }
    }
    // Glowing sword blade on attack frame & lantern buckle on emissive layer.
    for y in 7..14u16 {
        let i = ((y as usize) * (w as usize) + 13) * 4;
        f1_albedo[i..i + 4].copy_from_slice(&[240, 210, 120, 255]);
        f0_emissive[i..i + 4].copy_from_slice(&[220, 220, 220, 255]);
    }

    let frame0 = make_frame(
        120,
        &[
            make_layer_chunk("albedo"),
            make_layer_chunk("emissive"),
            make_raw_cel_chunk(0, w, h, &f0_albedo),
            make_raw_cel_chunk(1, w, h, &f0_emissive),
            make_tags_chunk(),
            make_slice_chunk(),
        ],
    );
    let frame1 = make_frame(75, &[make_raw_cel_chunk(0, w, h, &f1_albedo)]);

    let total_size = (128 + frame0.len() + frame1.len()) as u32;
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&total_size.to_le_bytes());
    header[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    header[6..8].copy_from_slice(&2u16.to_le_bytes()); // 2 frames
    header[8..10].copy_from_slice(&w.to_le_bytes());
    header[10..12].copy_from_slice(&h.to_le_bytes());
    header[12..14].copy_from_slice(&32u16.to_le_bytes()); // RGBA 32bpp
    header[14..18].copy_from_slice(&1u32.to_le_bytes()); // valid layer opacity
    header[18..20].copy_from_slice(&100u16.to_le_bytes()); // default speed
    header[32..34].copy_from_slice(&1u16.to_le_bytes()); // palette count
    header[34] = 1; // pixel w
    header[35] = 1; // pixel h

    let mut file = Vec::with_capacity(total_size as usize);
    file.extend_from_slice(&header);
    file.extend_from_slice(&frame0);
    file.extend_from_slice(&frame1);
    file
}

/// Synthesizes a clean de-lit harbor tavern AI 2D image + matching Tier 2 Blueprint with overhanging eaves.
fn build_harbor_tavern_tier2() -> (Blueprint25D, RgbaImage) {
    let bp = Blueprint25D {
        key: "harbor_tavern".to_string(),
        canvas_width: 96,
        canvas_height: 84,
        pivot_px: [48.0, 82.0],
        height_scale: 3.0,
        footprint_collider: Collider2D::Aabb {
            half_extents: [1.3, 0.7],
        },
        sockets: vec![SocketDef {
            name: "door_lantern".to_string(),
            offset_px: [0.0, -24.0],
            z_offset: 1.4,
        }],
        bands: vec![
            // Stone foundation + timber walls (`body`)
            ElevationBand {
                name: "stone_base".to_string(),
                x: 14,
                y: 56,
                width: 68,
                height: 26,
                base_h: 20,
                top_h: 72,
                material_id: 2,
                semantic_group: SemanticGroup::Stone,
                is_canopy: false,
                surface_profile: Default::default(),
            },
            ElevationBand {
                name: "timber_upper".to_string(),
                x: 16,
                y: 36,
                width: 64,
                height: 24,
                base_h: 72,
                top_h: 138,
                material_id: 1,
                semantic_group: SemanticGroup::Wood,
                is_canopy: false,
                surface_profile: Default::default(),
            },
            // Overhanging sloped roof eaves (`canopy` — triggers dither reveal when hero walks behind)
            ElevationBand {
                name: "roof_eaves".to_string(),
                x: 6,
                y: 10,
                width: 84,
                height: 36,
                base_h: 140,
                top_h: 245,
                material_id: 1,
                semantic_group: SemanticGroup::Wood,
                is_canopy: true,
                surface_profile: Default::default(),
            },
        ],
    };

    // Generate 2x resolution externally de-lit AI texture (192x168) to exercise virtual-pixel center resampling.
    let mut img = RgbaImage::from_pixel(192, 168, Rgba([0, 0, 0, 0]));
    for y in 0..168u32 {
        let vy = y / 2;
        for x in 0..192u32 {
            let vx = x / 2;
            if (6..90).contains(&vx) && (10..46).contains(&vy) {
                // Shingled terracotta roof (flat de-lit albedo with subtle tile variation)
                let shingle = if ((vx / 4) + (vy / 3)) % 2 == 0 { 10 } else { 0 };
                let trim = if vy >= 43 { 24 } else { 0 };
                img.put_pixel(
                    x,
                    y,
                    Rgba([
                        (142 + shingle - trim / 2).clamp(30, 220) as u8,
                        (66 + shingle / 2).clamp(30, 220) as u8,
                        (54 + shingle / 3).clamp(30, 220) as u8,
                        255,
                    ]),
                );
            } else if (16..80).contains(&vx) && (36..60).contains(&vy) {
                // Plaster + timber beams + warm window pane
                let is_beam = vx % 16 < 2 || vy == 36 || vy == 58;
                let is_window = (26..36).contains(&vx) && (44..54).contains(&vy);
                let col = if is_window {
                    [218, 174, 96, 255]
                } else if is_beam {
                    [102, 74, 52, 255]
                } else {
                    [184, 172, 152, 255]
                };
                img.put_pixel(x, y, Rgba(col));
            } else if (14..82).contains(&vx) && (56..82).contains(&vy) {
                // Stone foundation + wooden door
                let is_door = (42..54).contains(&vx) && (62..82).contains(&vy);
                let block = if ((vx / 6) + (vy / 4)) % 2 == 0 { 8 } else { 0 };
                let col = if is_door {
                    [98, 68, 44, 255]
                } else {
                    [116 + block, 118 + block, 122 + block, 255]
                };
                img.put_pixel(x, y, Rgba(col));
            }
        }
    }
    (bp, img)
}

#[test]
fn tier0_tier1_tier2_determinism_and_gate1_visual_acceptance() {
    // 1. Tier 0 determinism
    let mut prop = RgbaImage::from_pixel(24, 24, Rgba([0, 0, 0, 0]));
    for y in 4..22 {
        for x in 5..19 {
            prop.put_pixel(x, y, Rgba([130, 100, 72, 255]));
        }
    }
    let cfg = BakerConfig::default();
    let run_tier0 = || {
        let (surf, col) = build_tier0_surface(&prop, 128, SemanticGroup::Wood, 1, 1.2, 32.0).unwrap();
        let mut pool = SceneSwatchTable::new();
        let mut atlas = AtlasPageBuilder::new(512);
        finalize_raw_asset(
            FinalizeAssetInput {
                key: "barrel".into(),
                raw_source_for_gates: Some(&prop),
                body_raw: &surf,
                canopy_raw: None,
                collider: col,
                sockets: vec![],
                anim_set: None,
            },
            &cfg,
            &mut pool,
            &mut atlas,
        )
        .unwrap()
    };
    let b1 = run_tier0();
    let b2 = run_tier0();
    assert_eq!(b1.compiled.content_sha256, b2.compiled.content_sha256);

    // 2. Tier 1B 26-neighbor layered relief normal check
    let mut layers = Vec::new();
    for z in 0..4u32 {
        let mut l = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 0]));
        let pad = z;
        for y in (2 + pad)..(14 - pad) {
            for x in (2 + pad)..(14 - pad) {
                l.put_pixel(x, y, Rgba([150, 140, 130, 255]));
            }
        }
        layers.push(l);
    }
    let (rel_body, rel_canopy) =
        build_tier1_layered_relief(&layers, Some(2), 128, 2.0, SemanticGroup::Stone).unwrap();
    assert!(rel_body.height_u8.iter().any(|&h| h > 0));
    assert!(rel_canopy.is_some());
    let top_n = decode_oct_normal_rg8(rel_canopy.as_ref().unwrap().normal_rg[8 * 16 + 8]);
    assert!(top_n.z > 0.85, "top center normal should face upward, got {top_n:?}");

    // 3. Tier 1C real binary Aseprite import verification (empirically verifies `asefile 0.3`)
    let ase_bytes = build_minimal_valid_aseprite_bytes();
    let hero = import_aseprite_bytes("hero_knight", &ase_bytes, 128, 1.4, SemanticGroup::ArmorAlly)
        .expect("real binary aseprite must parse");
    assert_eq!(hero.frames.len(), 2);
    assert!(hero.anim_set.clips.contains_key("idle"));
    assert!(hero.anim_set.clips.contains_key("attack"));
    assert_eq!(hero.sockets.len(), 1);
    assert_eq!(hero.sockets[0].name, "weapon_hand");
    assert_eq!(hero.anim_set.clips["attack"].tracks.values().next().unwrap()[0].duration_ms, 75);

    // 4. Tier 2 Blueprint + guide export + byte-identical baking + body/canopy split
    let (tavern_bp, tavern_ai_img) = build_harbor_tavern_tier2();
    let (h_guide, s_guide) = export_blueprint_guides(&tavern_bp).unwrap();
    assert_eq!(h_guide.dimensions(), (96, 84));
    assert_eq!(s_guide.dimensions(), (96, 84));

    let run_tier2 = || {
        let (t_body, t_canopy) = bake_tier2_blueprint(&tavern_bp, &tavern_ai_img, 128).unwrap();
        assert!(t_canopy.is_some(), "tavern roof must split into canopy");
        let mut pool = SceneSwatchTable::new();
        let mut atlas = AtlasPageBuilder::new(512);
        let baked = finalize_raw_asset(
            FinalizeAssetInput {
                key: tavern_bp.key.clone(),
                raw_source_for_gates: Some(&tavern_ai_img),
                body_raw: &t_body,
                canopy_raw: t_canopy.as_ref(),
                collider: tavern_bp.footprint_collider,
                sockets: tavern_bp.sockets.clone(),
                anim_set: None,
            },
            &cfg,
            &mut pool,
            &mut atlas,
        )
        .unwrap();
        (baked, t_body, t_canopy.unwrap())
    };
    let (t1, t_body, t_canopy) = run_tier2();
    let (t2, _, _) = run_tier2();
    assert_eq!(t1.compiled.content_sha256, t2.compiled.content_sha256);

    // 5. SwatchPool Publish compact dedup vs Dev Arena incremental append
    let pub_pool = build_compact_scene_pool(&[&t_body, &t_canopy, &hero.frames[0]], 128, 0.01).unwrap();
    assert!(pub_pool.swatch_table.len() > 5);
    let mut dev_pool = pub_pool.swatch_table.clone();
    let (_, dirty_range) = append_surface_to_arena(&mut dev_pool, &hero.frames[1], 128, 0.01).unwrap();
    assert!(dirty_range.end >= dirty_range.start);

    // 6. Export Gate 1 CPU 2.5D relighting acceptance image (Tier 2 building + Tier 1 Aseprite hero)
    let style = StyleDnaV5 {
        time_of_day: TimeOfDay::Dusk,
        ..Default::default()
    };
    let preview = render_cpu_25d_relight_preview(
        240,
        150,
        112,
        &style,
        &[
            PreviewSpritePlacement {
                body: &t_body,
                canopy: Some(&t_canopy),
                dst_x: 72,
                dst_y: 18,
                base_z: 0.1,
                is_hero: false,
            },
            // Place hero in front of tavern doorway on the cobble plaza (same virtual pixel density & relighting).
            PreviewSpritePlacement {
                body: &hero.frames[1],
                canopy: None,
                dst_x: 112,
                dst_y: 88,
                base_z: 0.1,
                is_hero: false,
            },
            // Place second hero under left overhanging eaves to demonstrate canopy Bayer 4x4 dither reveal.
            PreviewSpritePlacement {
                body: &hero.frames[0],
                canopy: None,
                dst_x: 76,
                dst_y: 42,
                base_z: 0.1,
                is_hero: true,
            },
        ],
        &[
            PreviewPointLight {
                x: 118.0,
                y: 80.0,
                z: 1.6,
                color_rgb: [1.0, 0.72, 0.32],
                radius: 72.0,
                intensity: 1.35,
            },
            PreviewPointLight {
                x: 68.0,
                y: 102.0,
                z: 0.9,
                color_rgb: [0.45, 0.82, 1.0],
                radius: 54.0,
                intensity: 0.85,
            },
        ],
    );
    let diag = render_diagnostic_sheet(&t_body, Some(&t_canopy), Some(tavern_bp.footprint_collider));
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let _ = std::fs::create_dir_all(&out_dir);
    preview
        .save(out_dir.join("gate1_acceptance_relight.png"))
        .expect("save gate1 relight acceptance png");
    diag.save(out_dir.join("gate1_tavern_diagnostics.png"))
        .expect("save gate1 diagnostic png");
}

#[test]
fn quality_gates_reject_bad_assets_and_vram_overflow() {
    // Semi-transparent alpha fringe -> must fail AlphaFringeGate
    let mut bad_fringe = RgbaImage::from_pixel(16, 16, Rgba([120, 120, 120, 64]));
    bad_fringe.put_pixel(8, 8, Rgba([120, 120, 120, 255]));
    let (surf, col) =
        build_tier0_surface(&bad_fringe, 128, SemanticGroup::Stone, 2, 1.0, 32.0).unwrap();
    let cfg = BakerConfig::default();
    let mut pool = SceneSwatchTable::new();
    let mut atlas = AtlasPageBuilder::new(256);
    let err = finalize_raw_asset(
        FinalizeAssetInput {
            key: "bad_fringe".into(),
            raw_source_for_gates: Some(&bad_fringe),
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut pool,
        &mut atlas,
    )
    .unwrap_err();
    assert_eq!(err.error_code(), "E_QUALITY_GATE_FAILED");
    assert!(err.to_string().contains("AlphaFringeGate"));

    // Extreme lighting contrast (half pitch black, half pure white) -> fails LightingVarianceGate
    let mut bad_lit = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 255]));
    for y in 0..16 {
        for x in 8..16 {
            bad_lit.put_pixel(x, y, Rgba([255, 255, 255, 255]));
        }
    }
    let (surf2, col2) =
        build_tier0_surface(&bad_lit, 128, SemanticGroup::Stone, 2, 1.0, 32.0).unwrap();
    let err2 = finalize_raw_asset(
        FinalizeAssetInput {
            key: "bad_lit".into(),
            raw_source_for_gates: Some(&bad_lit),
            body_raw: &surf2,
            canopy_raw: None,
            collider: col2,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut pool,
        &mut atlas,
    )
    .unwrap_err();
    assert!(err2.to_string().contains("LightingVarianceGate"));

    // Tight VRAM budget -> fails VramBudgetGate
    let mut clean = RgbaImage::from_pixel(16, 16, Rgba([130, 120, 110, 255]));
    clean.put_pixel(0, 0, Rgba([132, 122, 112, 255]));
    let (surf3, col3) =
        build_tier0_surface(&clean, 128, SemanticGroup::Stone, 2, 1.0, 32.0).unwrap();
    let tiny_cfg = BakerConfig {
        vram_budget_bytes: 1024,
        encoding: SurfaceEncoding::DirectRgba8,
        ..Default::default()
    };
    let err3 = finalize_raw_asset(
        FinalizeAssetInput {
            key: "vram_over".into(),
            raw_source_for_gates: Some(&clean),
            body_raw: &surf3,
            canopy_raw: None,
            collider: col3,
            sockets: vec![],
            anim_set: None,
        },
        &tiny_cfg,
        &mut pool,
        &mut atlas,
    )
    .unwrap_err();
    assert!(err3.to_string().contains("VramBudgetGate"));
}

#[test]
fn tiled_and_ldtk_multilayer_import() {
    let tiled = r#"{
        "width": 4, "height": 4,
        "layers": [
            { "name": "Ground", "data": [1,1,1,1, 1,1,1,1, 1,1,1,1, 1,1,1,1] },
            { "name": "Body", "data": [0,0,0,0, 0,3,0,0, 0,0,0,0, 0,0,0,0] },
            { "name": "Overhang", "data": [0,5,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0] },
            { "name": "Collision", "data": [0,0,0,0, 0,0,1,0, 0,0,0,0, 0,0,0,0] }
        ]
    }"#;
    let tmap = import_tiled_json(tiled, "harbor_ts", 1.0).unwrap();
    assert_eq!(tmap.get_tile(TileLayer::Ground, 0, 0), 1);
    assert_eq!(tmap.get_tile(TileLayer::Body, 1, 1), 3);
    assert_eq!(tmap.get_tile(TileLayer::Overhang, 1, 0), 5);
    assert!(tmap.move_cost(2, 1, None, None).is_none());

    let ldtk = r#"{
        "levels": [{
            "layerInstances": [
                { "__identifier": "Ground", "__cWid": 4, "__cHei": 4, "__gridSize": 16, "gridTiles": [{ "px": [16, 32], "t": 0 }] },
                { "__identifier": "Collision", "__cWid": 4, "__cHei": 4, "__gridSize": 16, "intGridCsv": [0,0,0,0, 0,1,0,0, 0,0,0,0, 0,0,0,0] }
            ]
        }]
    }"#;
    let lmap = import_ldtk_json(ldtk, 0, "ldtk_ts", 1.0).unwrap();
    assert_eq!(lmap.get_tile(TileLayer::Ground, 1, 2), 1);
    assert!(lmap.move_cost(1, 1, None, None).is_none());
}

#[test]
fn pppak_v3_deterministic_zstd_roundtrip_and_v2_fail_fast() {
    let mut pak = PppakV3Archive::new();
    pak.insert("scenes/harbor.scene.json", b"{\"schema_version\":4}".to_vec())
        .unwrap();
    pak.insert("assets/tavern.bin", vec![0xAB; 4096]).unwrap();

    let bytes_a = pak.to_bytes().unwrap();
    let bytes_b = pak.to_bytes().unwrap();
    assert_eq!(bytes_a, bytes_b, "PPPAK v3 Zstd encoding must be byte-deterministic");
    assert!(bytes_a.len() < 4096, "Zstd compression must shrink repetitive payload");

    let decoded = PppakV3Archive::from_bytes(&bytes_a).unwrap();
    assert_eq!(decoded.entries["assets/tavern.bin"], vec![0xAB; 4096]);

    // Legacy PPPAK v2 header must fail fast with E_INCOMPATIBLE_ARCHIVE.
    let mut legacy_v2 = Vec::new();
    legacy_v2.extend_from_slice(&PPPAK_MAGIC);
    legacy_v2.extend_from_slice(&2u32.to_le_bytes());
    let err = PppakV3Archive::from_bytes(&legacy_v2).unwrap_err();
    assert_eq!(err.error_code(), "E_INCOMPATIBLE_ARCHIVE");
    assert!(matches!(
        err,
        EngineError::IncompatibleArchiveVersion {
            found: 2,
            expected: 3
        }
    ));

    // Path traversal inside archive must be rejected.
    assert!(pak.insert("../escape.txt", b"bad".to_vec()).is_err());
    assert!(pak.insert(".", b"bad".to_vec()).is_err());
    assert!(pak.insert("./", b"bad".to_vec()).is_err());
    assert!(pak.insert("/etc/passwd", b"bad".to_vec()).is_err());
    assert!(pak.insert("a//b.bin", b"bad".to_vec()).is_err());
}

#[test]
fn round1_review_regressions_baker_hardening() {
    // 1. content_sha256 must be independent of SceneSwatchTable slot indices and sensitive to metadata.
    let mut img = RgbaImage::from_pixel(16, 16, Rgba([130, 110, 95, 255]));
    img.put_pixel(3, 3, Rgba([140, 120, 100, 255]));
    let (surf, col) = build_tier0_surface(&img, 128, SemanticGroup::Wood, 1, 1.0, 32.0).unwrap();
    let cfg = BakerConfig::default();

    let mut empty_pool = SceneSwatchTable::new();
    let mut atlas1 = AtlasPageBuilder::new(256);
    let out_empty = finalize_raw_asset(
        FinalizeAssetInput {
            key: "crate".into(),
            raw_source_for_gates: Some(&img),
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut empty_pool,
        &mut atlas1,
    )
    .unwrap();

    let mut prefilled_pool = SceneSwatchTable::new();
    for v in 10u8..30 {
        prefilled_pool
            .alloc_or_find(SwatchEntry::matte([v, v * 2, v * 3], SemanticGroup::Stone), 0.0)
            .unwrap();
    }
    let mut atlas2 = AtlasPageBuilder::new(256);
    let out_prefilled = finalize_raw_asset(
        FinalizeAssetInput {
            key: "crate".into(),
            raw_source_for_gates: Some(&img),
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut prefilled_pool,
        &mut atlas2,
    )
    .unwrap();
    assert_eq!(
        out_empty.compiled.content_sha256, out_prefilled.compiled.content_sha256,
        "content_sha256 must not depend on mutable SceneSwatchTable slot indices"
    );

    let mut atlas3 = AtlasPageBuilder::new(256);
    let out_diff_meta = finalize_raw_asset(
        FinalizeAssetInput {
            key: "crate".into(),
            raw_source_for_gates: Some(&img),
            body_raw: &surf,
            canopy_raw: None,
            collider: Collider2D::Circle { radius: 9.0 },
            sockets: vec![SocketDef {
                name: "top".into(),
                offset_px: [0.0, -8.0],
                z_offset: 1.0,
            }],
            anim_set: None,
        },
        &cfg,
        &mut prefilled_pool,
        &mut atlas3,
    )
    .unwrap();
    assert_ne!(out_empty.compiled.content_sha256, out_diff_meta.compiled.content_sha256);

    // 2. MixelAlignmentGate must reject fractional (1x, 2x) non-integer misaligned downscale (e.g. 24x24 -> 16x16).
    let mut mixel_src = RgbaImage::new(24, 24);
    for y in 0..24 {
        for x in 0..24 {
            let c = if (x + y) % 2 == 0 {
                [230, 230, 230, 255]
            } else {
                [20, 20, 20, 255]
            };
            mixel_src.put_pixel(x, y, Rgba(c));
        }
    }
    let err_mixel = finalize_raw_asset(
        FinalizeAssetInput {
            key: "mixel_bad".into(),
            raw_source_for_gates: Some(&mixel_src),
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut empty_pool,
        &mut atlas1,
    )
    .unwrap_err();
    assert_eq!(err_mixel.error_code(), "E_QUALITY_GATE_FAILED");
    assert!(err_mixel.to_string().contains("MixelAlignmentGate"));

    // 3. Cumulative arena dirty_range across multiple appends before GPU upload.
    let mut arena = SceneSwatchTable::new();
    arena.mark_uploaded();
    let s1 = build_tier0_surface(
        &RgbaImage::from_pixel(4, 4, Rgba([10, 20, 30, 255])),
        128,
        SemanticGroup::Wood,
        1,
        1.0,
        32.0,
    )
    .unwrap()
    .0;
    let s2 = build_tier0_surface(
        &RgbaImage::from_pixel(4, 4, Rgba([200, 180, 160, 255])),
        128,
        SemanticGroup::Stone,
        2,
        1.0,
        32.0,
    )
    .unwrap()
    .0;
    let (_, r1) = append_surface_to_arena(&mut arena, &s1, 128, 0.0).unwrap();
    let (_, r2) = append_surface_to_arena(&mut arena, &s2, 128, 0.0).unwrap();
    assert_eq!(r1, 1..2);
    assert_eq!(r2, 2..3);
    assert_eq!(arena.dirty_range(), 1..3);
    arena.mark_uploaded();
    assert_eq!(arena.dirty_range(), 3..3);

    // 4. Zero-dimension rejection across Tier 1/2 & AtlasPageBuilder + encoding-segregated VRAM accounting.
    let empty_img = RgbaImage::new(0, 0);
    assert!(pppixel_baker::tier1_import::build_tier1_sidecar(&pppixel_baker::tier1_import::SidecarInputs {
        albedo: &empty_img,
        normal: None,
        height: None,
        material: None,
        emissive: None,
        canopy_mask: None,
        canopy_artwork: None,
        alpha_threshold: 128,
        height_scale: 1.0,
        default_group: SemanticGroup::Default,
    })
    .is_err());
    assert!(
        build_tier1_layered_relief(std::slice::from_ref(&empty_img), None, 128, 1.0, SemanticGroup::Wood)
            .is_err()
    );
    let (bp, _) = build_harbor_tavern_tier2();
    assert!(bake_tier2_blueprint(&bp, &empty_img, 128).is_err());

    // Atlas encoding segregation (Indexed16 = 7 B/px, DirectRgba8 = 9 B/px) & spillover/overflow.
    let mut seg_atlas = AtlasPageBuilder::new(128);
    let direct_cfg = BakerConfig {
        encoding: SurfaceEncoding::DirectRgba8,
        ..Default::default()
    };
    let _ = finalize_raw_asset(
        FinalizeAssetInput {
            key: "idx_item".into(),
            raw_source_for_gates: None,
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &cfg,
        &mut empty_pool,
        &mut seg_atlas,
    )
    .unwrap();
    let _ = finalize_raw_asset(
        FinalizeAssetInput {
            key: "rgba_item".into(),
            raw_source_for_gates: None,
            body_raw: &surf,
            canopy_raw: None,
            collider: col,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut empty_pool,
        &mut seg_atlas,
    )
    .unwrap();
    assert_eq!(seg_atlas.pages.len(), 2);
    assert_eq!(seg_atlas.pages[0].vram_bytes(), 128 * 128 * 7);
    assert_eq!(seg_atlas.pages[1].vram_bytes(), 128 * 128 * 9);

    // 5. Tiled mismatched layer length error & LDtk entities-first / autoLayerTiles / negative px.
    let bad_tiled = r#"{ "width": 4, "height": 4, "layers": [{ "name": "Ground", "data": [1,2,3] }] }"#;
    assert!(import_tiled_json(bad_tiled, "ts", 1.0).is_err());

    let ldtk_auto = r#"{
        "levels": [{
            "layerInstances": [
                { "__identifier": "Entities", "__cWid": 0, "__cHei": 0, "__gridSize": 16 },
                { "__identifier": "Ground", "__cWid": 4, "__cHei": 4, "__gridSize": 16, "autoLayerTiles": [{ "px": [16, 16], "t": 0 }, { "px": [-16, 0], "t": 2 }] }
            ]
        }]
    }"#;
    let lmap = import_ldtk_json(ldtk_auto, 0, "ts", 1.0).unwrap();
    assert_eq!(lmap.width, 4);
    assert_eq!(lmap.get_tile(TileLayer::Ground, 1, 1), 1);
    assert_eq!(lmap.get_tile(TileLayer::Ground, 0, 0), 0); // negative px mapped via div_euclid to (-1,0), out of bounds

    // 6. PPPAK v3 security & corruption checks (bomb mismatch, trailing bytes, SHA tamper, duplicate entry, bad magic).
    let mut pak = PppakV3Archive::new();
    pak.insert("a.bin", vec![0x55; 8192]).unwrap();
    let valid = pak.to_bytes().unwrap();

    // Trailing bytes rejected
    let mut trailing = valid.clone();
    trailing.push(0xFF);
    assert!(PppakV3Archive::from_bytes(&trailing).is_err());

    // Bad magic rejected
    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(PppakV3Archive::from_bytes(&bad_magic).is_err());

    // Truncated EOF rejected
    assert!(PppakV3Archive::from_bytes(&valid[..valid.len() - 4]).is_err());

    // SHA-256 tamper rejected
    let mut tampered = valid.clone();
    let last_idx = tampered.len() - 1;
    tampered[last_idx] ^= 0x01;
    assert!(PppakV3Archive::from_bytes(&tampered).is_err());

    // Crafted decompression bomb: lie in `raw_len` header (declare 32 bytes while Zstd stream expands to 8192 bytes)
    let mut bomb = valid.clone();
    // Locate raw_len (8192u64 LE) and overwrite with 32u64 LE
    let needle = 8192u64.to_le_bytes();
    let pos = bomb.windows(8).position(|w| w == needle).unwrap();
    bomb[pos..pos + 8].copy_from_slice(&32u64.to_le_bytes());
    assert!(PppakV3Archive::from_bytes(&bomb).is_err());

    // 7. Aseprite full layer contract: normal override + independent dark canopy + hitbox events + multi-key Slice.
    let ase_full = build_full_contract_aseprite();
    let imported = import_aseprite_bytes("knight", &ase_full, 128, 1.5, SemanticGroup::ArmorAlly).unwrap();
    assert!(imported.canopy_frames[0].is_some(), "independent canopy layer must be preserved");
    let canopy0 = imported.canopy_frames[0].as_ref().unwrap();
    // Canopy pixel at (1,1) where albedo is transparent & color is dark RGB [24, 32, 48] must survive intact!
    assert_eq!(canopy0.albedo_rgba[8 + 1], [24, 32, 48, 255]);
    // Normal layer override at (4,4) pointing +X [255, 128, 128]
    let n_decoded = decode_oct_normal_rg8(imported.frames[0].normal_rg[4 * 8 + 4]);
    assert!(n_decoded.x > 0.85, "normal layer override must apply, got {n_decoded:?}");
    // Hitbox events: frame 0 enables hitbox, frame 1 disables hitbox
    let clip = &imported.anim_set.clips["slash"];
    let track = &clip.tracks[&Facing8::South];
    assert!(matches!(
        track[0].events.first(),
        Some(AnimFrameEvent::EnableHitbox { .. })
    ));
    assert!(matches!(
        track[1].events.first(),
        Some(AnimFrameEvent::DisableHitbox)
    ));
    // Animated Slice socket moves between frame 0 and frame 1
    assert_ne!(
        track[0].sockets["blade_tip"].offset_px,
        track[1].sockets["blade_tip"].offset_px
    );
}

fn build_full_contract_aseprite() -> Vec<u8> {
    fn push_ase_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    fn make_chunk(chunk_type: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(&((6 + data.len()) as u32).to_le_bytes());
        out.extend_from_slice(&chunk_type.to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn make_layer(name: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.push(255);
        b.extend_from_slice(&[0u8; 3]);
        push_ase_str(&mut b, name);
        make_chunk(0x2004, &b)
    }
    fn make_cel(layer_idx: u16, w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&layer_idx.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.push(255);
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.extend_from_slice(&[0u8; 5]);
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b.extend_from_slice(rgba);
        make_chunk(0x2005, &b)
    }
    fn make_frame(dur: u16, chunks: &[Vec<u8>]) -> Vec<u8> {
        let cbytes: usize = chunks.iter().map(Vec::len).sum();
        let fsize = (16 + cbytes) as u32;
        let mut f = Vec::with_capacity(fsize as usize);
        f.extend_from_slice(&fsize.to_le_bytes());
        f.extend_from_slice(&0xF1FAu16.to_le_bytes());
        f.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        f.extend_from_slice(&dur.to_le_bytes());
        f.extend_from_slice(&[0u8; 2]);
        f.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        for c in chunks {
            f.extend_from_slice(c);
        }
        f
    }

    let (w, h) = (8u16, 8u16);
    let mut albedo = vec![0u8; 8 * 8 * 4];
    let mut normal = vec![0u8; 8 * 8 * 4];
    let mut canopy = vec![0u8; 8 * 8 * 4];
    let mut hitbox0 = vec![0u8; 8 * 8 * 4];
    let hitbox1 = vec![0u8; 8 * 8 * 4];

    // Albedo body at (3..6, 3..6)
    for y in 3..6usize {
        for x in 3..6usize {
            let i = (y * 8 + x) * 4;
            albedo[i..i + 4].copy_from_slice(&[140, 130, 120, 255]);
            normal[i..i + 4].copy_from_slice(&[255, 128, 128, 255]); // +X normal
        }
    }
    // Independent dark canopy pixel at (1, 1) where albedo is transparent!
    canopy[(8 + 1) * 4..(8 + 1) * 4 + 4].copy_from_slice(&[24, 32, 48, 255]);
    // Hitbox active on frame 0 at (5..7, 3..5)
    for y in 3..5usize {
        for x in 5..7usize {
            let i = (y * 8 + x) * 4;
            hitbox0[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
    }

    // Tag "slash" frames 0..=1
    let mut tag_b = Vec::new();
    tag_b.extend_from_slice(&1u16.to_le_bytes());
    tag_b.extend_from_slice(&[0u8; 8]);
    tag_b.extend_from_slice(&0u16.to_le_bytes());
    tag_b.extend_from_slice(&1u16.to_le_bytes());
    tag_b.push(0);
    tag_b.extend_from_slice(&0u16.to_le_bytes());
    tag_b.extend_from_slice(&[0u8; 6]);
    tag_b.extend_from_slice(&[255, 255, 255, 0]);
    push_ase_str(&mut tag_b, "slash");
    let tags_chunk = make_chunk(0x2018, &tag_b);

    // 2-key animated slice "blade_tip" (moves from (2,2) at frame 0 to (6,4) at frame 1)
    let mut slice_b = Vec::new();
    slice_b.extend_from_slice(&2u32.to_le_bytes()); // 2 keys
    slice_b.extend_from_slice(&0u32.to_le_bytes()); // flags
    slice_b.extend_from_slice(&0u32.to_le_bytes()); // reserved
    push_ase_str(&mut slice_b, "blade_tip");
    // Key 0: frame 0
    slice_b.extend_from_slice(&0u32.to_le_bytes());
    slice_b.extend_from_slice(&2i32.to_le_bytes());
    slice_b.extend_from_slice(&2i32.to_le_bytes());
    slice_b.extend_from_slice(&2u32.to_le_bytes());
    slice_b.extend_from_slice(&2u32.to_le_bytes());
    // Key 1: frame 1
    slice_b.extend_from_slice(&1u32.to_le_bytes());
    slice_b.extend_from_slice(&6i32.to_le_bytes());
    slice_b.extend_from_slice(&4i32.to_le_bytes());
    slice_b.extend_from_slice(&2u32.to_le_bytes());
    slice_b.extend_from_slice(&2u32.to_le_bytes());
    let slice_chunk = make_chunk(0x2022, &slice_b);

    let f0 = make_frame(
        80,
        &[
            make_layer("albedo"),
            make_layer("normal"),
            make_layer("canopy"),
            make_layer("hitbox"),
            make_cel(0, w, h, &albedo),
            make_cel(1, w, h, &normal),
            make_cel(2, w, h, &canopy),
            make_cel(3, w, h, &hitbox0),
            tags_chunk,
            slice_chunk,
        ],
    );
    let f1 = make_frame(
        80,
        &[
            make_cel(0, w, h, &albedo),
            make_cel(1, w, h, &normal),
            make_cel(2, w, h, &canopy),
            make_cel(3, w, h, &hitbox1),
        ],
    );

    let total_size = (128 + f0.len() + f1.len()) as u32;
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&total_size.to_le_bytes());
    header[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    header[6..8].copy_from_slice(&2u16.to_le_bytes());
    header[8..10].copy_from_slice(&w.to_le_bytes());
    header[10..12].copy_from_slice(&h.to_le_bytes());
    header[12..14].copy_from_slice(&32u16.to_le_bytes());
    header[14..18].copy_from_slice(&1u32.to_le_bytes());
    header[18..20].copy_from_slice(&100u16.to_le_bytes());
    header[32..34].copy_from_slice(&1u16.to_le_bytes());
    header[34] = 1;
    header[35] = 1;

    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&header);
    out.extend_from_slice(&f0);
    out.extend_from_slice(&f1);
    out
}

#[test]
fn round2_review_regressions_baker_hardening() {
    // 1. Multi-tag Aseprite hitbox isolation + looping wrap-around + invalid tag from > to rejection.
    let multi_tag_ase = build_multi_tag_hitbox_aseprite(false);
    let imported =
        import_aseprite_bytes("hero_tags", &multi_tag_ase, 128, 1.5, SemanticGroup::ArmorAlly)
            .unwrap();
    let attack_track = &imported.anim_set.clips["attack"].tracks[&Facing8::South];
    // Frame 0 (no hitbox) receives DisableHitbox on looping wrap-around from frame 1 (active hitbox).
    assert!(matches!(
        attack_track[0].events.as_slice(),
        [AnimFrameEvent::DisableHitbox]
    ));
    assert!(matches!(
        attack_track[1].events.as_slice(),
        [AnimFrameEvent::EnableHitbox { .. }]
    ));
    // Unrelated tag "idle" (frames 2..=3, no hitbox) must NOT inherit DisableHitbox from "attack".
    let idle_track = &imported.anim_set.clips["idle"].tracks[&Facing8::South];
    assert!(
        idle_track[0].events.is_empty(),
        "idle frame 0 must not receive leaked DisableHitbox, got {:?}",
        idle_track[0].events
    );
    assert!(idle_track[1].events.is_empty());

    let bad_tag_ase = build_multi_tag_hitbox_aseprite(true);
    let bad_tag_err =
        import_aseprite_bytes("bad_tag", &bad_tag_ase, 128, 1.5, SemanticGroup::ArmorAlly)
            .unwrap_err();
    assert_eq!(bad_tag_err.error_code(), "E_INVALID_ASSET_INPUT");

    // 2. alpha_threshold == 0 preserves alpha == 0 transparency across Tier 0/1/2 & AlphaMask.
    let mut zero_thresh_img = RgbaImage::from_pixel(4, 4, Rgba([90, 80, 70, 0]));
    zero_thresh_img.put_pixel(1, 1, Rgba([120, 140, 160, 1]));
    let (t0_surf, t0_col) =
        build_tier0_surface(&zero_thresh_img, 0, SemanticGroup::Wood, 1, 1.0, 16.0).unwrap();
    assert_eq!(t0_surf.albedo_rgba[0][3], 0);
    assert_eq!(t0_surf.albedo_rgba[4 + 1][3], 255);
    let t0_mask = t0_surf.build_alpha_mask(0);
    assert!(!t0_mask.is_opaque(0, 0));
    assert!(t0_mask.is_opaque(1, 1));

    let (t1_surf, _) = build_tier1_layered_relief(
        std::slice::from_ref(&zero_thresh_img),
        None,
        0,
        1.0,
        SemanticGroup::Wood,
    )
    .unwrap();
    assert_eq!(t1_surf.albedo_rgba[0][3], 0);
    assert_eq!(t1_surf.albedo_rgba[4 + 1][3], 255);

    let bp = Blueprint25D {
        key: "bp_zero".into(),
        canvas_width: 4,
        canvas_height: 4,
        pivot_px: [2.0, 3.0],
        height_scale: 1.0,
        footprint_collider: Collider2D::Aabb {
            half_extents: [0.25, 0.25],
        },
        bands: vec![ElevationBand {
            name: "wall".into(),
            x: 0,
            y: 0,
            width: 4,
            height: 4,
            base_h: 40,
            top_h: 200,
            is_canopy: false,
            semantic_group: SemanticGroup::Stone,
            material_id: 1,
            surface_profile: Default::default(),
        }],
        sockets: vec![],
    };
    let (t2_body, _) = bake_tier2_blueprint(&bp, &zero_thresh_img, 0).unwrap();
    assert_eq!(t2_body.albedo_rgba[0][3], 0);
    assert_eq!(t2_body.albedo_rgba[4 + 1][3], 255);

    // 3. finalize_raw_asset rolls back swatch_table and atlas atomically on VramBudgetGate / AtlasOverflow.
    let mut pool = SceneSwatchTable::new();
    pool.mark_uploaded();
    let mut atlas = AtlasPageBuilder::new(128);
    let tiny_budget_cfg = BakerConfig {
        alpha_threshold: 0,
        vram_budget_bytes: 1024,
        ..Default::default()
    };
    let vram_err = finalize_raw_asset(
        FinalizeAssetInput {
            key: "over_budget".into(),
            raw_source_for_gates: None,
            body_raw: &t0_surf,
            canopy_raw: None,
            collider: t0_col,
            sockets: vec![],
            anim_set: None,
        },
        &tiny_budget_cfg,
        &mut pool,
        &mut atlas,
    )
    .unwrap_err();
    assert_eq!(vram_err.error_code(), "E_QUALITY_GATE_FAILED");
    assert_eq!(pool.len(), 1, "swatch_table must roll back on VramBudgetGate");
    assert_eq!(pool.dirty_range(), 1..1);
    assert!(atlas.pages.is_empty(), "atlas must roll back newly allocated page");
    assert_eq!(atlas.total_vram_bytes(), 0);

    // Body fits 128x128 page, oversized canopy (140x140) triggers AtlasOverflow -> body write rolled back too!
    let big_canopy_img = RgbaImage::from_pixel(140, 140, Rgba([200, 190, 180, 255]));
    let (big_canopy_surf, _) =
        build_tier0_surface(&big_canopy_img, 128, SemanticGroup::Wood, 1, 1.0, 16.0).unwrap();
    let normal_cfg = BakerConfig::default();
    let ovf_err = finalize_raw_asset(
        FinalizeAssetInput {
            key: "canopy_overflow".into(),
            raw_source_for_gates: None,
            body_raw: &t0_surf,
            canopy_raw: Some(&big_canopy_surf),
            collider: t0_col,
            sockets: vec![],
            anim_set: None,
        },
        &normal_cfg,
        &mut pool,
        &mut atlas,
    )
    .unwrap_err();
    assert_eq!(ovf_err.error_code(), "E_ATLAS_OVERFLOW");
    assert_eq!(pool.len(), 1, "swatch_table must roll back on canopy AtlasOverflow");
    assert!(atlas.pages.is_empty(), "atlas must roll back body allocation on canopy AtlasOverflow");

    // Subsequent valid asset succeeds cleanly in the unpoisoned pool & atlas.
    let ok_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "clean_after_rollback".into(),
            raw_source_for_gates: None,
            body_raw: &t0_surf,
            canopy_raw: None,
            collider: t0_col,
            sockets: vec![],
            anim_set: None,
        },
        &BakerConfig {
            alpha_threshold: 0,
            ..Default::default()
        },
        &mut pool,
        &mut atlas,
    )
    .unwrap();
    assert_eq!(atlas.pages.len(), 1);
    assert_eq!(ok_out.compiled.body.atlas_rect.x, 1);
    assert_eq!(ok_out.compiled.body.atlas_rect.y, 1);

    // 4. PPPAK v3 negative tests: duplicate entry path, raw_len > MAX_ENTRY_DECOMPRESSED_BYTES,
    //    and isolated expected_sha tamper (Zstd stream intact).
    let mut pak = PppakV3Archive::new();
    pak.insert("a.bin", vec![0x42; 256]).unwrap();
    let valid = pak.to_bytes().unwrap();

    // Header layout: magic(4) + ver(4) + schema(4) + bv_len(2) + bv + count(4) + entry...
    let bv_len = u16::from_le_bytes([valid[12], valid[13]]) as usize;
    let count_off = 14 + bv_len;
    let entry_off = count_off + 4;
    let entry_bytes = &valid[entry_off..];

    // (a) Duplicate entry path: count = 2, repeat entry_bytes verbatim
    let mut dup_pak = Vec::with_capacity(valid.len() + entry_bytes.len());
    dup_pak.extend_from_slice(&valid[..count_off]);
    dup_pak.extend_from_slice(&2u32.to_le_bytes());
    dup_pak.extend_from_slice(entry_bytes);
    dup_pak.extend_from_slice(entry_bytes);
    let dup_err = PppakV3Archive::from_bytes(&dup_pak).unwrap_err();
    assert!(
        dup_err.to_string().contains("duplicate"),
        "expected duplicate path error, got: {dup_err}"
    );

    // (b) Entry raw_len exceeding MAX_ENTRY_DECOMPRESSED_BYTES
    let plen = u16::from_le_bytes([valid[entry_off], valid[entry_off + 1]]) as usize;
    let raw_len_off = entry_off + 2 + plen;
    let mut cap_pak = valid.clone();
    let over_cap = MAX_ENTRY_DECOMPRESSED_BYTES + 1;
    cap_pak[raw_len_off..raw_len_off + 8].copy_from_slice(&over_cap.to_le_bytes());
    let cap_err = PppakV3Archive::from_bytes(&cap_pak).unwrap_err();
    assert!(
        cap_err.to_string().contains("safety limit"),
        "expected safety limit error, got: {cap_err}"
    );

    // (c) Isolated expected_sha mismatch (compressed stream untouched so Zstd succeeds first)
    let sha_off = raw_len_off + 16; // raw_len(8) + comp_len(8)
    let mut sha_pak = valid.clone();
    sha_pak[sha_off] ^= 0xFF;
    let sha_err = PppakV3Archive::from_bytes(&sha_pak).unwrap_err();
    assert!(
        sha_err.to_string().contains("SHA-256"),
        "expected SHA-256 checksum error, got: {sha_err}"
    );
}

fn build_multi_tag_hitbox_aseprite(invalid_range: bool) -> Vec<u8> {
    fn push_ase_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    fn make_chunk(chunk_type: u16, body: &[u8]) -> Vec<u8> {
        let size = (6 + body.len()) as u32;
        let mut c = Vec::with_capacity(size as usize);
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&chunk_type.to_le_bytes());
        c.extend_from_slice(body);
        c
    }
    fn make_layer(name: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.push(255);
        b.extend_from_slice(&[0u8; 3]);
        push_ase_str(&mut b, name);
        make_chunk(0x2004, &b)
    }
    fn make_cel(layer_idx: u16, w: u16, h: u16, pixels: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&layer_idx.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.push(255);
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        b.extend_from_slice(&[0u8; 5]);
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b.extend_from_slice(pixels);
        make_chunk(0x2005, &b)
    }
    fn make_frame(duration_ms: u16, chunks: &[Vec<u8>]) -> Vec<u8> {
        let body_len: usize = chunks.iter().map(Vec::len).sum();
        let frame_bytes = (16 + body_len) as u32;
        let mut f = Vec::with_capacity(frame_bytes as usize);
        f.extend_from_slice(&frame_bytes.to_le_bytes());
        f.extend_from_slice(&0xF1FAu16.to_le_bytes());
        f.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        f.extend_from_slice(&duration_ms.to_le_bytes());
        f.extend_from_slice(&[0u8; 2]);
        f.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        for c in chunks {
            f.extend_from_slice(c);
        }
        f
    }
    fn push_tag(buf: &mut Vec<u8>, from: u16, to: u16, name: &str) {
        buf.extend_from_slice(&from.to_le_bytes());
        buf.extend_from_slice(&to.to_le_bytes());
        buf.push(0);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&[0u8; 6]);
        buf.extend_from_slice(&[255, 255, 255, 0]);
        push_ase_str(buf, name);
    }

    let (w, h) = (4u16, 4u16);
    let mut albedo = vec![0u8; 4 * 4 * 4];
    albedo[(4 + 1) * 4..(4 + 1) * 4 + 4].copy_from_slice(&[130, 120, 110, 255]);
    let empty_hb = vec![0u8; 4 * 4 * 4];
    let mut active_hb = vec![0u8; 4 * 4 * 4];
    active_hb[(4 + 2) * 4..(4 + 2) * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);

    let mut tag_b = Vec::new();
    if invalid_range {
        tag_b.extend_from_slice(&1u16.to_le_bytes());
        tag_b.extend_from_slice(&[0u8; 8]);
        push_tag(&mut tag_b, 2, 1, "broken");
    } else {
        tag_b.extend_from_slice(&2u16.to_le_bytes());
        tag_b.extend_from_slice(&[0u8; 8]);
        push_tag(&mut tag_b, 0, 1, "attack");
        push_tag(&mut tag_b, 2, 3, "idle");
    }
    let tags_chunk = make_chunk(0x2018, &tag_b);

    // Frame 0: no hitbox, Frame 1: active hitbox, Frame 2 & 3: no hitbox
    let f0 = make_frame(
        80,
        &[
            make_layer("albedo"),
            make_layer("hitbox"),
            make_cel(0, w, h, &albedo),
            make_cel(1, w, h, &empty_hb),
            tags_chunk,
        ],
    );
    let f1 = make_frame(80, &[make_cel(0, w, h, &albedo), make_cel(1, w, h, &active_hb)]);
    let f2 = make_frame(80, &[make_cel(0, w, h, &albedo), make_cel(1, w, h, &empty_hb)]);
    let f3 = make_frame(80, &[make_cel(0, w, h, &albedo), make_cel(1, w, h, &empty_hb)]);

    let total_size = (128 + f0.len() + f1.len() + f2.len() + f3.len()) as u32;
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&total_size.to_le_bytes());
    header[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    header[6..8].copy_from_slice(&4u16.to_le_bytes());
    header[8..10].copy_from_slice(&w.to_le_bytes());
    header[10..12].copy_from_slice(&h.to_le_bytes());
    header[12..14].copy_from_slice(&32u16.to_le_bytes());
    header[14..18].copy_from_slice(&1u32.to_le_bytes());
    header[18..20].copy_from_slice(&100u16.to_le_bytes());
    header[32..34].copy_from_slice(&1u16.to_le_bytes());
    header[34] = 1;
    header[35] = 1;

    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&header);
    out.extend_from_slice(&f0);
    out.extend_from_slice(&f1);
    out.extend_from_slice(&f2);
    out.extend_from_slice(&f3);
    out
}
