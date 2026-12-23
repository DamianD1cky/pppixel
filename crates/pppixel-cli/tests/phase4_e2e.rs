use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pppixel_cli::protocol::{EXIT_ASSET_OR_CONFLICT, EXIT_OK};
use pppixel_cli::run_cli_args;
use pppixel_core::VoxMeta;
use pppixel_vox_compiler::RgbaImage;
use serde_json::json;

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_project_dir(tag: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pppixel_phase4_{tag}_{}_{}",
        std::process::id(),
        seq
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp project dir");
    dir
}

fn run_cmd(project_dir: &Path, args: &[&str]) -> (i32, pppixel_cli::protocol::ApiEnvelope) {
    let mut full = vec![
        "--project".to_string(),
        project_dir.display().to_string(),
        "--no-daemon".to_string(),
        "--json".to_string(),
    ];
    full.extend(args.iter().map(|s| s.to_string()));
    let (code, env, _) = run_cli_args(&full);
    (code, env)
}

fn filled_image(w: u32, h: u32, rgba: [u8; 4]) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.set_pixel(x, y, rgba);
        }
    }
    img
}

fn make_rect_view(w: u32, h: u32, x0: u32, y0: u32, rw: u32, rh: u32, fg: [u8; 4]) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in y0..(y0 + rh).min(h) {
        for x in x0..(x0 + rw).min(w) {
            img.set_pixel(x, y, fg);
        }
    }
    img
}

fn make_3x2_painted_sheet(tile_w: u32, tile_h: u32) -> RgbaImage {
    let mut sheet = RgbaImage::new(tile_w * 3, tile_h * 2);
    // 6 consistent orthographic silhouettes matching front,right,back,left,top,diag45
    let colors: [[u8; 4]; 6] = [
        [210, 140, 95, 255],  // front terracotta
        [185, 130, 90, 255],  // right timber
        [195, 135, 92, 255],  // back plaster
        [180, 125, 88, 255],  // left timber
        [168, 72, 62, 255],   // top roof
        [200, 136, 94, 255],  // diag45
    ];
    for (idx, col) in colors.iter().enumerate() {
        let ox = ((idx as u32) % 3) * tile_w;
        let oy = ((idx as u32) / 3) * tile_h;
        for y in 8..(tile_h - 8) {
            for x in 8..(tile_w - 8) {
                let mut c = *col;
                // Add gentle directional gradient to verify de-lighting normalizes it cleanly
                let shade = ((x as i32 - (tile_w as i32 / 2)) / 3).clamp(-16, 16);
                c[0] = (c[0] as i32 + shade).clamp(0, 255) as u8;
                c[1] = (c[1] as i32 + shade).clamp(0, 255) as u8;
                c[2] = (c[2] as i32 + shade).clamp(0, 255) as u8;
                sheet.set_pixel(ox + x, oy + y, c);
            }
        }
    }
    sheet
}

#[test]
fn phase4_inverted_closed_loop_build_guide_project_inspect_turntable() {
    let dir = temp_project_dir("closed_loop");

    // 1. Initialize project
    let (code, env) = run_cmd(
        &dir,
        &[
            "project",
            "init",
            "--name",
            "phase4_demo",
            "--template",
            "arpg",
            "--style",
            "cozy-pastel",
        ],
    );
    assert_eq!(code, EXIT_OK, "project init failed: {env:?}");

    // 2. Parametric graybox build (`vox build --preset cottage`)
    let (code, env) = run_cmd(
        &dir,
        &[
            "vox",
            "build",
            "--preset",
            "cottage",
            "--out",
            "assets/vox/cottage_graybox.vox",
            "--expected-revision",
            "1",
        ],
    );
    assert_eq!(code, EXIT_OK, "vox build failed: {env:?}");
    assert_eq!(env.revision, 2);
    let graybox_vox = dir.join("assets/vox/cottage_graybox.vox");
    let graybox_meta = dir.join("assets/vox/cottage_graybox.vox.meta.json");
    assert!(graybox_vox.exists(), "graybox .vox must exist");
    assert!(graybox_meta.exists(), "graybox .vox.meta.json must exist");
    let meta: VoxMeta =
        serde_json::from_str(&fs::read_to_string(&graybox_meta).unwrap()).expect("valid meta");
    assert_eq!(meta.asset, "assets/vox/cottage_graybox.vox");

    // 3. Render 6-view orthographic normal guide directly from the standalone .vox
    let (code, env) = run_cmd(
        &dir,
        &[
            "render",
            "capture",
            "--vox",
            "assets/vox/cottage_graybox.vox",
            "--mode",
            "guide",
            "--width",
            "120",
            "--height",
            "90",
            "--out",
            "captures/cottage_guide.png",
        ],
    );
    assert_eq!(code, EXIT_OK, "render guide failed: {env:?}");
    let guide_png = dir.join("captures/cottage_guide.png");
    assert!(guide_png.exists(), "guide sheet png must exist");
    let guide_img = RgbaImage::decode_png(&fs::read(&guide_png).unwrap()).expect("decode guide png");
    assert_eq!(guide_img.width, 360);
    assert_eq!(guide_img.height, 180);

    // 4. Write deterministic painted 3x2 sheet + explicit emissive & relief masks, then run `vox project`
    let painted_dir = dir.join("assets/painted");
    let masks_dir = dir.join("assets/masks");
    fs::create_dir_all(&painted_dir).unwrap();
    fs::create_dir_all(&masks_dir).unwrap();

    let sheet = make_3x2_painted_sheet(64, 64);
    fs::write(
        painted_dir.join("cottage_sheet.png"),
        sheet.encode_png().unwrap(),
    )
    .unwrap();

    let emissive_mask = make_rect_view(64, 64, 24, 26, 16, 14, [255, 255, 255, 255]);
    fs::write(
        masks_dir.join("e_front.png"),
        emissive_mask.encode_png().unwrap(),
    )
    .unwrap();

    let mut relief_mask = filled_image(64, 64, [128, 128, 128, 255]);
    for y in 20..30 {
        for x in 14..22 {
            relief_mask.set_pixel(x, y, [220, 220, 220, 255]);
        }
    }
    fs::write(
        masks_dir.join("r_front.png"),
        relief_mask.encode_png().unwrap(),
    )
    .unwrap();

    let (code, env) = run_cmd(
        &dir,
        &[
            "vox",
            "project",
            "--graybox",
            "assets/vox/cottage_graybox.vox",
            "--sheet",
            "assets/painted/cottage_sheet.png",
            "--grid",
            "3,2",
            "--order",
            "front,right,back,left,top,diag45",
            "--emissive-mask",
            "front:assets/masks/e_front.png",
            "--relief-mask",
            "front:assets/masks/r_front.png",
            "--out",
            "assets/vox/cottage.vox",
            "--expected-revision",
            "2",
        ],
    );
    assert_eq!(code, EXIT_OK, "vox project failed: {env:?}");
    assert_eq!(env.revision, 3);
    let data = env.data.as_ref().unwrap();
    assert!(
        data["registration"]["min_iou"].as_f64().unwrap() >= 0.78,
        "registration min_iou must pass 0.78 gate: {data}"
    );
    assert!(
        data["relief"]["emissive_stamped"].as_u64().unwrap() > 0,
        "explicit emissive mask must stamp emissive voxels: {data}"
    );
    assert!(
        data["relief"]["relief_extruded"].as_u64().unwrap() > 0,
        "explicit relief mask must extrude voxels: {data}"
    );

    // 5. Inspect painted asset strictly
    let (code, env) = run_cmd(
        &dir,
        &["vox", "inspect", "assets/vox/cottage.vox", "--strict"],
    );
    assert_eq!(code, EXIT_OK, "vox inspect --strict failed: {env:?}");
    let report = &env.data.as_ref().unwrap()["report"];
    assert_eq!(report["passed"], json!(true));
    assert_eq!(report["floating_islands"], json!(0));
    assert_eq!(report["palette_compatible"], json!(true));

    // 6. Render 8-angle turntable directly from the finalized painted .vox
    let (code, env) = run_cmd(
        &dir,
        &[
            "render",
            "capture",
            "--vox",
            "assets/vox/cottage.vox",
            "--mode",
            "turntable",
            "--width",
            "120",
            "--height",
            "90",
            "--out",
            "captures/cottage_turntable.png",
        ],
    );
    assert_eq!(code, EXIT_OK, "render turntable failed: {env:?}");
    let tt_png = dir.join("captures/cottage_turntable.png");
    assert!(tt_png.exists(), "turntable png must exist");
    let tt_img = RgbaImage::decode_png(&fs::read(&tt_png).unwrap()).expect("decode turntable png");
    assert_eq!(tt_img.width, 480);
    assert_eq!(tt_img.height, 180);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase4_from_views_iou_gate_and_assemble() {
    let dir = temp_project_dir("from_views_assemble");
    let (code, env) = run_cmd(&dir, &["project", "init", "--name", "carve_test"]);
    assert_eq!(code, EXIT_OK, "project init failed: {env:?}");

    let views_dir = dir.join("assets/views");
    fs::create_dir_all(&views_dir).unwrap();

    // Consistent 4 views (tall pillar)
    let pillar = make_rect_view(48, 48, 12, 6, 24, 36, [120, 170, 210, 255]);
    let pillar_png = pillar.encode_png().unwrap();
    for name in ["front.png", "back.png", "left.png", "right.png"] {
        fs::write(views_dir.join(name), &pillar_png).unwrap();
    }

    // Passing `vox from-views`
    let (code, env) = run_cmd(
        &dir,
        &[
            "vox",
            "from-views",
            "--name",
            "pillar",
            "--front",
            "assets/views/front.png",
            "--back",
            "assets/views/back.png",
            "--left",
            "assets/views/left.png",
            "--right",
            "assets/views/right.png",
            "--height-vox",
            "24",
            "--out",
            "assets/vox/pillar.vox",
        ],
    );
    assert_eq!(code, EXIT_OK, "vox from-views failed: {env:?}");
    assert!(dir.join("assets/vox/pillar.vox").exists());
    assert!(dir.join("assets/vox/pillar.vox.meta.json").exists());

    // Failing IoU 0.78 gate: back view is a thin L-shape whose normalized silhouette diverges sharply from a solid rectangle
    let mut bad_back = RgbaImage::new(48, 48);
    for y in 6..42 {
        for x in 12..18 {
            bad_back.set_pixel(x, y, [120, 170, 210, 255]);
        }
    }
    for y in 36..42 {
        for x in 12..36 {
            bad_back.set_pixel(x, y, [120, 170, 210, 255]);
        }
    }
    fs::write(views_dir.join("bad_back.png"), bad_back.encode_png().unwrap()).unwrap();
    let (code, env) = run_cmd(
        &dir,
        &[
            "vox",
            "from-views",
            "--name",
            "bad_pillar",
            "--front",
            "assets/views/front.png",
            "--back",
            "assets/views/bad_back.png",
            "--mismatch-out",
            "captures/iou_mismatch.png",
            "--out",
            "assets/vox/bad_pillar.vox",
        ],
    );
    assert_eq!(
        code, EXIT_ASSET_OR_CONFLICT,
        "inconsistent views must fail IoU 0.78 gate with exit 3: {env:?}"
    );
    assert!(
        dir.join("captures/iou_mismatch.png").exists(),
        "IoU failure must emit RGB mismatch diagnostic PNG"
    );

    // Multi-part `vox assemble` using AssembleSpec JSON
    let specs_dir = dir.join("specs");
    fs::create_dir_all(&specs_dir).unwrap();
    let assemble_spec = json!({
        "name": "twin_pillars",
        "collider_layer": "solid",
        "ground_align": true,
        "parts": [
            { "path": "assets/vox/pillar.vox", "part_id": 1, "offset": [0, 0, 0], "rot_y_deg": 0 },
            { "path": "assets/vox/pillar.vox", "part_id": 2, "offset": [12, 0, 0], "rot_y_deg": 90 }
        ]
    });
    fs::write(
        specs_dir.join("twin_pillars.json"),
        serde_json::to_vec_pretty(&assemble_spec).unwrap(),
    )
    .unwrap();

    let (code, env) = run_cmd(
        &dir,
        &[
            "vox",
            "assemble",
            "--spec",
            "specs/twin_pillars.json",
            "--out",
            "assets/vox/twin_pillars.vox",
        ],
    );
    assert_eq!(code, EXIT_OK, "vox assemble failed: {env:?}");
    assert!(dir.join("assets/vox/twin_pillars.vox").exists());
    assert!(dir.join("assets/vox/twin_pillars.vox.meta.json").exists());

    // Strict inspect on assembled asset
    let (code, env) = run_cmd(
        &dir,
        &["vox", "inspect", "assets/vox/twin_pillars.vox", "--strict"],
    );
    assert_eq!(code, EXIT_OK, "assembled inspect failed: {env:?}");
    assert_eq!(env.data.as_ref().unwrap()["report"]["part_count"], json!(2));

    // Optimistic revision lock conflict check
    let (code, _env) = run_cmd(
        &dir,
        &[
            "vox",
            "build",
            "--preset",
            "cottage",
            "--expected-revision",
            "999",
        ],
    );
    assert_eq!(code, EXIT_ASSET_OR_CONFLICT);

    // Path traversal escape check
    let (code, _env) = run_cmd(
        &dir,
        &[
            "vox",
            "build",
            "--preset",
            "cottage",
            "--out",
            "../escape.vox",
        ],
    );
    assert_eq!(code, EXIT_ASSET_OR_CONFLICT);

    let _ = fs::remove_dir_all(&dir);
}
