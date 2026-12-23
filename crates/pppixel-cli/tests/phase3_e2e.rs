use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pppixel_cli::daemon::{send_rpc, start_daemon_in_background};
use pppixel_cli::protocol::{
    safe_resolve_in_project, EXIT_ASSET_OR_CONFLICT, EXIT_OK, EXIT_SIM_ASSERT,
};
use pppixel_cli::run_cli_args;

fn make_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pppixel_cli_{prefix}_{nanos}"));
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
fn project_lifecycle_optimistic_lock_and_scene_validation() {
    let dir = make_temp_dir("lifecycle");

    let (code, env) = cli(
        &dir,
        &[
            "project",
            "init",
            "--name",
            "AgentDemo",
            "--template",
            "arpg",
            "--style",
            "cozy-pastel",
        ],
    );
    assert_eq!(code, EXIT_OK);
    assert!(env.ok);
    assert_eq!(env.revision, 1);

    // Style validation passes
    let (code, env) = cli(&dir, &["style", "validate"]);
    assert_eq!(code, EXIT_OK);
    assert!(env.ok);

    // Style init with correct expected_revision=1 advances revision -> 2
    let (code, env) = cli(
        &dir,
        &[
            "style",
            "init",
            "--preset",
            "neon-noir",
            "--expected-revision",
            "1",
        ],
    );
    assert_eq!(code, EXIT_OK);
    assert_eq!(env.revision, 2);

    // Stale expected_revision=1 MUST fail with exit code 3 & REVISION_CONFLICT
    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "lighting",
            "--night",
            "0.9",
            "--expected-revision",
            "1",
        ],
    );
    assert_eq!(code, EXIT_ASSET_OR_CONFLICT);
    assert!(!env.ok);
    assert_eq!(env.error.as_ref().unwrap().code, "REVISION_CONFLICT");
    assert_eq!(env.revision, 2);

    // Place two overlapping Solid entities -> scene validate catches illegal interpenetration
    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "place",
            "CrateA",
            "--x",
            "2.0",
            "--z",
            "18.0",
            "--solid",
            "true",
            "--expected-revision",
            "2",
        ],
    );
    assert_eq!(code, EXIT_OK);
    assert_eq!(env.revision, 3);

    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "place",
            "CrateB",
            "--x",
            "2.1",
            "--z",
            "18.0",
            "--solid",
            "true",
            "--expected-revision",
            "3",
        ],
    );
    assert_eq!(code, EXIT_OK);
    assert_eq!(env.revision, 4);
    let crate_b_id = env.data.as_ref().unwrap()["entity_id"].as_u64().unwrap();

    let (code, env) = cli(&dir, &["scene", "validate"]);
    assert_eq!(code, EXIT_ASSET_OR_CONFLICT);
    assert!(!env.ok);
    assert!(env.error.as_ref().unwrap().message.contains("Solid-vs-Solid"));

    // Move CrateB away via scene transform -> scene validate now succeeds
    let id_str = crate_b_id.to_string();
    let (code, env) = cli(
        &dir,
        &[
            "scene",
            "transform",
            &id_str,
            "--x",
            "18.5",
            "--z",
            "18.0",
            "--expected-revision",
            "4",
        ],
    );
    assert_eq!(code, EXIT_OK);
    assert_eq!(env.revision, 5);

    let (code, env) = cli(&dir, &["scene", "validate"]);
    assert_eq!(code, EXIT_OK);
    assert!(env.ok);

    // Build PPPAK v2 & native dist
    let (code, env) = cli(&dir, &["build", "pack", "--out", "dist/demo.pppak"]);
    assert_eq!(code, EXIT_OK);
    assert!(dir.join("dist/demo.pppak").is_file());
    assert_eq!(env.data.as_ref().unwrap()["format"], "PPPAK v2");

    let (code, _) = cli(&dir, &["build", "native", "--out", "dist/native"]);
    assert_eq!(code, EXIT_OK);
    assert!(dir.join("dist/native/game.pppak").is_file());
    assert!(dir.join("dist/native/bundle.meta.json").is_file());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_traversal_and_symlink_escape_are_rejected() {
    let dir = make_temp_dir("path_guard");
    let outside = make_temp_dir("outside_secret");
    fs::write(outside.join("secret.txt"), "top_secret").unwrap();

    let (code, _) = cli(&dir, &["project", "init", "--name", "SafeProj"]);
    assert_eq!(code, EXIT_OK);

    // Parent traversal rejected
    let err = safe_resolve_in_project(&dir, Path::new("../outside_secret/secret.txt")).unwrap_err();
    assert_eq!(err.exit_code, EXIT_ASSET_OR_CONFLICT);
    assert_eq!(err.error.code, "PATH_ESCAPE");

    // Absolute path outside project rejected
    let err = safe_resolve_in_project(&dir, &outside.join("secret.txt")).unwrap_err();
    assert_eq!(err.exit_code, EXIT_ASSET_OR_CONFLICT);
    assert_eq!(err.error.code, "PATH_ESCAPE");

    // Symlink pointing outside project rejected
    #[cfg(unix)]
    {
        let link_path = dir.join("assets/escape_link");
        std::os::unix::fs::symlink(&outside, &link_path).unwrap();
        let err = safe_resolve_in_project(&dir, Path::new("assets/escape_link/secret.txt"))
            .unwrap_err();
        assert_eq!(err.exit_code, EXIT_ASSET_OR_CONFLICT);
        assert_eq!(err.error.code, "PATH_ESCAPE");

        // Also verify CLI command refuses writing through symlink
        let (code, env) = cli(
            &dir,
            &["build", "pack", "--out", "assets/escape_link/pwned.pppak"],
        );
        assert_eq!(code, EXIT_ASSET_OR_CONFLICT);
        assert_eq!(env.error.as_ref().unwrap().code, "PATH_ESCAPE");
    }

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn sim_verify_600_frames_determinism_and_watchdog_failure() {
    let dir = make_temp_dir("sim_verify");
    let (code, _) = cli(&dir, &["project", "init", "--name", "SimProj"]);
    assert_eq!(code, EXIT_OK);

    let (code, env) = cli(
        &dir,
        &["sim", "verify", "--frames", "600", "--repeat", "2", "--seed", "777"],
    );
    assert_eq!(code, EXIT_OK);
    assert!(env.ok);
    let data = env.data.as_ref().unwrap();
    assert_eq!(data["deterministic"], true);
    assert_eq!(data["report"]["frames_simulated"], 600);
    assert_eq!(data["report"]["script_executed"], true);

    // Infinite loop Luau script must trip Watchdog and exit with code 4
    fs::write(
        dir.join("scripts/infinite.luau"),
        "local M = {}\nfunction M.on_fixed_update(ctx, dt)\n  while true do end\nend\nreturn M\n",
    )
    .unwrap();
    let (code, env) = cli(
        &dir,
        &[
            "sim",
            "verify",
            "--script",
            "scripts/infinite.luau",
            "--frames",
            "5",
        ],
    );
    assert_eq!(code, EXIT_SIM_ASSERT);
    assert!(!env.ok);
    assert!(env.error.as_ref().unwrap().message.contains("watchdog"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn daemon_loopback_auth_prewarmed_render_capture_and_latency() {
    let dir = make_temp_dir("daemon_render");
    let (code, _) = cli(&dir, &["project", "init", "--name", "DaemonRender"]);
    assert_eq!(code, EXIT_OK);

    let daemon = start_daemon_in_background(&dir, 0, true).unwrap();
    let addr = daemon.descriptor.addr.clone();
    let token = daemon.descriptor.token.clone();
    assert!(addr.starts_with("127.0.0.1:"));

    // Bad token must be rejected
    let bad = send_rpc(&addr, "wrong_token", &["daemon".into(), "status".into()]).unwrap();
    assert_eq!(bad.exit_code, EXIT_ASSET_OR_CONFLICT);
    assert_eq!(bad.envelope.error.as_ref().unwrap().code, "UNAUTHORIZED");

    // Valid token gets status
    let status = send_rpc(&addr, &token, &["daemon".into(), "status".into()]).unwrap();
    assert_eq!(status.exit_code, EXIT_OK);
    assert!(status.envelope.ok);
    let gpu_ready = status.envelope.data.as_ref().unwrap()["gpu_prewarmed"]
        .as_bool()
        .unwrap_or(false);

    if gpu_ready {
        // Warmup capture
        let first = send_rpc(
            &addr,
            &token,
            &[
                "render".into(),
                "capture".into(),
                "--mode".into(),
                "beauty".into(),
                "--out".into(),
                "captures/warm0.png".into(),
            ],
        )
        .unwrap();
        assert_eq!(first.exit_code, EXIT_OK);
        assert!(dir.join("captures/warm0.png").is_file());

        // Measure warm-state capture latency via daemon
        let t0 = Instant::now();
        let second = send_rpc(
            &addr,
            &token,
            &[
                "render".into(),
                "capture".into(),
                "--mode".into(),
                "beauty".into(),
                "--out".into(),
                "captures/warm1.png".into(),
            ],
        )
        .unwrap();
        let rpc_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(second.exit_code, EXIT_OK);
        let render_ms = second.envelope.data.as_ref().unwrap()["render_ms"]
            .as_f64()
            .unwrap();
        eprintln!(
            "[pppixeld warm render] backend={} render_ms={:.2}ms rpc_total_ms={:.2}ms",
            second.envelope.backend, render_ms, rpc_ms
        );

        // Deterministic pixel hash across identical warm captures on same backend
        assert_eq!(
            first.envelope.data.as_ref().unwrap()["pixel_sha256"],
            second.envelope.data.as_ref().unwrap()["pixel_sha256"]
        );

        // Verify debug + guide + turntable modes work cleanly
        let debug_cap = send_rpc(
            &addr,
            &token,
            &[
                "render".into(),
                "capture".into(),
                "--mode".into(),
                "debug".into(),
                "--debug-view".into(),
                "normals".into(),
                "--out".into(),
                "captures/normals.png".into(),
            ],
        )
        .unwrap();
        assert_eq!(debug_cap.exit_code, EXIT_OK);
        assert!(dir.join("captures/normals.png").is_file());

        let guide_cap = send_rpc(
            &addr,
            &token,
            &[
                "render".into(),
                "capture".into(),
                "--mode".into(),
                "guide".into(),
                "--width".into(),
                "160".into(),
                "--height".into(),
                "120".into(),
                "--out".into(),
                "captures/guide.png".into(),
            ],
        )
        .unwrap();
        assert_eq!(guide_cap.exit_code, EXIT_OK);
        assert_eq!(guide_cap.envelope.data.as_ref().unwrap()["width"], 480);
        assert_eq!(guide_cap.envelope.data.as_ref().unwrap()["height"], 240);
        assert!(dir.join("captures/guide.png").is_file());

        let turntable_cap = send_rpc(
            &addr,
            &token,
            &[
                "render".into(),
                "capture".into(),
                "--mode".into(),
                "turntable".into(),
                "--width".into(),
                "160".into(),
                "--height".into(),
                "120".into(),
                "--out".into(),
                "captures/turntable.png".into(),
            ],
        )
        .unwrap();
        assert_eq!(turntable_cap.exit_code, EXIT_OK);
        assert_eq!(turntable_cap.envelope.data.as_ref().unwrap()["width"], 640);
        assert_eq!(turntable_cap.envelope.data.as_ref().unwrap()["height"], 240);
        assert!(dir.join("captures/turntable.png").is_file());
    }

    // Clean shutdown via daemon stop RPC
    let stop = send_rpc(&addr, &token, &["daemon".into(), "stop".into()]).unwrap();
    assert_eq!(stop.exit_code, EXIT_OK);
    daemon.stop();
    let _ = fs::remove_dir_all(&dir);
}
