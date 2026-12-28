use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use glam::{Vec2, Vec3};
use pppixel_core::{
    colliders_overlap, decode_oct_normal_rg8, encode_oct_normal_rg8, eval_water_height,
    eval_water_normal, eval_wind_2d, find_path_25d, has_line_of_sight, parse_hex_rgb,
    pick_entity_at_stage_px, resolve_circle_against_tilemap, safe_resolve_in_project, sha256_hex,
    ActiveHitbox, AlphaMask, AnimAssetSet, AnimClip, AnimFrame, AnimFrameEvent, AnimFsmState,
    AssetRegistry, AtlasRect, BlackboardValue, BodyKind, Camera25DConfig, Collider2D, CombatState,
    CompiledAsset25D, EngineError, EntityPlacement, Facing8, FacingMode, FieldKernel25D,
    FieldKernelKind, GroupTintOverride, MultiLayerTileMap, PickLayer, ProjectManifestV5,
    SceneDocument, SceneSwatchTable, SemanticGroup, SimEntity, SimSaveSnapshot, SimWorld,
    SpatialHashGrid2D, SubMesh25D, SurfaceEncoding, SwatchEntry, TileChunk, TileLayer,
    OceanSurfaceConfig, TileRuntimeDelta, ViewportTransform, WaterRipple, WaterZone25D,
    WindFieldConfig, WorldPos25D,
    CURRENT_SCHEMA_VERSION, MAX_ACTIVE_RIPPLES, MAX_SWATCH_SLOTS, OVERSCAN_PX,
};

#[test]
fn viewport_subpixel_present_round_trip_and_ui_anchor_sync() {
    let cfg = Camera25DConfig::default();
    assert_eq!(
        cfg.stage_texture_size(),
        [cfg.virtual_width + OVERSCAN_PX, cfg.virtual_height + OVERSCAN_PX]
    );
    let vp = ViewportTransform::new(cfg, Vec2::new(3.137, 2.419), 1920, 1080);
    assert_eq!(vp.present.scale, 4);
    assert!(vp.camera.cam_frac_px.x >= 0.0 && vp.camera.cam_frac_px.x < 1.0);
    assert!(vp.camera.cam_frac_px.y >= 0.0 && vp.camera.cam_frac_px.y < 1.0);

    let world_pt = WorldPos25D::new(4.25, 3.5, 0.0);
    let phys_ui = vp.world_to_phys_ui(world_pt);
    let back = vp
        .phys_to_world_at_z(phys_ui, 0.0)
        .expect("projected point inside stage");
    assert!((back.x - world_pt.x).abs() < 1e-3);
    assert!((back.y - world_pt.y).abs() < 1e-3);
}

#[test]
fn legacy_v3_scene_schema_fails_fast() {
    let legacy_json = r#"{ "schema_version": 3, "name": "old_voxel_scene" }"#;
    let err = SceneDocument::from_json_str(legacy_json).unwrap_err();
    assert_eq!(err.error_code(), "E_UNSUPPORTED_SCHEMA");
    assert!(matches!(
        err,
        EngineError::UnsupportedSchemaVersion {
            found: 3,
            expected: CURRENT_SCHEMA_VERSION
        }
    ));

    let doc = SceneDocument::default();
    let serialized = doc.to_json_pretty().unwrap();
    let loaded = SceneDocument::from_json_str(&serialized).unwrap();
    assert_eq!(loaded.schema_version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn octahedral_normal_round_trip_precision() {
    let samples = [
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.6, -0.4, 0.6928).normalize(),
        Vec3::new(-0.8, 0.2, 0.5656).normalize(),
        Vec3::new(0.0, 1.0, 0.0),
    ];
    for n in samples {
        let rg = encode_oct_normal_rg8(n);
        let decoded = decode_oct_normal_rg8(rg);
        assert!(
            n.dot(decoded) > 0.995,
            "normal drift too high for {n:?} -> {decoded:?}"
        );
    }
}

#[test]
fn cpu_pixel_accurate_id_picking_respects_alpha_mask_and_height_depth() {
    let mut assets = AssetRegistry::new();
    let make_asset = |key: &str, h_u8: u8| {
        // 16x16 with hollow left half (alpha=0) and solid right half (alpha=1).
        let mask = AlphaMask::from_alpha_fn(16, 16, |px, _| px >= 8);
        CompiledAsset25D {
            key: key.to_string(),
            encoding: SurfaceEncoding::DirectRgba8,
            body: SubMesh25D {
                atlas_rect: AtlasRect {
                    page: 0,
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 16,
                },
                pivot_px: [8.0, 16.0],
                height_scale: 2.0,
                alpha_mask: mask,
                height_u8: vec![h_u8; 256],
            },
            canopy: None,
            collider: Collider2D::Circle { radius: 0.4 },
            sockets: Vec::new(),
            content_sha256: "test".to_string(),
        }
    };

    let back_aid = assets.register_asset(make_asset("back_prop", 80));
    let front_aid = assets.register_asset(make_asset("front_hero", 200));

    let mut sim = SimWorld::new(7);
    let back_id = sim.spawn_entity(SimEntity {
        stable_id: 1,
        name: "back".to_string(),
        asset_key: "back_prop".to_string(),
        asset_id: Some(back_aid),
        pos: WorldPos25D::new(2.0, 2.0, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::Circle { radius: 0.4 },
        is_player: false,
        active: true,
    });
    let front_id = sim.spawn_entity(SimEntity {
        stable_id: 2,
        name: "front".to_string(),
        asset_key: "front_hero".to_string(),
        asset_id: Some(front_aid),
        pos: WorldPos25D::new(2.0, 2.1, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::Circle { radius: 0.4 },
        is_player: true,
        active: true,
    });

    let cfg = Camera25DConfig::default();
    let vp = ViewportTransform::new(cfg.clone(), Vec2::new(2.0, 2.0), 960, 540);
    let mut grid = SpatialHashGrid2D::new(2.0);
    grid.rebuild_from_world(&sim, &assets, cfg.pixels_per_unit);

    let anchor = vp.world_to_stage_px(WorldPos25D::new(2.0, 2.1, 0.0));
    // Left half of sprite is transparent -> must miss!
    assert!(
        pick_entity_at_stage_px(anchor + Vec2::new(-5.0, -6.0), &vp, &grid, &sim, &assets)
            .is_none()
    );
    // Right half overlaps both -> front_hero wins by Y + world_height!
    let hit = pick_entity_at_stage_px(anchor + Vec2::new(3.0, -6.0), &vp, &grid, &sim, &assets)
        .expect("must hit opaque pixel");
    assert_eq!(hit.entity_id, front_id);
    assert_ne!(hit.entity_id, back_id);
    assert_eq!(hit.layer, PickLayer::Body);
}

#[test]
fn multilayer_tilemap_astar_dynamic_obstacles_and_los() {
    let mut map = MultiLayerTileMap::new(12, 12, 1.0, "harbor");
    for y in 0..12 {
        for x in 0..12 {
            map.set_tile(TileLayer::Ground, x, y, 1);
        }
    }
    // Build a vertical wall across x=5 with a single gap at y=6.
    for y in 0..12 {
        if y != 6 {
            map.set_tile(TileLayer::Body, 5, y, 3);
        }
    }
    assert!(!has_line_of_sight(&map, Vec2::new(2.5, 2.5), Vec2::new(8.5, 2.5)));
    assert!(has_line_of_sight(&map, Vec2::new(2.5, 6.5), Vec2::new(8.5, 6.5)));

    let path = find_path_25d(&map, (2, 2), (8, 2), 0.5, None, None, 2000).expect("path via gap");
    assert!(path.contains(&(5, 6)));

    // Dynamically block the only gap -> path must return None.
    let mut dyn_obs = BTreeSet::new();
    dyn_obs.insert((5, 6));
    assert!(find_path_25d(&map, (2, 2), (8, 2), 0.5, None, Some(&dyn_obs), 2000).is_none());
}

#[test]
fn anim_fsm_emits_combat_frame_events_deterministically() {
    let make_frame = |dur: u32, evs: Vec<AnimFrameEvent>| AnimFrame {
        atlas_rect: AtlasRect {
            page: 0,
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        },
        duration_ms: dur,
        pivot_px: [16.0, 32.0],
        flip_x: false,
        events: evs,
        sockets: BTreeMap::new(),
    };
    let mut tracks = BTreeMap::new();
    tracks.insert(
        Facing8::East,
        vec![
            make_frame(50, vec![AnimFrameEvent::SetInvuln { active: true }]),
            make_frame(
                50,
                vec![AnimFrameEvent::EnableHitbox {
                    shape: Collider2D::Circle { radius: 0.9 },
                    offset: [0.8, 0.0],
                    damage_tag: "slash_light".to_string(),
                }],
            ),
            make_frame(50, vec![AnimFrameEvent::DisableHitbox]),
        ],
    );
    let mut clips = BTreeMap::new();
    clips.insert(
        "attack".to_string(),
        AnimClip {
            name: "attack".to_string(),
            looping: false,
            facing_mode: FacingMode::FourWay,
            tracks,
        },
    );
    let set = AnimAssetSet {
        key: "hero".to_string(),
        clips,
    };
    let mut fsm = AnimFsmState::default();
    fsm.play("attack", Facing8::East, true);

    let ev0 = fsm.step(20, &set);
    assert_eq!(ev0, vec![AnimFrameEvent::SetInvuln { active: true }]);

    let ev1 = fsm.step(40, &set);
    assert!(matches!(ev1[0], AnimFrameEvent::EnableHitbox { .. }));

    let ev2 = fsm.step(100, &set);
    assert_eq!(ev2, vec![AnimFrameEvent::DisableHitbox]);
    assert!(fsm.finished);
}

#[test]
fn sim_world_state_hash_tracks_all_fields_and_save_roundtrips() {
    let mut sim = SimWorld::new(42);
    let eid = sim.spawn_entity(SimEntity {
        stable_id: 10,
        name: "hero".to_string(),
        asset_key: "hero_ase".to_string(),
        asset_id: None,
        pos: WorldPos25D::new(1.5, 2.5, 0.0),
        vel: [0.2, -0.1],
        facing: Facing8::SouthEast,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::Circle { radius: 0.35 },
        is_player: true,
        active: true,
    });
    sim.bb_set("quest_lantern", BlackboardValue::Int(2));
    sim.prop_set(eid, "stamina", BlackboardValue::Float(87.5));
    sim.tile_runtime.blocked_overrides.insert((4, 4), true);
    sim.push_ripple(WaterRipple {
        origin_xy: [2.0, 3.0],
        birth_time: 1.0,
        amplitude: 0.04,
        wavelength: 1.2,
        speed: 2.0,
    });

    let hash_a = sim.compute_state_hash();
    let snap_json = sim.to_save_snapshot().to_json_string().unwrap();
    let restored = SimWorld::from_save_snapshot(SimSaveSnapshot::from_json_str(&snap_json).unwrap());
    assert_eq!(hash_a, restored.compute_state_hash());

    // Mutating TileMap runtime delta or entity props must change state hash.
    let mut mutated = restored;
    mutated.tile_runtime.wetness_u8.insert((4, 5), 180);
    assert_ne!(hash_a, mutated.compute_state_hash());

    // SceneDocument with populated tilemap chunks must round-trip cleanly through JSON.
    let mut doc = SceneDocument::default();
    doc.metadata.name = "harbor_roundtrip".to_string();
    doc.tilemap.set_tile(TileLayer::Ground, 2, 3, 1);
    doc.tilemap.set_tile(TileLayer::Body, 5, 5, 3);
    let doc_json = doc.to_json_pretty().unwrap();
    let doc_back = SceneDocument::from_json_str(&doc_json).unwrap();
    assert_eq!(doc_back.tilemap.get_tile(TileLayer::Ground, 2, 3), 1);
    assert_eq!(doc_back.tilemap.get_tile(TileLayer::Body, 5, 5), 3);
}

#[test]
fn swatch_table_group_override_wind_water_and_path_traversal_guard() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let mut table = SceneSwatchTable::new();
    let slot = table
        .alloc_or_find(SwatchEntry::matte([100, 120, 140], SemanticGroup::Wood), 0.0)
        .unwrap();
    table.set_group_override(
        SemanticGroup::Wood,
        GroupTintOverride {
            tint_rgb: [1.5, 1.0, 0.5],
            brightness: 1.0,
        },
    );
    assert_eq!(table.resolve_rgba(slot), [150, 120, 70, 255]);

    let wind = eval_wind_2d(
        &WindFieldConfig::default(),
        &[FieldKernel25D {
            kind: FieldKernelKind::RadialImpulse,
            pos_xy: [0.0, 0.0],
            dir_xy: [1.0, 0.0],
            radius: 5.0,
            strength: 2.0,
            birth_time: 0.0,
            lifetime: 2.0,
        }],
        Vec2::new(1.0, 0.0),
        0.5,
    );
    assert!(wind.length() > 0.1);

    let wz = WaterZone25D::default();
    let h = eval_water_height(&wz, &[], Vec2::new(3.0, 4.0), 1.2);
    let wn = eval_water_normal(&wz, &[], Vec2::new(3.0, 4.0), 1.2);
    assert!(h.is_finite() && wn.z > 0.5);

    // Legacy WaterZone25D JSON without `ocean` deserializes to default OceanSurfaceConfig,
    // and partial `ocean` overrides fill remaining fields safely.
    let legacy_json = serde_json::json!({
        "name": "legacy_harbor",
        "min_xy": [0.0, 0.0],
        "max_xy": [10.0, 10.0],
        "water_z": 0.0,
        "deep_color_rgb": [0.05, 0.15, 0.25],
        "shallow_color_rgb": [0.15, 0.35, 0.45],
        "reflection_intensity": 0.8,
        "reflection_vertical_scale": 0.7,
        "foam_shore_width": 0.24,
        "waves": []
    });
    let parsed_legacy: WaterZone25D = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(parsed_legacy.ocean, OceanSurfaceConfig::default());

    let partial_ocean: OceanSurfaceConfig =
        serde_json::from_str(r#"{"pixel_grid_size": 0.064, "shore_crash_strength": 1.6}"#)
            .unwrap();
    assert!((partial_ocean.pixel_grid_size - 0.064).abs() < 1e-6);
    assert!((partial_ocean.shore_crash_strength - 1.6).abs() < 1e-6);
    assert!((partial_ocean.wave_cycle_sec - 4.5).abs() < 1e-6);

    let dirty = OceanSurfaceConfig {
        pixel_grid_size: f32::NAN,
        dither_strength: -2.0,
        palette_steps: 999.0,
        bathy_steps: -5.0,
        wave_period: 0.0,
        wave_cycle_sec: 0.0,
        shore_crash_strength: f32::INFINITY,
        wall_splash_height: 8.0,
    }
    .sanitized();
    assert!((dirty.pixel_grid_size - 0.048).abs() < 1e-6);
    assert_eq!(dirty.dither_strength, 0.0);
    assert_eq!(dirty.palette_steps, 128.0);
    assert_eq!(dirty.bathy_steps, 0.0);
    assert_eq!(dirty.wave_period, 1.0);
    assert_eq!(dirty.wave_cycle_sec, 0.5);
    assert!((dirty.shore_crash_strength - 1.0).abs() < 1e-6);
    assert_eq!(dirty.wall_splash_height, 1.2);

    let err = safe_resolve_in_project(Path::new("."), Path::new("../etc/passwd")).unwrap_err();
    assert_eq!(err.error_code(), "E_PATH_TRAVERSAL");
    assert!(safe_resolve_in_project(Path::new("."), Path::new(".")).is_err());
    assert!(safe_resolve_in_project(Path::new("."), Path::new("")).is_err());
}

#[test]
fn round1_review_regressions_core_hardening() {
    // 1. Dangling symlink pointing outside project root must be blocked.
    #[cfg(unix)]
    {
        let tmp = std::env::temp_dir().join(format!("pppixel_symlink_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let link_path = tmp.join("escape_out");
        std::os::unix::fs::symlink("/nonexistent_outside_root/pwn.txt", &link_path).unwrap();
        let err = safe_resolve_in_project(&tmp, Path::new("escape_out")).unwrap_err();
        assert_eq!(err.error_code(), "E_PATH_TRAVERSAL");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // 2. SceneSwatchTable::default preserves slot-0 sentinel, distinguishes specular_tint, and enforces cap.
    let mut def_table = SceneSwatchTable::default();
    assert_eq!(def_table.len(), 1);
    let mut sw_a = SwatchEntry::matte([100, 120, 140], SemanticGroup::Metal);
    sw_a.specular_tint = [255, 200, 180, 255];
    let mut sw_b = sw_a;
    sw_b.specular_tint = [100, 150, 255, 255];
    let slot_a = def_table.alloc_or_find(sw_a, 0.05).unwrap();
    let slot_b = def_table.alloc_or_find(sw_b, 0.05).unwrap();
    assert_eq!(slot_a, 1);
    assert_eq!(slot_b, 2);
    // Fill remaining capacity to verify MAX_SWATCH_SLOTS overflow error.
    def_table.entries.resize(MAX_SWATCH_SLOTS, sw_a);
    let mut sw_extra = sw_a;
    sw_extra.albedo_rgba8 = [1, 2, 3, 255];
    let ovf = def_table.alloc_or_find(sw_extra, 0.0).unwrap_err();
    assert!(matches!(ovf, EngineError::SwatchPoolOverflow { .. }));

    // 3. SimWorld hash sensitivity (field_kernels, body_kind, collider, entry_events_pending, hitbox shape)
    //    + Save snapshot asset_id skip, save_version validation & ripple cap clamping.
    let mut sim = SimWorld::new(77);
    let mut registry = AssetRegistry::new();
    let fake_aid = registry.register_asset(CompiledAsset25D {
        key: "hero".into(),
        encoding: SurfaceEncoding::Indexed16,
        body: SubMesh25D {
            atlas_rect: AtlasRect {
                page: 0,
                x: 0,
                y: 0,
                width: 32,
                height: 64,
            },
            pivot_px: [16.0, 63.0],
            height_scale: 3.0,
            alpha_mask: AlphaMask::from_alpha_fn(32, 64, |_, _| true),
            height_u8: vec![160; 32 * 64],
        },
        canopy: Some(SubMesh25D {
            atlas_rect: AtlasRect {
                page: 0,
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            },
            pivot_px: [32.0, 63.0],
            height_scale: 5.0,
            alpha_mask: AlphaMask::from_alpha_fn(64, 64, |_, _| true),
            height_u8: vec![220; 64 * 64],
        }),
        collider: Collider2D::Circle { radius: 0.4 },
        sockets: vec![],
        content_sha256: "h".into(),
    });
    let eid = sim.spawn_entity(SimEntity {
        stable_id: 1,
        name: "hero".into(),
        asset_key: "hero".into(),
        asset_id: Some(fake_aid),
        pos: WorldPos25D::new(4.0, 4.0, 8.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::Circle { radius: 0.4 },
        is_player: true,
        active: true,
    });
    sim.combat_states.insert(
        eid,
        CombatState {
            hp: 100,
            max_hp: 100,
            invuln: false,
            stun_frames: 0,
            active_hitbox: Some(ActiveHitbox {
                shape: Collider2D::Circle { radius: 0.8 },
                offset: [0.5, 0.0],
                damage_tag: "slash".into(),
            }),
        },
    );
    let h0 = sim.compute_state_hash();

    sim.field_kernels.push(FieldKernel25D {
        kind: FieldKernelKind::WakeVortex,
        pos_xy: [1.0, 2.0],
        dir_xy: [1.0, 0.0],
        radius: 3.0,
        strength: 1.5,
        birth_time: 0.0,
        lifetime: 1.0,
    });
    let h1 = sim.compute_state_hash();
    assert_ne!(h0, h1);

    sim.entities[eid].body_kind = BodyKind::Kinematic;
    let h2 = sim.compute_state_hash();
    assert_ne!(h1, h2);

    sim.entities[eid].collider = Collider2D::Aabb {
        half_extents: [0.5, 0.5],
    };
    let h3 = sim.compute_state_hash();
    assert_ne!(h2, h3);

    sim.anim_states[eid].entry_events_pending = false;
    let h4 = sim.compute_state_hash();
    assert_ne!(h3, h4);

    sim.combat_states[eid].active_hitbox.as_mut().unwrap().shape = Collider2D::Aabb {
        half_extents: [1.2, 0.4],
    };
    let h5 = sim.compute_state_hash();
    assert_ne!(h4, h5);

    // Save round-trip clears session-local `asset_id`, validates save_version, and clamps ripples.
    let mut snap = sim.to_save_snapshot();
    let snap_json = snap.to_json_string().unwrap();
    let decoded = SimSaveSnapshot::from_json_str(&snap_json).unwrap();
    let restored = SimWorld::from_save_snapshot(decoded);
    let restored_eid = restored.stable_index[&1];
    assert!(restored.entities[restored_eid].asset_id.is_none());
    assert_eq!(restored.compute_state_hash(), h5);

    // Elevated entity with `asset_id: None` must still be picked via `asset_key` fallback & canopy/z AABB!
    let cam = Camera25DConfig::default();
    let vp = ViewportTransform::new(cam.clone(), Vec2::new(4.0, 4.0), 1280, 720);
    let mut grid = SpatialHashGrid2D::new(2.0);
    grid.rebuild_from_world(&restored, &registry, cam.pixels_per_unit);
    let elevated_stage = vp.world_to_stage_px(WorldPos25D::new(4.0, 4.0, 8.0)) + Vec2::new(-24.0, -40.0);
    let hit = pick_entity_at_stage_px(elevated_stage, &vp, &grid, &restored, &registry);
    assert_eq!(hit.map(|h| h.stable_id), Some(1));

    // Bad save_version rejected; excess ripples clamped.
    let bad_save = snap_json.replace("\"save_version\":1", "\"save_version\":99");
    assert_eq!(
        SimSaveSnapshot::from_json_str(&bad_save).unwrap_err().error_code(),
        "E_UNSUPPORTED_SCHEMA"
    );
    snap.active_ripples = vec![
        WaterRipple {
            origin_xy: [0.0, 0.0],
            birth_time: 0.0,
            amplitude: 0.1,
            wavelength: 1.0,
            speed: 1.0,
        };
        MAX_ACTIVE_RIPPLES + 10
    ];
    let clamped = SimWorld::from_save_snapshot(snap);
    assert_eq!(clamped.active_ripples.len(), MAX_ACTIVE_RIPPLES);

    // 4. TileRuntimeDelta::blocked_overrides(false) unlocks static FLAG_BLOCKED & Body wall tiles;
    //    Malformed TileChunk length & invalid tile_world_size fail Schema validation cleanly.
    let mut tmap = MultiLayerTileMap::new(8, 8, 1.0, "ts");
    for y in 0..8 {
        for x in 0..8 {
            tmap.set_tile(TileLayer::Ground, x, y, 1);
        }
    }
    tmap.set_tile(TileLayer::Body, 3, 3, 3);
    tmap.set_collision_flags(3, 3, TileChunk::FLAG_BLOCKED);
    assert!(tmap.move_cost(3, 3, None, None).is_none());
    let mut delta = TileRuntimeDelta::default();
    delta.blocked_overrides.insert((3, 3), false);
    assert_eq!(tmap.move_cost(3, 3, Some(&delta), None), Some(100));
    assert_eq!(tmap.auto_tile_mask4(TileLayer::Ground, 3, 3), 0b1111);

    let mut bad_doc = SceneDocument::default();
    bad_doc.metadata.name = "bad_chunk".into();
    bad_doc.tilemap.set_tile(TileLayer::Ground, 0, 0, 1);
    bad_doc.tilemap.chunks.get_mut(&(0, 0)).unwrap().ground.truncate(10);
    let bad_json = serde_json::to_string(&bad_doc).unwrap();
    assert!(SceneDocument::from_json_str(&bad_json).is_err());

    // 5. Exact 2D DDA LOS catches short segments into walls AND diagonal corner pinches;
    //    A* checks blocked start==goal & diagonal cliff corner-cutting.
    let mut los_map = MultiLayerTileMap::new(8, 8, 1.0, "ts");
    for y in 0..8 {
        for x in 0..8 {
            los_map.set_tile(TileLayer::Ground, x, y, 1);
        }
    }
    // Diagonal wall pinch at (2,1) and (1,2) blocks ray from (1.5,1.5) to (2.5,2.5)
    los_map.set_tile(TileLayer::Body, 2, 1, 3);
    los_map.set_tile(TileLayer::Body, 1, 2, 3);
    assert!(!has_line_of_sight(&los_map, Vec2::new(1.5, 1.5), Vec2::new(2.5, 2.5)));
    // Short segment crossing into wall at x=2.0
    assert!(!has_line_of_sight(&los_map, Vec2::new(1.95, 1.5), Vec2::new(2.05, 1.5)));
    // Blocked start==goal must return None
    assert!(find_path_25d(&los_map, (2, 1), (2, 1), 0.5, None, None, 64).is_none());
    // Cliff flanking diagonal move prevents corner-cutting leap
    let mut cliff_map = MultiLayerTileMap::new(6, 6, 1.0, "ts");
    for y in 0..6 {
        for x in 0..6 {
            cliff_map.set_tile(TileLayer::Ground, x, y, 1);
        }
    }
    cliff_map.set_elevation(1, 0, 5.0);
    cliff_map.set_elevation(0, 1, 5.0);
    assert!(find_path_25d(&cliff_map, (0, 0), (1, 1), 0.5, None, None, 64).is_none());

    // 6. Colliders, circle-vs-tilemap, Facing8, ProjectManifestV5, parse_hex_rgb, AnimFsmState saturation.
    assert!(colliders_overlap(
        Vec2::ZERO,
        Collider2D::Circle { radius: 0.5 },
        Vec2::new(0.8, 0.0),
        Collider2D::Aabb {
            half_extents: [0.5, 0.5]
        }
    ));
    let pushed = resolve_circle_against_tilemap(Vec2::new(1.85, 1.5), 0.3, &los_map, None, None);
    assert!(pushed.x <= 1.71, "circle should be pushed out of wall at x=2.0, got {pushed:?}");
    assert_eq!(Facing8::from_vec2(Vec2::new(1.0, 1.0), true), Facing8::SouthEast);
    assert_eq!(Facing8::from_vec2(Vec2::new(1.0, 0.0), false), Facing8::East);
    assert_eq!(parse_hex_rgb("#FF8040").unwrap(), [255, 128, 64]);
    assert!(parse_hex_rgb("bad").is_err());
    let mut proj = ProjectManifestV5::new("harbor_arpg", "scenes/main.scene.json");
    assert!(proj.validate().is_ok());
    proj.schema_version = 3;
    assert!(proj.validate().is_err());

    let mut doc_scene = SceneDocument::default();
    doc_scene.metadata.name = "from_scene_test".into();
    doc_scene.placements.insert(
        7,
        EntityPlacement {
            name: "guard".into(),
            asset_key: "hero".into(),
            anim_set_key: None,
            pos: WorldPos25D::new(2.0, 2.0, 0.0),
            facing: Facing8::North,
            body_kind: BodyKind::Kinematic,
            collider: Collider2D::Circle { radius: 0.4 },
            is_player: false,
            tags: Default::default(),
        },
    );
    let from_scene_world = SimWorld::from_scene(&doc_scene, 9);
    assert!(from_scene_world.stable_index.contains_key(&7));

    // AnimFsmState huge dt_ms saturation check
    let mut clip_tracks = std::collections::BTreeMap::new();
    clip_tracks.insert(
        Facing8::South,
        vec![AnimFrame {
            atlas_rect: AtlasRect {
                page: 0,
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            },
            duration_ms: 100,
            pivot_px: [8.0, 15.0],
            flip_x: false,
            events: vec![],
            sockets: Default::default(),
        }],
    );
    let mut anim_clips = std::collections::BTreeMap::new();
    anim_clips.insert(
        "idle".into(),
        AnimClip {
            name: "idle".into(),
            looping: true,
            facing_mode: FacingMode::Single,
            tracks: clip_tracks,
        },
    );
    let anim_set = AnimAssetSet {
        key: "hero".into(),
        clips: anim_clips,
    };
    let mut fsm = AnimFsmState {
        speed_percent: 500,
        ..Default::default()
    };
    let _ = fsm.step(u32::MAX, &anim_set);
}

#[test]
fn round2_review_regressions_core_hardening() {
    // 1. parse_hex_rgb rejects 6-byte non-ASCII UTF-8 strings without panicking.
    assert_eq!(parse_hex_rgb("#中中").unwrap_err().error_code(), "E_VALIDATION");
    assert_eq!(parse_hex_rgb("€€").unwrap_err().error_code(), "E_VALIDATION");

    // 2. SimSaveSnapshot::from_json_str probes save_version before full schema parse.
    let divergent_v2 = r#"{ "save_version": 2, "legacy_only_field": [1, 2, 3] }"#;
    assert_eq!(
        SimSaveSnapshot::from_json_str(divergent_v2)
            .unwrap_err()
            .error_code(),
        "E_UNSUPPORTED_SCHEMA"
    );

    // 3. Duplicate stable_id in spawn_entity and from_save_snapshot never leaves SlotMap orphans.
    let mut world = SimWorld::new(11);
    let first_id = world.spawn_entity(SimEntity {
        stable_id: 42,
        name: "first".into(),
        asset_key: "hero".into(),
        asset_id: None,
        pos: WorldPos25D::new(1.0, 1.0, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::Circle { radius: 0.4 },
        is_player: true,
        active: true,
    });
    let second_id = world.spawn_entity(SimEntity {
        stable_id: 42,
        name: "replacement".into(),
        asset_key: "hero".into(),
        asset_id: None,
        pos: WorldPos25D::new(2.0, 2.0, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::North,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::Circle { radius: 0.4 },
        is_player: true,
        active: true,
    });
    assert_ne!(first_id, second_id);
    assert_eq!(world.entities.len(), 1);
    assert_eq!(world.anim_states.len(), 1);
    assert_eq!(world.entity_props.len(), 1);
    assert_eq!(world.entities[second_id].name, "replacement");

    let mut dup_snap = world.to_save_snapshot();
    let mut extra_rec = dup_snap.entities[0].clone();
    extra_rec.entity.name = "snap_winner".into();
    extra_rec.entity.stable_id = 999; // mismatched inner id must be normalized to rec.stable_id
    dup_snap.entities.push(extra_rec);
    let restored = SimWorld::from_save_snapshot(dup_snap);
    assert_eq!(restored.entities.len(), 1);
    let rid = restored.stable_index[&42];
    assert_eq!(restored.entities[rid].name, "snap_winner");
    assert_eq!(restored.entities[rid].stable_id, 42);

    // 4. find_path_25d symmetric diagonal cliff check + out-of-bounds / i32::MAX start guard.
    let mut sym_map = MultiLayerTileMap::new(2, 2, 1.0, "ts");
    for y in 0..2 {
        for x in 0..2 {
            sym_map.set_tile(TileLayer::Ground, x, y, 1);
        }
    }
    sym_map.set_elevation(0, 0, 0.0);
    sym_map.set_elevation(1, 1, 0.5);
    sym_map.set_elevation(1, 0, -0.5);
    sym_map.set_elevation(0, 1, -0.5);
    // Both (0,0)->(1,1) and (1,1)->(0,0) must fail when flanked by a 1.0 drop relative to (1,1).
    assert!(find_path_25d(&sym_map, (0, 0), (1, 1), 0.5, None, None, 64).is_none());
    assert!(find_path_25d(&sym_map, (1, 1), (0, 0), 0.5, None, None, 64).is_none());

    // Out-of-bounds and i32::MAX start coordinates must return None without panicking.
    assert!(find_path_25d(&sym_map, (-1, 0), (0, 0), 0.5, None, None, 64).is_none());
    assert!(find_path_25d(&sym_map, (i32::MAX, 0), (0, 0), 0.5, None, None, 64).is_none());
}

#[test]
fn perspective_hd2d_projection_and_ground_raycast_roundtrip() {
    let cfg = Camera25DConfig {
        virtual_width: 640,
        virtual_height: 360,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.75,
        height_scale_y: 1.0,
        projection: pppixel_core::CameraProjection::PerspectiveHd2D,
        fov_y_deg: 36.0,
        pitch_deg: 44.0,
        yaw_deg: -18.0,
        cam_distance: 18.0,
        target_z: 1.0,
    };
    cfg.validate().expect("valid perspective camera config");
    let vp = ViewportTransform::new(cfg, Vec2::new(11.0, 8.0), 1280, 720);
    assert!(vp.is_perspective_hd2d());

    for sample in [
        WorldPos25D::new(11.0, 8.0, 0.25),
        WorldPos25D::new(8.5, 6.2, 1.55),
        WorldPos25D::new(14.3, 10.4, 0.25),
    ] {
        let stage_px = vp.world_to_stage_px(sample);
        let unproj = vp.stage_px_to_world_at_z(stage_px, sample.z);
        assert!(
            (unproj.x - sample.x).abs() < 1e-3 && (unproj.y - sample.y).abs() < 1e-3,
            "roundtrip mismatch for {sample:?}: got {unproj:?}"
        );
    }

    // Perspective parallax check: higher elevation at same (x, y) shifts upward on screen (-stage_y).
    let ground = vp.world_to_stage_px(WorldPos25D::new(11.0, 8.0, 0.0));
    let roof = vp.world_to_stage_px(WorldPos25D::new(11.0, 8.0, 3.5));
    assert!(roof.y < ground.y - 20.0, "higher Z must project higher on screen");
}
