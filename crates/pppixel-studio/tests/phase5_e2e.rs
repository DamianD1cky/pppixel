use std::path::PathBuf;

use pppixel_core::{
    BodyKind, Collider2D, EntityPlacement, Facing8, InputFrame, OceanSurfaceConfig,
    ProjectManifestV5, ProjectSceneEntry, SceneDocument, TimeOfDay, ViewportTransform,
    WaterZone25D, WorldPos25D,
};
use pppixel_runtime::{PakVfs, ProjectSource, ProjectStore, RuntimeEngine};
use pppixel_studio::{export_desktop_pppak_v3, LogLevel, SceneCommand, StudioSession};

fn temp_project(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "pppixel_studio_v5_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn seed_project(root: &PathBuf) {
    let mut store = ProjectStore::open(root).unwrap();
    let mut proj = ProjectManifestV5::new("StudioV5Test", "harbor");
    proj.scenes.push(ProjectSceneEntry {
        name: "harbor".into(),
        scene_file: "scenes/harbor.scene.json".into(),
        script_file: "scripts/main.luau".into(),
    });
    store.save_project(&mut proj, None).unwrap();

    let mut scene = SceneDocument::default();
    scene.metadata.name = "harbor".into();
    scene.placements.insert(
        1,
        EntityPlacement {
            name: "hero".into(),
            asset_key: "knight".into(),
            anim_set_key: None,
            pos: WorldPos25D::new(2.0, 2.0, 0.0),
            facing: Facing8::South,
            body_kind: BodyKind::Dynamic,
            collider: Collider2D::Circle { radius: 0.4 },
            tags: vec!["player".into()],
            is_player: true,
        },
    );
    store
        .save_scene("scenes/harbor.scene.json", &mut scene, None)
        .unwrap();

    let script = r#"
local M = {}
function M.on_fixed_step(world, ctx, input, dt)
    ctx:bb_set("ver", 1)
end
return M
"#;
    store
        .atomic_write_bytes("scripts/main.luau", script.as_bytes())
        .unwrap();

    let src_dir = root.join("assets/sources");
    std::fs::create_dir_all(&src_dir).unwrap();
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::copy(
        workspace_root.join("templates/arpg_harbor_slice/assets/sources/knight.aseprite"),
        src_dir.join("knight.aseprite"),
    )
    .unwrap();
}

#[test]
fn studio_v5_incremental_undo_redo_sha256_hot_reload_and_pppak_export() {
    let root = temp_project("e2e");
    seed_project(&root);

    let mut session = StudioSession::open(&root).unwrap();
    assert_eq!(session.engine.scene.placements.len(), 1);

    // 1. Incremental SceneCommand Undo / Redo
    let orig_pos = session.engine.scene.placements[&1].pos;
    let moved_pos = WorldPos25D::new(5.5, 3.25, 0.0);
    session.apply_command(SceneCommand::MoveEntity {
        stable_id: 1,
        before: orig_pos,
        after: moved_pos,
    });
    assert_eq!(session.engine.scene.placements[&1].pos, moved_pos);
    assert!(session.can_undo());

    session.apply_command(SceneCommand::SetTimeOfDay {
        before: TimeOfDay::Day,
        after: TimeOfDay::Dusk,
    });
    assert_eq!(session.engine.scene.style_dna.time_of_day, TimeOfDay::Dusk);

    assert!(session.undo());
    assert_eq!(session.engine.scene.style_dna.time_of_day, TimeOfDay::Day);
    assert!(session.undo());
    assert_eq!(session.engine.scene.placements[&1].pos, orig_pos);
    assert!(session.redo());
    assert_eq!(session.engine.scene.placements[&1].pos, moved_pos);

    let rev = session.save_scene().unwrap();
    assert_eq!(rev, 3);

    // 2. Keep-Last-Good SHA-256 hot reload on syntax-broken Luau script
    std::fs::write(root.join("scripts/main.luau"), "local M = { broken syntax !!").unwrap();
    let broken_rep = session.poll_hot_reload();
    assert_eq!(broken_rep.changed_files, 1);
    assert!(!broken_rep.scripts_reloaded);
    assert!(session
        .logs
        .entries()
        .iter()
        .any(|e| e.level == LogLevel::Error && e.category == "script"));
    // Last-good VM still runs cleanly!
    session.engine.step_fixed(&InputFrame::default()).unwrap();
    assert_eq!(
        session.engine.sim.bb_get("ver"),
        Some(&pppixel_core::BlackboardValue::Int(1))
    );

    // Fixing the Luau script reloads cleanly to version 2
    std::fs::write(
        root.join("scripts/main.luau"),
        "local M = {}\nfunction M.on_fixed_step(world, ctx, input, dt)\n    ctx:bb_set(\"ver\", 2)\nend\nreturn M\n",
    )
    .unwrap();
    let ok_rep = session.poll_hot_reload();
    assert!(ok_rep.scripts_reloaded);
    session.engine.step_fixed(&InputFrame::default()).unwrap();
    assert_eq!(
        session.engine.sim.bb_get("ver"),
        Some(&pppixel_core::BlackboardValue::Int(2))
    );

    // 3. Export PPPAK v3 and verify RuntimeEngine loads it via PakVfs
    let out_dir = root.join("dist");
    let exported = export_desktop_pppak_v3(&root, &out_dir).unwrap();
    let vfs = PakVfs::from_file(&exported.pak_path).unwrap();
    let rt = RuntimeEngine::load_from_source(&ProjectSource::Pak(vfs), 42).unwrap();
    assert_eq!(rt.project.project_name, "StudioV5Test");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn studio_water_zone_ocean_sliders_undo_redo_and_ui_smoke() {
    let root = temp_project("water_ocean_ui");
    seed_project(&root);

    let mut session = StudioSession::open(&root).unwrap();
    assert!(session.engine.scene.water_zones.is_empty());

    // 1. Add WaterZone via SceneCommand and verify live preview keeps playback time intact
    let zid = session.next_water_zone_id();
    let zone = WaterZone25D {
        name: "harbor_basin".into(),
        ..Default::default()
    };
    session.engine.time_sec = 2.5;
    session.apply_command(SceneCommand::AddWaterZone {
        zone_id: zid,
        zone: zone.clone(),
    });
    assert_eq!(session.selected_water_zone_id, Some(zid));
    assert!((session.engine.time_sec - 2.5).abs() < 1e-6);

    // 2. Live slider preview + coalesced SetWaterOcean Undo / Redo
    let before = zone.ocean.clone();
    let storm = OceanSurfaceConfig {
        pixel_grid_size: 0.064,
        dither_strength: 1.2,
        palette_steps: 20.0,
        bathy_steps: 12.0,
        wave_period: 5.0,
        wave_cycle_sec: 3.5,
        shore_crash_strength: 1.8,
        wall_splash_height: 0.65,
    };
    session.preview_water_ocean(zid, storm.clone());
    assert_eq!(session.engine.scene.water_zones[&zid].ocean, storm);
    assert!((session.engine.time_sec - 2.5).abs() < 1e-6);

    session.apply_command(SceneCommand::SetWaterOcean {
        zone_id: zid,
        before: before.clone(),
        after: storm.clone(),
    });
    assert!(session.undo());
    assert_eq!(session.engine.scene.water_zones[&zid].ocean, before);
    assert!(session.redo());
    assert_eq!(session.engine.scene.water_zones[&zid].ocean, storm);

    // 3. Persist scene and verify OceanSurfaceConfig round-trips on reload
    session.save_scene().unwrap();
    let reloaded = StudioSession::open(&root).unwrap();
    assert_eq!(reloaded.engine.scene.water_zones[&zid].ocean, storm);

    // 4. Headless egui smoke test of Studio inspector with ocean sliders
    let ctx = egui::Context::default();
    let viewport = ViewportTransform::new(
        session.engine.scene.camera_config.clone(),
        session.engine.sim.camera_pos,
        1280,
        720,
    );
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1440.0, 860.0),
        )),
        ..Default::default()
    };
    let _out = ctx.run(raw_input, |ctx| {
        let _res = pppixel_studio::ui::draw_studio_ui(
            ctx,
            &mut session,
            &viewport,
            egui::TextureId::Managed(0),
            [960, 540],
        );
    });

    let _ = std::fs::remove_dir_all(&root);
}
