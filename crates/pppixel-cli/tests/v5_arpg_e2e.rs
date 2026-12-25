use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use image::{Rgba, RgbaImage};
use pppixel_cli::agent_api::dispatch_cli;
use pppixel_cli::headless::compute_ssim_rgba;
use pppixel_cli::protocol::{
    EXIT_QUALITY_GATE, EXIT_REVISION_CONFLICT, EXIT_SCHEMA_OR_ARCHIVE,
};
use pppixel_runtime::{PakVfs, ProjectSource, RuntimeEngine};

fn temp_project(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "pppixel_cli_e2e_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run(argv: &[&str]) -> pppixel_cli::protocol::ApiEnvelope {
    let s: Vec<String> = argv.iter().map(|x| x.to_string()).collect();
    dispatch_cli(&s, None).expect("cli command should succeed")
}

fn make_knight_sprite() -> RgbaImage {
    let mut img = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
    for y in 4..30 {
        for x in 10..22 {
            let color = if y < 12 {
                Rgba([206, 214, 224, 255])
            } else if y < 22 {
                Rgba([62, 92, 148, 255])
            } else {
                Rgba([88, 62, 44, 255])
            };
            img.put_pixel(x, y, color);
        }
    }
    img
}

#[test]
fn v5_end_to_end_cuj_project_bake_scene_verify_render_and_desktop_build() {
    let sh = run(&["shaders", "validate"]);
    assert!(sh.ok);

    let root = temp_project("cuj");
    let root_str = root.to_string_lossy().to_string();

    let init = run(&["project", "init", &root_str, "--name", "HarborE2E"]);
    assert!(init.ok);
    assert_eq!(init.data["schema_version"], 4);

    let knight_path = root.join("assets/sources/knight.png");
    make_knight_sprite().save(&knight_path).unwrap();
    let baked = run(&["asset", "bake", &root_str]);
    assert!(baked.ok);
    assert_eq!(baked.data["baked_assets"], 1);

    let add1 = run(&[
        "scene",
        "add-entity",
        &root_str,
        "--name",
        "hero",
        "--asset",
        "knight",
        "--x",
        "4.0",
        "--y",
        "4.0",
        "--player",
        "--expected-revision",
        "2",
    ]);
    assert!(add1.ok);
    assert_eq!(add1.data["revision"], 3);

    let stale_argv: Vec<String> = [
        "scene",
        "add-entity",
        &root_str,
        "--name",
        "stale",
        "--asset",
        "knight",
        "--x",
        "1.0",
        "--y",
        "1.0",
        "--expected-revision",
        "2",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    let fail = dispatch_cli(&stale_argv, None).unwrap_err();
    assert_eq!(fail.exit_code, EXIT_REVISION_CONFLICT);
    assert!(fail.error.retryable);

    let sim = run(&[
        "sim",
        "verify",
        &root_str,
        "--frames",
        "60",
        "--strict-stateless",
    ]);
    assert!(sim.ok);
    assert_eq!(sim.data["stateless_parity_ok"], true);

    let comp_png = root.join("out/composite.png");
    let stage_png = root.join("out/stage.png");
    let ui_png = root.join("out/ui.png");
    let normal_png = root.join("out/normal.png");

    let r_comp = run(&[
        "render",
        "capture",
        &root_str,
        "--layer",
        "composite",
        "--viewport",
        "960x540",
        "--out",
        &comp_png.to_string_lossy(),
    ]);
    assert!(r_comp.ok);
    assert!(r_comp.data["non_zero_pixels"].as_u64().unwrap() > 1000);

    let r_stage = run(&[
        "render",
        "capture",
        &root_str,
        "--layer",
        "stage",
        "--out",
        &stage_png.to_string_lossy(),
    ]);
    assert!(r_stage.ok);

    let r_ui = run(&[
        "render",
        "capture",
        &root_str,
        "--layer",
        "ui",
        "--viewport",
        "960x540",
        "--out",
        &ui_png.to_string_lossy(),
    ]);
    assert!(r_ui.ok);

    let r_norm = run(&[
        "render",
        "capture",
        &root_str,
        "--layer",
        "stage",
        "--debug",
        "normal",
        "--out",
        &normal_png.to_string_lossy(),
    ]);
    assert!(r_norm.ok);

    let img_a = image::open(&comp_png).unwrap().to_rgba8();
    assert!((compute_ssim_rgba(&img_a, &img_a) - 1.0).abs() < 1e-5);

    let dist_dir = root.join("dist");
    let built = run(&[
        "build",
        "desktop",
        &root_str,
        "--out",
        &dist_dir.to_string_lossy(),
        "--allow-missing-player",
    ]);
    assert!(built.ok);
    let pak_path = dist_dir.join("game.pppak");
    let vfs = PakVfs::from_file(&pak_path).unwrap();
    let rt = RuntimeEngine::load_from_source(&ProjectSource::Pak(vfs), 42).unwrap();
    assert_eq!(rt.project.project_name, "HarborE2E");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn v5_tier1_tier2_quality_gate_schema_rejection_and_flagship_slice() {
    let root = temp_project("tiers_gates");
    let root_str = root.to_string_lossy().to_string();
    assert!(run(&["project", "init", &root_str, "--name", "TierGateE2E"]).ok);

    // 1. Tier 1 Aseprite import (reusing flagship binary knight.aseprite) + Tier 2 Blueprint bake.
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let harbor_dir = workspace_root.join("templates/arpg_harbor_slice");
    let ase_src = harbor_dir.join("assets/sources/knight.aseprite");
    let imp_ase = run(&[
        "asset",
        "import-aseprite",
        &root_str,
        "--file",
        &ase_src.to_string_lossy(),
    ]);
    assert!(imp_ase.ok);

    // Copy a Tier 2 blueprint + PNG and a Tiled .tmj map.
    std::fs::copy(
        harbor_dir.join("assets/sources/harbor_tavern.png"),
        root.join("assets/sources/harbor_tavern.png"),
    )
    .unwrap();
    std::fs::copy(
        harbor_dir.join("assets/sources/harbor_tavern.blueprint.json"),
        root.join("assets/sources/harbor_tavern.blueprint.json"),
    )
    .unwrap();
    std::fs::copy(
        harbor_dir.join("assets/sources/harbor_tiles.png"),
        root.join("assets/sources/harbor_tiles.png"),
    )
    .unwrap();
    let baked = run(&["asset", "bake", &root_str]);
    assert!(baked.ok);
    assert!(baked.data["baked_assets"].as_u64().unwrap() >= 3);

    let tmj_src = harbor_dir.join("assets/sources/harbor_map.tmj");
    let imp_tmj = run(&[
        "asset",
        "import-tiled",
        &root_str,
        "--file",
        &tmj_src.to_string_lossy(),
        "--tileset",
        "harbor_tiles",
    ]);
    assert!(imp_tmj.ok);

    // 2. Quality gate rejection (`AlphaFringeGate` -> EXIT_QUALITY_GATE = 12).
    let mut soft = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
    for y in 4..28 {
        for x in 4..28 {
            // Heavy semi-transparent alpha halo band triggers AlphaFringeGate.
            let alpha = if x == 4 || x == 27 || y == 4 || y == 27 || x == 5 || x == 26 {
                96
            } else {
                255
            };
            soft.put_pixel(x, y, Rgba([180, 120, 90, alpha]));
        }
    }
    soft.save(root.join("assets/sources/bad_fringe.png")).unwrap();
    let bake_err = dispatch_cli(
        &["asset".into(), "bake".into(), root_str.clone()],
        None,
    )
    .unwrap_err();
    assert_eq!(bake_err.exit_code, EXIT_QUALITY_GATE);
    assert!(!bake_err.error.retryable);
    std::fs::remove_file(root.join("assets/sources/bad_fringe.png")).unwrap();

    // 3. Legacy Schema v3 scene rejection -> EXIT_SCHEMA_OR_ARCHIVE = 13.
    std::fs::write(
        root.join("scenes/main.scene.json"),
        r#"{"schema_version": 3, "name": "legacy_voxel"}"#,
    )
    .unwrap();
    let schema_err = dispatch_cli(&["scene".into(), "info".into(), root_str.clone()], None)
        .unwrap_err();
    assert_eq!(schema_err.exit_code, EXIT_SCHEMA_OR_ARCHIVE);

    // 4. Legacy PPPAK v2 rejection -> EngineError::IncompatibleArchive.
    let legacy_pak = root.join("legacy_v2.pppak");
    let mut hdr = Vec::new();
    hdr.extend_from_slice(b"PPPK");
    hdr.extend_from_slice(&2u32.to_le_bytes());
    std::fs::write(&legacy_pak, &hdr).unwrap();
    let pak_err = PakVfs::from_file(&legacy_pak).unwrap_err();
    assert!(
        matches!(
            pak_err,
            pppixel_core::EngineError::IncompatibleArchiveVersion {
                found: 2,
                expected: 3,
                ..
            }
        ),
        "expected IncompatibleArchiveVersion, got {pak_err:?}"
    );
    let cli_pak_err = pppixel_cli::protocol::CliFailure::from_engine("pak.open", &pak_err);
    assert_eq!(cli_pak_err.exit_code, EXIT_SCHEMA_OR_ARCHIVE);

    // 5. Flagship `templates/arpg_harbor_slice` strict-stateless verification + desktop bundle.
    let harbor_str = harbor_dir.to_string_lossy().to_string();
    let sim = run(&[
        "sim",
        "verify",
        &harbor_str,
        "--frames",
        "120",
        "--strict-stateless",
    ]);
    assert!(sim.ok);
    assert_eq!(sim.data["stateless_parity_ok"], true);

    let harbor_dist = root.join("harbor_dist");
    let built = run(&[
        "build",
        "desktop",
        &harbor_str,
        "--out",
        &harbor_dist.to_string_lossy(),
        "--allow-missing-player",
    ]);
    assert!(built.ok);
    let harbor_vfs = PakVfs::from_file(&harbor_dist.join("game.pppak")).unwrap();
    let mut harbor_rt =
        RuntimeEngine::load_from_source(&ProjectSource::Pak(harbor_vfs), 42).unwrap();
    assert!(harbor_rt.registry.anim_sets.contains_key("knight"));
    assert!(harbor_rt.registry.anim_sets.contains_key("raider"));

    // Verify WASD directional facing updates (not locked South) & sword hitbox follows facing.
    let player_eid = harbor_rt
        .sim
        .entities
        .iter()
        .find_map(|(id, e)| e.is_player.then_some(id))
        .unwrap();
    harbor_rt
        .step_fixed(&pppixel_core::InputFrame {
            move_vec: [1.0, 0.0],
            pressed: vec![pppixel_core::InputAction::PrimaryAttack],
            ..pppixel_core::InputFrame::default()
        })
        .unwrap();
    assert_eq!(
        harbor_rt.sim.entities.get(player_eid).unwrap().facing,
        pppixel_core::Facing8::East
    );
    let hb_east = harbor_rt
        .sim
        .combat_states
        .get(player_eid)
        .unwrap()
        .active_hitbox
        .as_ref()
        .expect("slash hitbox active");
    assert!(
        hb_east.offset[0] > 0.5,
        "hitbox should face East, got {:?}",
        hb_east.offset
    );

    // Verify equipment panel closes & reopens cleanly via button click AND OpenMenu hotkey (`KeyI`/`Escape`).
    harbor_rt.rebuild_ui_nodes([1280, 720]);
    assert!(harbor_rt.ui_roots.iter().any(|n| n.id == "equipment_panel"));
    harbor_rt
        .step_fixed(&pppixel_core::InputFrame {
            ui_intents: vec![pppixel_core::UiIntent {
                kind: "toggle_equipment".into(),
                payload: "toggle".into(),
            }],
            ..pppixel_core::InputFrame::default()
        })
        .unwrap();
    harbor_rt.rebuild_ui_nodes([1280, 720]);
    assert!(
        !harbor_rt.ui_roots.iter().any(|n| n.id == "equipment_panel"),
        "equipment panel should close on button toggle"
    );
    harbor_rt
        .step_fixed(&pppixel_core::InputFrame {
            pressed: vec![pppixel_core::InputAction::OpenMenu],
            ..pppixel_core::InputFrame::default()
        })
        .unwrap();
    harbor_rt.rebuild_ui_nodes([1280, 720]);
    assert!(
        harbor_rt.ui_roots.iter().any(|n| n.id == "equipment_panel"),
        "equipment panel should reopen on OpenMenu hotkey"
    );

    // Verify PakVfs save_slot / load_slot uses user-writable save_dir and resyncs time_sec.
    harbor_rt
        .step_fixed(&pppixel_core::InputFrame::default())
        .unwrap();
    harbor_rt.save_slot("pak_slot_1").unwrap();
    let saved_t = harbor_rt.time_sec;
    harbor_rt
        .step_fixed(&pppixel_core::InputFrame::default())
        .unwrap();
    assert!(harbor_rt.time_sec > saved_t);
    harbor_rt.load_slot("pak_slot_1").unwrap();
    assert!((harbor_rt.time_sec - saved_t).abs() < 1e-6);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn v5_pppixeld_http_health_rpc_and_scope_enforcement() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let harbor_dir = workspace_root.join("templates/arpg_harbor_slice");
    let daemon_bin = env!("CARGO_BIN_EXE_pppixeld");

    let mut child = Command::new(daemon_bin)
        .arg("--project")
        .arg(&harbor_dir)
        .arg("--port")
        .arg("0")
        .arg("--no-gpu")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pppixeld");

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut ready_line = String::new();
    reader.read_line(&mut ready_line).unwrap();
    let ready: serde_json::Value = serde_json::from_str(ready_line.trim()).unwrap();
    let port = ready["port"].as_u64().unwrap() as u16;

    let http_req = |req: &str| -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        resp
    };

    let health = http_req("GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"status\":\"ok\""));

    // Valid scoped RPC without explicit project arg auto-injects daemon project_root.
    let body_ok = r#"{"argv":["scene","info"]}"#;
    let rpc_ok = http_req(&format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_ok.len(),
        body_ok
    ));
    assert!(rpc_ok.starts_with("HTTP/1.1 200 OK"));
    assert!(rpc_ok.contains("\"ok\":true"));

    // Out-of-project path escape must be rejected (HTTP 400).
    let body_escape = r#"{"argv":["scene","info","/tmp"]}"#;
    let rpc_escape = http_req(&format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_escape.len(),
        body_escape
    ));
    assert!(rpc_escape.starts_with("HTTP/1.1 400"));
    assert!(rpc_escape.contains("\"ok\":false"));

    // Non-existent relative `..` escape must be rejected (HTTP 400).
    let body_dotdot = r#"{"argv":["project","init","../pppixel_escaped_test"]}"#;
    let rpc_dotdot = http_req(&format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_dotdot.len(),
        body_dotdot
    ));
    assert!(rpc_dotdot.starts_with("HTTP/1.1 400"));
    assert!(rpc_dotdot.contains("\"ok\":false"));

    // Path-valued flags (`--out`, `--file`) escaping project root must be rejected (HTTP 400).
    let body_out_escape = r#"{"argv":["render","capture","--out","/tmp/pppixel_escaped.png"]}"#;
    let rpc_out_escape = http_req(&format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_out_escape.len(),
        body_out_escape
    ));
    assert!(rpc_out_escape.starts_with("HTTP/1.1 400"));
    assert!(rpc_out_escape.contains("\"ok\":false"));

    let body_file_escape = r#"{"argv":["asset","import-tiled","--file","/etc/passwd"]}"#;
    let rpc_file_escape = http_req(&format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_file_escape.len(),
        body_file_escape
    ));
    assert!(rpc_file_escape.starts_with("HTTP/1.1 400"));
    assert!(rpc_file_escape.contains("\"ok\":false"));

    let _ = http_req("POST /shutdown HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let status = child.wait().unwrap();
    assert!(status.success());
}
