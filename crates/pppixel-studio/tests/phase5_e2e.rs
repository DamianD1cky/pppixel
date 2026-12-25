use std::path::PathBuf;

use pppixel_core::{
    BodyKind, Collider2D, EntityPlacement, Facing8, InputFrame, ProjectManifestV5,
    ProjectSceneEntry, SceneDocument, TimeOfDay, WorldPos25D,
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
