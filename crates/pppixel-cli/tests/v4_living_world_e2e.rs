use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pppixel_cli::protocol::{EXIT_OK, EXIT_RENDER_UNAVAILABLE};
use pppixel_cli::run_cli_args;
use pppixel_core::field::{FieldEmitter, FieldKernelKind};
use pppixel_core::water::{BuoyancyBody, ReactiveSurfaceConfig};
use pppixel_core::{
    ParticleEmitter, ParticleSimMode, PointLight, VoxelPrefab, World,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(prefix: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pppixel_v4_e2e_{prefix}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(project_dir: &Path, args: &[&str]) -> (i32, pppixel_cli::protocol::ApiEnvelope) {
    let mut full = vec![
        "--project".to_string(),
        project_dir.display().to_string(),
        "--no-daemon".to_string(),
        "--json".to_string(),
    ];
    for a in args {
        full.push((*a).to_string());
    }
    let (code, env, _) = run_cli_args(&full);
    (code, env)
}

#[test]
fn v4_living_world_cli_sim_and_headless_capture_determinism() {
    let dir = make_temp_dir("living_world");

    let (code, env) = cli(
        &dir,
        &[
            "project",
            "init",
            "--name",
            "V4LivingWorld",
            "--template",
            "arpg",
            "--style",
            "neon-noir",
        ],
    );
    assert_eq!(code, EXIT_OK, "project init failed: {env:?}");

    // Hydrate the generated scene with all V4 Phases 1–3 features:
    // wind + moving WakeVortex emitter, 2_048 GPU particles, reactive water + buoyancy boat,
    // 2 attached cone lights, and wet stone tiles.
    let scene_path = dir.join("scenes/main.scene.json");
    let raw = fs::read_to_string(&scene_path).unwrap();
    let mut world = World::migrate_from_json(&raw).unwrap();

    // Paint a central water basin surrounded by wet stone tiles.
    for gy in 0..world.tilemap.height as i32 {
        for gx in 0..world.tilemap.width as i32 {
            let dx = (gx as f32) - (world.tilemap.width as f32) * 0.5;
            let dz = (gy as f32) - (world.tilemap.height as f32) * 0.5;
            let dist = (dx * dx + dz * dz).sqrt();
            if dist < 3.5 {
                world.tilemap.set(gx, gy, 4, 0);
            } else if dist < 6.5 {
                world.tilemap.set_wetness(gx, gy, 215);
            }
        }
    }
    world.tilemap.revision += 1;

    world.spatial_field.enabled = true;
    world.spatial_field.strength_scale = 1.6;
    world.spatial_field.direction_xz = [0.85, 0.45];
    world.spatial_field.wave_speed = 5.5;
    world.spatial_field.gust_amp = 0.55;

    world.water_surface = ReactiveSurfaceConfig {
        enabled: true,
        water_level_y: 0.22,
        caustic_intensity: 0.55,
        reflection_vertical_scale: 0.65,
        reflection_intensity: 0.95,
        foam_shore_width: 0.25,
        ..ReactiveSurfaceConfig::default()
    };

    // Moving WakeVortex + Buoyancy boat entity
    let boat_id = world.add_entity("V4Boat", VoxelPrefab::Crate, 8.0, 8.0, 0.0, 1.15, "boat");
    if let Some(boat) = world.entities.iter_mut().find(|e| e.id == boat_id) {
        boat.pos[1] = 0.30;
        boat.color = [0.82, 0.54, 0.30];
        boat.sway_strength = 0.35;
        boat.buoyancy = Some(BuoyancyBody::default());
        boat.field_emitter = Some(FieldEmitter {
            enabled: true,
            kind: FieldKernelKind::WakeVortex,
            radius: 3.0,
            strength: 1.8,
            swirl: 1.5,
            ..FieldEmitter::default()
        });
    }

    // Two attached directional cone lights mounted on the boat
    let next_lid = world.lights.iter().map(|l| l.id).max().unwrap_or(0) + 1;
    let mut head_left = PointLight::new_omni(
        next_lid,
        "BoatHeadlightL",
        [8.0, 0.8, 8.0],
        [1.0, 0.86, 0.52],
        7.5,
        2.4,
        0.04,
    );
    head_left.inner_cone_deg = 22.0;
    head_left.outer_cone_deg = 42.0;
    head_left.attach_entity_id = Some(boat_id);
    head_left.local_offset = [-0.28, 0.45, 0.55];
    head_left.local_dir = [0.0, -0.25, 1.0];
    head_left.wet_specular_boost = 2.1;

    let mut head_right = head_left.clone();
    head_right.id = next_lid + 1;
    head_right.name = "BoatHeadlightR".to_string();
    head_right.local_offset = [0.28, 0.45, 0.55];
    world.lights.push(head_left);
    world.lights.push(head_right);

    // 2_048 GPU stateful particles (CI-friendly count)
    let next_eid = world.emitters.iter().map(|e| e.id).max().unwrap_or(0) + 1;
    let mut gpu_emitter = ParticleEmitter::from_preset(next_eid, "leaves", [8.0, 1.4, 8.0]);
    gpu_emitter.name = "V4Leaves".to_string();
    gpu_emitter.sim_mode = ParticleSimMode::GpuStateful;
    gpu_emitter.max_particles = 2_048;
    gpu_emitter.spread = 4.5;
    world.emitters.push(gpu_emitter);

    world.settings.time_of_day = Some(0.55);
    world.settings.global_wetness = 0.65;
    world.settings.fog_density = 0.04;

    fs::write(&scene_path, world.to_persistent_json().unwrap()).unwrap();

    // Write a deterministic V4 Luau script exercising time_of_day, wind, ripples, rotation, and sample_field.
    let script_path = dir.join("scripts/main.luau");
    fs::write(
        &script_path,
        format!(
            r#"
local tick = 0
function on_fixed_update(ctx, dt)
    tick = tick + 1
    local t = (tick % 120) / 120.0
    ctx.cmd.set_time_of_day(0.25 + 0.65 * t)
    ctx.cmd.set_entity_pos({boat_id}, 7.4 + math.sin(t * 6.28318) * 0.8, 0.30, 8.0)
    ctx.cmd.set_entity_rotation({boat_id}, t * 45.0, math.sin(t * 6.28318) * 4.0, math.cos(t * 6.28318) * 3.0)
    if tick % 15 == 1 then
        ctx.cmd.spawn_ripple(8.0, 8.0, 0.12, 2.4)
        ctx.cmd.spawn_particle_burst({next_eid}, 24, 8.0, 1.2, 8.0)
    end
    local fx, fy, fz = ctx.world.sample_field(8.0, 0.5, 8.0)
    assert(fx == fx and fy == fy and fz == fz)
end
"#
        ),
    )
    .unwrap();

    // Exercise new V4 CLI commands: scene wind, scene lighting, scene transform
    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "wind",
            "--enabled",
            "true",
            "--strength",
            "1.75",
            "--dir-x",
            "1.0",
            "--dir-z",
            "0.35",
            "--wave-speed",
            "6.0",
        ],
    );
    assert_eq!(code, EXIT_OK, "scene wind failed: {env:?}");

    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "lighting",
            "--time-of-day",
            "0.60",
            "--global-wetness",
            "0.70",
        ],
    );
    assert_eq!(code, EXIT_OK, "scene lighting failed: {env:?}");

    let boat_id_str = boat_id.to_string();
    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "transform",
            &boat_id_str,
            "--pitch",
            "6.0",
            "--roll",
            "-4.0",
        ],
    );
    assert_eq!(code, EXIT_OK, "scene transform failed: {env:?}");

    // 1. Deterministic simulation verification: 120 frames, seed 77, repeated twice
    let (code, env) = cli(
        &dir,
        &[
            "sim",
            "verify",
            "--frames",
            "120",
            "--seed",
            "77",
            "--repeat",
            "2",
        ],
    );
    assert_eq!(code, EXIT_OK, "sim verify failed: {env:?}");
    assert!(env.ok);
    let state_hash = env
        .data
        .as_ref()
        .and_then(|d| d["report"]["state_hash"].as_str())
        .unwrap_or("");
    assert_eq!(state_hash.len(), 64, "expected SHA-256 state_hash");

    // 2. Deterministic multi-frame headless GPU capture: 24 frames, seed 77, 480x270
    let (code1, env1) = cli(
        &dir,
        &[
            "render",
            "capture",
            "--mode",
            "beauty",
            "--frames",
            "24",
            "--seed",
            "77",
            "--width",
            "480",
            "--height",
            "270",
            "--out",
            "captures/v4_run1.png",
        ],
    );
    if code1 == EXIT_RENDER_UNAVAILABLE {
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    assert_eq!(code1, EXIT_OK, "render capture run1 failed: {env1:?}");

    let (code2, env2) = cli(
        &dir,
        &[
            "render",
            "capture",
            "--mode",
            "beauty",
            "--frames",
            "24",
            "--seed",
            "77",
            "--width",
            "480",
            "--height",
            "270",
            "--out",
            "captures/v4_run2.png",
        ],
    );
    assert_eq!(code2, EXIT_OK, "render capture run2 failed: {env2:?}");
    let sha1 = env1
        .data
        .as_ref()
        .and_then(|d| d["pixel_sha256"].as_str())
        .unwrap_or("");
    let sha2 = env2
        .data
        .as_ref()
        .and_then(|d| d["pixel_sha256"].as_str())
        .unwrap_or("");
    assert_eq!(
        sha1, sha2,
        "24-frame V4 capture with identical seed must be byte-identical"
    );
    let png_bytes = env1
        .data
        .as_ref()
        .and_then(|d| d["png_bytes"].as_u64())
        .unwrap_or(0);
    assert!(
        png_bytes > 1000,
        "captured PNG should be non-blank"
    );

    // 3. DebugView::Wetness capture works via CLI
    let (code_w, env_w) = cli(
        &dir,
        &[
            "render",
            "capture",
            "--mode",
            "debug",
            "--debug-view",
            "wetness",
            "--width",
            "480",
            "--height",
            "270",
            "--out",
            "captures/v4_wetness.png",
        ],
    );
    assert_eq!(code_w, EXIT_OK, "wetness debug capture failed: {env_w:?}");
    let sha_w = env_w
        .data
        .as_ref()
        .and_then(|d| d["pixel_sha256"].as_str())
        .unwrap_or("");
    assert_ne!(
        sha_w, sha1,
        "wetness debug view should differ from beauty pass"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v3_templates_remain_backward_compatible_under_v4() {
    for tpl in ["arpg", "tactics", "platformer", "night_raid"] {
        let dir = make_temp_dir(&format!("tpl_{tpl}"));
        let (code, env) = cli(
            &dir,
            &[
                "project",
                "init",
                "--name",
                &format!("Compat_{tpl}"),
                "--template",
                tpl,
            ],
        );
        assert_eq!(code, EXIT_OK, "init {tpl} failed: {env:?}");

        let (code, env) = cli(&dir, &["style", "validate"]);
        assert_eq!(code, EXIT_OK, "style validate {tpl} failed: {env:?}");

        let (code, env) = cli(&dir, &["scene", "validate"]);
        assert_eq!(code, EXIT_OK, "scene validate {tpl} failed: {env:?}");

        let (code, env) = cli(
            &dir,
            &[
                "sim",
                "verify",
                "--frames",
                "60",
                "--seed",
                "42",
                "--repeat",
                "2",
            ],
        );
        assert_eq!(code, EXIT_OK, "sim verify {tpl} failed: {env:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
