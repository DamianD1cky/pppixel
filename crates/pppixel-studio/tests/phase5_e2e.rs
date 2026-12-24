use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use glam::Vec3;
use pppixel_core::{
    sha256_hex, MaterialType, ProjectManifest, ProjectSceneEntry, StyleDna, VoxelModel, World,
};
use pppixel_gfx::PixelRenderer;
use pppixel_player::load_world_from_source;
use pppixel_script::{
    compute_world_state_hash, step_world_fixed, LuauRuntime, ScriptConfig, ScriptInput,
    DEFAULT_PLAYABLE_SCRIPT,
};
use pppixel_studio::{
    ui::{
        draw_director_ui,
        state::{BottomDockTab, HierarchyFilter, RenameTarget, ToastKind, UiState},
        theme::install_fonts_and_theme,
    },
    export_native_game_bundle, export_pppak_v2, GizmoAxis, GizmoTool, HotReloadKind, PlayState,
    StudioSession,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pppixel_phase5_{tag}_{}_{}",
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn create_sample_project(root: &Path) {
    fs::create_dir_all(root.join("scenes")).unwrap();
    fs::create_dir_all(root.join("assets/vox")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("shaders")).unwrap();

    // Write sample .vox asset
    let mut vox = VoxelModel::new_empty(1, "lantern_post", 8, 12, 8);
    for y in 0..10u16 {
        for x in 3..5u16 {
            for z in 3..5u16 {
                vox.set_voxel_with_material(x, y, z, [140, 100, 72, 255], MaterialType::Matte, 0);
            }
        }
    }
    for x in 2..6u16 {
        for z in 2..6u16 {
            vox.set_voxel_with_material(
                x,
                10,
                z,
                [255, 224, 130, 255],
                MaterialType::Emissive,
                220,
            );
        }
    }
    fs::write(root.join("assets/vox/lantern_post.vox"), vox.to_vox_bytes()).unwrap();

    // Write style.dna.json
    let style = StyleDna::default();
    fs::write(
        root.join("style.dna.json"),
        serde_json::to_vec_pretty(&style).unwrap(),
    )
    .unwrap();

    // Write main.scene.json with a .vox entity
    let mut world = World::from_template("arpg");
    world.style = style;
    world.vox_registry.register_model("assets/vox/lantern_post.vox", vox);
    world.add_vox_asset_entity("assets/vox/lantern_post.vox", 9.0, 9.0, 0.0, 1.0);
    let scene_json = world.to_persistent_json().unwrap();
    fs::write(root.join("scenes/main.scene.json"), scene_json).unwrap();

    // Write deterministic Luau gameplay + Pixel UI script
    fs::write(root.join("scripts/main.luau"), DEFAULT_PLAYABLE_SCRIPT).unwrap();

    // Write project.pppixel.json
    let mut manifest = ProjectManifest::new("phase5_studio_demo", "main");
    manifest.scenes = vec![ProjectSceneEntry {
        name: "main".to_string(),
        scene_file: "scenes/main.scene.json".to_string(),
        script_file: "scripts/main.luau".to_string(),
    }];
    fs::write(
        root.join("project.pppixel.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

fn init_headless_gpu() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .or_else(|| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
    })
    .expect("wgpu hardware or software fallback adapter must exist");

    pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("phase5_test_device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
            memory_hints: Default::default(),
        },
        None,
    ))
    .expect("request wgpu device")
}

fn wait_for_reload(
    session: &mut StudioSession,
    expected_kind: HotReloadKind,
    timeout: Duration,
) -> pppixel_studio::ReloadRecord {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let recs = session.poll_hot_reload();
        if let Some(found) = recs.into_iter().find(|r| r.kind == expected_kind) {
            return found;
        }
        thread::sleep(Duration::from_millis(1));
    }
    panic!("Timed out waiting for {:?} hot reload event", expected_kind);
}

#[test]
fn studio_startup_gizmo_play_rollback_and_atomic_save() {
    let root = temp_dir("lifecycle");
    create_sample_project(&root);

    let mut session = StudioSession::open(&root, None).expect("open studio project");
    assert!(
        session.startup_ms < 1000.0,
        "Studio startup must be < 1000ms, got {:.2}ms",
        session.startup_ms
    );
    assert!(session
        .available_vox_assets
        .contains(&"assets/vox/lantern_post.vox".to_string()));

    // Test Gizmo Translate / RotateY / Scale + Atomic Save
    let eid = session.world.entities[0].id;
    let orig_pos = session.world.entities[0].pos;
    session.gizmo_tool = GizmoTool::Translate;
    assert!(session.apply_gizmo_drag(eid, GizmoAxis::X, Vec3::new(1.5, 0.0, 0.0), [20.0, 0.0]));
    assert!((session.world.entities[0].pos[0] - (orig_pos[0] + 1.5)).abs() < 1e-4);

    session.gizmo_tool = GizmoTool::RotateY;
    assert!(session.apply_gizmo_drag(eid, GizmoAxis::Y, Vec3::ZERO, [40.0, 0.0]));
    assert!(session.world.entities[0].yaw_deg > 0.0);

    session.gizmo_tool = GizmoTool::Scale;
    assert!(session.apply_gizmo_drag(eid, GizmoAxis::XZ, Vec3::ZERO, [25.0, 0.0]));
    assert!(session.world.entities[0].scale > 1.0);

    let rev = session.save_project().expect("atomic save project");
    assert!(rev >= 2);
    assert!(!session.dirty);

    // Test Play mode + 30 deterministic ticks + Memory Snapshot Rollback
    let pre_play_hash = compute_world_state_hash(&session.world);
    session.enter_play_mode().expect("enter play mode");
    assert_eq!(session.play_state, PlayState::Playing);

    let move_input = ScriptInput {
        move_x: 1.0,
        move_z: -0.5,
        ..Default::default()
    };
    for _ in 0..30 {
        session.step_play_fixed(&move_input).expect("play step");
    }
    assert!(
        !session.world.ui_commands.is_empty(),
        "Luau play tick must emit Pixel UI HUD commands"
    );
    let during_play_hash = compute_world_state_hash(&session.world);
    assert_ne!(
        pre_play_hash, during_play_hash,
        "Play simulation should advance world state"
    );

    session.stop_play_mode();
    assert_eq!(session.play_state, PlayState::Editing);
    let post_stop_hash = compute_world_state_hash(&session.world);
    assert_eq!(
        pre_play_hash, post_stop_hash,
        "Stop must rollback World 100% losslessly from memory snapshot"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn studio_new_ui_undo_redo_create_project_and_headless_layout() {
    let root = temp_dir("new_ui_project");
    let mut session =
        StudioSession::create_project_on_disk(&root, "ui_smoke_game", "arpg", "coastal-clockwork")
            .expect("create_project_on_disk");
    assert!(!session.is_template_session);
    assert!(session.reloader.is_some());

    // Verify Undo / Redo + Duplicate
    let initial_count = session.world.entities.len();
    let spawned_id = session.spawn_prefab_entity(pppixel_core::VoxelPrefab::Crystal);
    assert_eq!(session.world.entities.len(), initial_count + 1);
    assert!(session.can_undo());

    let dup_id = session.duplicate_selected().expect("duplicate entity");
    assert_ne!(dup_id, spawned_id);
    assert_eq!(session.world.entities.len(), initial_count + 2);

    assert!(session.undo().is_some());
    assert_eq!(session.world.entities.len(), initial_count + 1);
    assert!(session.can_redo());
    assert!(session.redo().is_some());
    assert_eq!(session.world.entities.len(), initial_count + 2);

    // Run full egui Director UI layout across all modes and modals headlessly
    let ctx = egui::Context::default();
    install_fonts_and_theme(&ctx);
    let mut ui_state = UiState::new(true);
    ui_state.push_toast(
        ToastKind::HotReload,
        "VOX 体素热更新 (12.4ms)",
        "assets/vox/cottage.vox",
        None,
    );
    let mut desired_vp = [960u32, 540];

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1460.0, 880.0),
        )),
        ..Default::default()
    };

    // Pass 1: Entity selected + Welcome modal
    let out1 = ctx.run(raw_input.clone(), |c| {
        draw_director_ui(
            c,
            &mut session,
            &mut ui_state,
            &mut desired_vp,
            egui::TextureId::Managed(0),
            960,
            540,
            "Vulkan (Software)",
            60.0,
        );
    });
    assert!(!out1.shapes.is_empty(), "Director UI must emit shapes");
    assert!(desired_vp[0] >= 160 && desired_vp[1] >= 120);

    // Pass 2: Empty selection (Style DNA Overview) + Command Palette + Agent modal + Export modal
    session.world.selected_entity = None;
    session.world.selected_light = None;
    ui_state.show_welcome = false;
    ui_state.show_cmd_palette = true;
    ui_state.show_agent_modal = true;
    ui_state.show_export_modal = true;
    let out2 = ctx.run(raw_input.clone(), |c| {
        draw_director_ui(
            c,
            &mut session,
            &mut ui_state,
            &mut desired_vp,
            egui::TextureId::Managed(0),
            960,
            540,
            "Metal (Apple M3)",
            60.0,
        );
    });
    assert!(out2.shapes.len() > 20);

    // Pass 3: Play mode banner + perimeter glow + camera anim step
    ui_state.show_cmd_palette = false;
    ui_state.show_agent_modal = false;
    ui_state.show_export_modal = false;
    ui_state.animate_camera_to(&session.world, [10.0, 10.0], 45.0, 46.0, 1.2);
    assert!(ui_state.step_camera_anim(&mut session.world, 0.14));
    session.enter_play_mode().expect("enter play");
    let out3 = ctx.run(raw_input, |c| {
        draw_director_ui(
            c,
            &mut session,
            &mut ui_state,
            &mut desired_vp,
            egui::TextureId::Managed(0),
            960,
            540,
            "Metal (Apple M3)",
            60.0,
        );
    });
    assert!(!out3.shapes.is_empty());
    session.stop_play_mode();

    // Pass 4: Godot-style Hierarchy tree + Inspector filter + Bottom Dock tabs + Zen Mode
    let parent_id = session.world.entities[0].id;
    let child_id = session
        .spawn_child_prefab(parent_id, pppixel_core::VoxelPrefab::Crystal)
        .expect("spawn child prefab");
    ui_state.left_panel_open = true;
    ui_state.right_panel_open = true;
    ui_state.hierarchy_filter = HierarchyFilter::All;
    ui_state.begin_rename(RenameTarget::Entity(child_id), "CrystalChild");
    ui_state.inspector_filter = "缩放".to_string();

    for tab in [
        BottomDockTab::Assets,
        BottomDockTab::ReloadLog,
        BottomDockTab::Script,
    ] {
        ui_state.bottom_dock_tab = Some(tab);
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1460.0, 880.0),
                )),
                ..Default::default()
            },
            |c| {
                draw_director_ui(
                    c,
                    &mut session,
                    &mut ui_state,
                    &mut desired_vp,
                    egui::TextureId::Managed(0),
                    960,
                    540,
                    "Metal (Apple M3)",
                    60.0,
                );
            },
        );
        assert!(!out.shapes.is_empty());
    }
    assert!(
        ui_state.visible_entity_order.contains(&parent_id)
            && ui_state.visible_entity_order.contains(&child_id),
        "Visible tree order must include parent and nested child"
    );

    // Zen mode toggles panels off and restores exact layout state
    assert!(!ui_state.is_zen_mode());
    ui_state.toggle_zen_mode();
    assert!(ui_state.is_zen_mode());
    assert!(!ui_state.left_panel_open && !ui_state.right_panel_open && ui_state.bottom_dock_tab.is_none());
    ui_state.toggle_zen_mode();
    assert!(!ui_state.is_zen_mode());
    assert!(ui_state.left_panel_open && ui_state.right_panel_open && ui_state.bottom_dock_tab == Some(BottomDockTab::Script));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn studio_disk_hot_reload_all_five_asset_types_under_100ms() {
    let root = temp_dir("hot_reload");
    create_sample_project(&root);

    let mut session = StudioSession::open(&root, None).expect("open studio project");
    assert!(session.reloader.is_some(), "notify watcher must be active");
    // Allow watcher registration to settle cleanly
    thread::sleep(Duration::from_millis(30));

    // 1. Style DNA hot reload (< 100ms)
    let mut new_style = StyleDna::preset_neon_noir();
    new_style.scale.vox_per_meter = 24.0;
    fs::write(
        root.join("style.dna.json"),
        serde_json::to_vec_pretty(&new_style).unwrap(),
    )
    .unwrap();
    let rec = wait_for_reload(&mut session, HotReloadKind::StyleDna, Duration::from_secs(2));
    assert!(rec.ok, "style reload failed: {}", rec.message);
    assert!(
        rec.elapsed_ms < 100.0,
        "StyleDna hot reload must be <100ms, got {:.2}ms",
        rec.elapsed_ms
    );
    assert!((session.world.style.scale.vox_per_meter - 24.0).abs() < 1e-4);

    // 2. VOX hot reload (< 100ms)
    let old_hash = session
        .world
        .vox_registry
        .get("assets/vox/lantern_post.vox")
        .unwrap()
        .content_hash
        .clone();
    let mut updated_vox = VoxelModel::new_empty(1, "lantern_post", 8, 14, 8);
    updated_vox.set_voxel_with_material(4, 0, 4, [90, 210, 240, 255], MaterialType::Emissive, 240);
    fs::write(
        root.join("assets/vox/lantern_post.vox"),
        updated_vox.to_vox_bytes(),
    )
    .unwrap();
    let rec = wait_for_reload(&mut session, HotReloadKind::Vox, Duration::from_secs(2));
    assert!(rec.ok, "vox reload failed: {}", rec.message);
    assert!(
        rec.elapsed_ms < 100.0,
        "VOX hot reload must be <100ms, got {:.2}ms",
        rec.elapsed_ms
    );
    let new_hash = session
        .world
        .vox_registry
        .get("assets/vox/lantern_post.vox")
        .unwrap()
        .content_hash
        .clone();
    assert_ne!(old_hash, new_hash);

    // 3. Luau script hot reload (< 100ms)
    let custom_luau = r#"
function on_fixed_update(ctx, dt)
    ctx.ui.panel(4, 4, 120, 22, 1, 2, true)
    ctx.ui.text(8, 9, "HOT RELOAD OK", 4, 1)
end
"#;
    fs::write(root.join("scripts/main.luau"), custom_luau).unwrap();
    let rec = wait_for_reload(&mut session, HotReloadKind::Luau, Duration::from_secs(2));
    assert!(rec.ok, "luau reload failed: {}", rec.message);
    assert!(
        rec.elapsed_ms < 100.0,
        "Luau hot reload must be <100ms, got {:.2}ms",
        rec.elapsed_ms
    );
    session.enter_play_mode().unwrap();
    session.step_play_fixed(&ScriptInput::default()).unwrap();
    assert!(session.world.ui_commands.iter().any(|cmd| matches!(
        cmd,
        pppixel_core::UiRenderCommand::Text { text, .. } if text == "HOT RELOAD OK"
    )));
    session.stop_play_mode();

    // 4. Scene hot reload (< 100ms)
    let mut alt_world = World::from_template("arpg");
    alt_world.settings.night = 0.77;
    fs::write(
        root.join("scenes/main.scene.json"),
        alt_world.to_persistent_json().unwrap(),
    )
    .unwrap();
    let rec = wait_for_reload(&mut session, HotReloadKind::Scene, Duration::from_secs(2));
    assert!(rec.ok, "scene reload failed: {}", rec.message);
    assert!(
        rec.elapsed_ms < 100.0,
        "Scene hot reload must be <100ms, got {:.2}ms",
        rec.elapsed_ms
    );
    assert!((session.world.settings.night - 0.77).abs() < 1e-3);

    // 5. WGSL shader hot reload (valid reloads cleanly < 100ms; broken WGSL safely rejected)
    let (device, queue) = init_headless_gpu();
    let mut renderer = PixelRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        320,
        180,
    );
    let resolve_wgsl_src =
        include_str!("../../pppixel-gfx/src/pixel_resolve.wgsl");
    let shader_file = root.join("shaders/pixel_resolve.wgsl");
    fs::write(&shader_file, resolve_wgsl_src).unwrap();
    let _queued = wait_for_reload(&mut session, HotReloadKind::Wgsl, Duration::from_secs(2));
    let wgsl_res = session.flush_wgsl_reloads(&mut renderer, &device);
    assert_eq!(wgsl_res.len(), 1);
    assert!(wgsl_res[0].ok, "valid WGSL reload failed: {}", wgsl_res[0].message);
    let wgsl_budget_ms = if cfg!(debug_assertions) { 400.0 } else { 100.0 };
    assert!(
        wgsl_res[0].elapsed_ms < wgsl_budget_ms,
        "WGSL hot reload must be <{wgsl_budget_ms}ms, got {:.2}ms",
        wgsl_res[0].elapsed_ms
    );

    // Write invalid WGSL and verify graceful rejection without crashing
    fs::write(&shader_file, "fn broken_wgsl( { syntax error").unwrap();
    let _queued_bad = wait_for_reload(&mut session, HotReloadKind::Wgsl, Duration::from_secs(2));
    let bad_res = session.flush_wgsl_reloads(&mut renderer, &device);
    assert_eq!(bad_res.len(), 1);
    assert!(!bad_res[0].ok, "broken WGSL must be safely rejected");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn studio_export_native_bundle_matches_standalone_player_pixels_100_percent() {
    let root = temp_dir("dual_parity");
    create_sample_project(&root);

    // 1. Export PPPAK v2 + standalone native bundle via Studio export API
    let pak_only = export_pppak_v2(&root, &root.join("dist/single.pppak")).expect("export pppak");
    assert_eq!(pak_only.version, 2);
    assert!(pak_only.bytes > 100);

    let bundle_dir = root.join("dist/native_release");
    let native_report =
        export_native_game_bundle(&root, &bundle_dir).expect("export native bundle");
    assert!(native_report.pak_path.exists());
    assert!(native_report.launcher_path.exists());
    assert!(native_report.manifest_path.exists());
    assert_eq!(native_report.pak_sha256, pak_only.sha256);

    // 2. Run 15 deterministic Play ticks (gameplay + Pixel UI HUD) in Studio
    let mut studio = StudioSession::open(&root, None).expect("open studio");
    studio.world.style.camera.virtual_resolution = [320, 180];
    studio.world.settings.virtual_width = 320;
    studio.world.settings.virtual_height = 180;
    studio.enter_play_mode().expect("studio play");

    let input = ScriptInput {
        move_x: 0.5,
        move_z: 0.25,
        ..Default::default()
    };
    for _ in 0..15 {
        studio.step_play_fixed(&input).expect("studio step");
    }
    assert!(
        !studio.world.ui_commands.is_empty(),
        "Studio world must contain Pixel UI commands"
    );

    // 3. Load the exported `game.pppak` using standalone `pppixel-player` and run the exact same 15 ticks
    let mut player_loaded =
        load_world_from_source(&native_report.pak_path, None).expect("player load game.pppak");
    player_loaded.world.style.camera.virtual_resolution = [320, 180];
    player_loaded.world.settings.virtual_width = 320;
    player_loaded.world.settings.virtual_height = 180;
    let mut player_rt = LuauRuntime::from_source(
        player_loaded
            .script_source
            .as_deref()
            .unwrap_or(DEFAULT_PLAYABLE_SCRIPT),
        ScriptConfig::default(),
    )
    .expect("player luau init");
    for _ in 0..15 {
        step_world_fixed(&mut player_loaded.world, &mut player_rt, &input).expect("player step");
    }

    // Verify simulation state hash parity first
    assert_eq!(
        compute_world_state_hash(&studio.world),
        compute_world_state_hash(&player_loaded.world),
        "Studio and exported standalone player simulation state must match 100%"
    );

    // 4. Render both frames through independent PixelRenderers and assert 100% pixel-identical SHA-256
    let (device, queue) = init_headless_gpu();
    let mut studio_renderer = PixelRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        320,
        180,
    );
    let mut player_renderer = PixelRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        320,
        180,
    );

    let (sw, sh, studio_rgba) = studio_renderer
        .render_to_rgba(&device, &queue, &studio.world)
        .expect("studio render_to_rgba");
    let (pw, ph, player_rgba) = player_renderer
        .render_to_rgba(&device, &queue, &player_loaded.world)
        .expect("player render_to_rgba");

    assert_eq!((sw, sh), (pw, ph));
    let studio_sha = sha256_hex(&studio_rgba);
    let player_sha = sha256_hex(&player_rgba);
    assert_eq!(
        studio_sha, player_sha,
        "Studio viewport and standalone pppixel-player must produce 100% pixel-identical 3D + Pixel UI frames"
    );

    let _ = fs::remove_dir_all(&root);
}
