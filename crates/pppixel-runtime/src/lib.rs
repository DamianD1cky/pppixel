pub mod engine;
pub mod input;
pub mod pak_vfs;
pub mod store;

pub use engine::{
    ActiveDialogue, ActiveToast, RuntimeEngine, RuntimeUiState, SimVerifyReport, StepReport,
    FIXED_DT_MS, FIXED_DT_SEC,
};
pub use input::InputCollector;
pub use pak_vfs::{PakVfs, MAX_ENTRY_DECOMPRESSED_BYTES, PPPAK_MAGIC, PPPAK_VERSION_V3};
pub use store::{
    BakedAtlasPageRef, BakedBundleMeta, ChangedFile, LoadedAtlasColor, LoadedAtlasPage,
    LoadedBakedBundle, ProjectSource, ProjectStore, BAKED_BUNDLE_REL_PATH, BAKED_BUNDLE_VERSION,
};

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::path::PathBuf;

    use pppixel_core::{
        sha256_bytes, BodyKind, Collider2D, EngineError, EntityPlacement, Facing8, InputAction,
        InputFrame, ProjectManifestV5, ProjectSceneEntry, SceneDocument, UiIntent, WorldPos25D,
        CURRENT_SCHEMA_VERSION,
    };

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "pppixel_runtime_test_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn encode_test_pppak(version: u32, entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&PPPAK_MAGIC);
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&CURRENT_SCHEMA_VERSION.to_le_bytes());
        let bv = b"test-baker-v5";
        out.extend_from_slice(&(bv.len() as u16).to_le_bytes());
        out.extend_from_slice(bv);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(path, raw) in entries {
            let comp = zstd::stream::encode_all(Cursor::new(raw), 3).unwrap();
            let sha = sha256_bytes(raw);
            out.extend_from_slice(&(path.len() as u16).to_le_bytes());
            out.extend_from_slice(path.as_bytes());
            out.extend_from_slice(&(raw.len() as u64).to_le_bytes());
            out.extend_from_slice(&(comp.len() as u64).to_le_bytes());
            out.extend_from_slice(&sha);
            out.extend_from_slice(&comp);
        }
        out
    }

    fn sample_project_dir(tag: &str, main_script: &str) -> PathBuf {
        let root = temp_dir(tag);
        let mut store = ProjectStore::open(&root).unwrap();
        let mut proj = ProjectManifestV5::new("RuntimeTestArpg", "harbor");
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
                pos: WorldPos25D::new(4.0, 4.0, 0.0),
                facing: Facing8::South,
                body_kind: BodyKind::Dynamic,
                collider: Collider2D::Circle { radius: 0.4 },
                tags: vec!["player".into()],
                is_player: true,
            },
        );
        scene.placements.insert(
            2,
            EntityPlacement {
                name: "raider".into(),
                asset_key: "raider".into(),
                anim_set_key: None,
                pos: WorldPos25D::new(5.0, 4.0, 0.0),
                facing: Facing8::West,
                body_kind: BodyKind::Dynamic,
                collider: Collider2D::Circle { radius: 0.45 },
                tags: vec!["enemy".into()],
                is_player: false,
            },
        );
        store
            .save_scene("scenes/harbor.scene.json", &mut scene, None)
            .unwrap();
        store
            .atomic_write_bytes("scripts/main.luau", main_script.as_bytes())
            .unwrap();
        root
    }

    #[test]
    fn pak_vfs_roundtrips_v3_and_rejects_v2() {
        let bytes_v3 = encode_test_pppak(
            PPPAK_VERSION_V3,
            &[
                ("project.json", b"{\"ok\":true}"),
                ("scripts/main.luau", b"return {}"),
            ],
        );
        let vfs = PakVfs::from_bytes(&bytes_v3).unwrap();
        assert_eq!(vfs.schema_version(), CURRENT_SCHEMA_VERSION);
        assert_eq!(vfs.entry_count(), 2);
        assert_eq!(vfs.get_str("scripts/main.luau").unwrap(), "return {}");
        assert_eq!(vfs.list_prefix("scripts/"), vec!["scripts/main.luau"]);

        let bytes_v2 = encode_test_pppak(2, &[("project.json", b"{}")]);
        let err = PakVfs::from_bytes(&bytes_v2).unwrap_err();
        assert!(matches!(
            err,
            EngineError::IncompatibleArchiveVersion {
                found: 2,
                expected: 3
            }
        ));
    }

    #[test]
    fn project_store_atomic_write_sha256_diff_and_revision_conflict() {
        let root = temp_dir("store");
        let mut store = ProjectStore::open(&root).unwrap();
        let mut scene = SceneDocument::default();
        scene.metadata.name = "dock".into();

        let rev1 = store
            .save_scene("scenes/dock.scene.json", &mut scene, None)
            .unwrap();
        assert_eq!(rev1, 2);

        // Initial scan sees zero changes since atomic_write updated cache.
        let changes0 = store.scan_changes(None).unwrap();
        assert!(changes0.is_empty());

        // Stale expected_revision triggers RevisionConflict.
        let err = store
            .save_scene("scenes/dock.scene.json", &mut scene, Some(1))
            .unwrap_err();
        assert!(matches!(
            err,
            EngineError::RevisionConflict {
                expected: 1,
                actual: 2
            }
        ));
        assert!(err.is_retryable());

        // Matching revision succeeds and advances revision.
        let rev2 = store
            .save_scene("scenes/dock.scene.json", &mut scene, Some(2))
            .unwrap();
        assert_eq!(rev2, 3);

        // External mutation is detected immediately via SHA-256 without debounce.
        let abs = store.resolve("scenes/dock.scene.json").unwrap();
        let mut modified = std::fs::read_to_string(&abs).unwrap();
        modified.push('\n');
        std::fs::write(&abs, modified).unwrap();
        let changes1 = store.scan_changes(None).unwrap();
        assert_eq!(changes1.len(), 1);
        assert_eq!(changes1[0].rel_path, "scenes/dock.scene.json");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runtime_120_frame_determinism_and_strict_stateless_verification() {
        let stateless_script = r#"
local M = {}
function M.on_init(world, ctx)
    ctx:bb_set("score", 0)
    ctx:ui_set_slot("title", "海港测试")
end
function M.on_fixed_step(world, ctx, input, dt)
    local speed = 3.0
    ctx:set_vel(1, input.move_x * speed, input.move_y * speed)
    local ticks = (world:bb_get("ticks") or 0) + 1
    ctx:bb_set("ticks", ticks)
    if input.pressed["primary_attack"] then
        ctx:enable_hitbox(1, 0.7, 0.5, 0.0, "slash")
    else
        ctx:disable_hitbox(1)
    end
end
function M.on_hit(world, ctx, attacker_id, target_id, damage_tag)
    ctx:apply_damage(target_id, 15, 4)
    ctx:set_hitstop(2)
    local score = (world:bb_get("score") or 0) + 10
    ctx:bb_set("score", score)
end
function M.on_interact(world, ctx, actor_id, target_id)
    ctx:ui_dialogue("海港守卫", "今晚潮水偏高，注意警戒。")
end
function M.on_ui_intent(world, ctx, intent)
    if intent.kind == "dialogue_advance" then
        ctx:ui_clear_dialogue()
    end
end
return M
"#;
        let root = sample_project_dir("stateless", stateless_script);
        let src = ProjectSource::Directory(root.clone());
        let report = RuntimeEngine::verify_simulation(&src, 120, true, 777).unwrap();
        assert!(report.stateless_parity_ok);
        assert_eq!(
            Some(report.final_state_hash.as_str()),
            report.stateless_reset_hash.as_deref()
        );

        // Stateful script holding a local Lua counter must FAIL `--strict-stateless`.
        let leaky_script = r#"
local illegal_counter = 0
local M = {}
function M.on_fixed_step(world, ctx, input, dt)
    illegal_counter = illegal_counter + 1
    ctx:bb_set("leaky", illegal_counter)
end
return M
"#;
        let leaky_root = sample_project_dir("leaky", leaky_script);
        let leaky_src = ProjectSource::Directory(leaky_root.clone());
        let err = RuntimeEngine::verify_simulation(&leaky_src, 40, true, 777).unwrap_err();
        assert_eq!(err.error_code(), "E_VALIDATION");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&leaky_root);
    }

    #[test]
    fn runtime_save_load_snapshot_and_ui_intent_flow() {
        let script = r#"
local M = {}
function M.on_fixed_step(world, ctx, input, dt)
    ctx:set_vel(1, input.move_x * 2.0, input.move_y * 2.0)
end
function M.on_interact(world, ctx, actor, target)
    ctx:ui_dialogue("铁匠", "长剑已淬火。")
end
function M.on_ui_intent(world, ctx, intent)
    if intent.kind == "dialogue_advance" then
        ctx:ui_clear_dialogue()
        ctx:bb_set("dialogue_closed", true)
    end
end
return M
"#;
        let root = sample_project_dir("save_ui", script);
        let src = ProjectSource::Directory(root.clone());
        let mut engine = RuntimeEngine::load_from_source(&src, 99).unwrap();

        let step1 = InputFrame {
            move_vec: [1.0, 0.0],
            pressed: vec![InputAction::Interact],
            ..InputFrame::default()
        };
        engine.step_fixed(&step1).unwrap();
        assert!(engine.ui_state.dialogue.is_some());
        engine.rebuild_ui_nodes([1280, 720]);
        assert!(engine.ui_roots.iter().any(|n| n.id == "dialogue_panel"));

        let step2 = InputFrame {
            ui_intents: vec![UiIntent {
                kind: "dialogue_advance".into(),
                payload: "click".into(),
            }],
            ..InputFrame::default()
        };
        engine.step_fixed(&step2).unwrap();
        assert!(engine.ui_state.dialogue.is_none());

        let hash_before = engine.sim.compute_state_hash();
        engine.save_slot("slot_1").unwrap();
        engine.step_fixed(&InputFrame::default()).unwrap();
        assert_ne!(engine.sim.compute_state_hash(), hash_before);
        engine.load_slot("slot_1").unwrap();
        assert_eq!(engine.sim.compute_state_hash(), hash_before);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn input_collector_maps_keyboard_mouse_and_ui_intents() {
        let mut collector = InputCollector::new(pppixel_core::ActionMap::default(), false);
        collector.set_key("KeyD", true);
        collector.set_mouse_button("MouseLeft", true);
        collector.set_mouse_phys(640.0, 360.0);
        let vp = pppixel_core::ViewportTransform::new(
            pppixel_core::Camera25DConfig::default(),
            glam::Vec2::ZERO,
            1280,
            720,
        );
        let f1 = collector.build_frame(Some(&vp));
        assert!((f1.move_vec[0] - 1.0).abs() < 1e-4);
        assert!(f1.pressed.contains(&InputAction::PrimaryAttack));
        assert!(f1.held.contains(&InputAction::PrimaryAttack));
        assert!(f1.aim_world.is_some());

        // Holding key next frame should keep `held` but not re-fire `pressed`.
        let f2 = collector.build_frame(Some(&vp));
        assert!(!f2.pressed.contains(&InputAction::PrimaryAttack));
        assert!(f2.held.contains(&InputAction::PrimaryAttack));
    }

    #[test]
    fn hit_flash_decrements_without_anim_set_and_right_stick_aim_updates_facing() {
        let root = sample_project_dir(
            "hitflash_aim",
            "return { on_fixed_step = function(world, ctx, input, dt) end }\n",
        );
        let mut engine =
            RuntimeEngine::load_from_source(&ProjectSource::Directory(root.clone()), 7).unwrap();

        let player_id = engine
            .sim
            .entities
            .iter()
            .find_map(|(id, e)| e.is_player.then_some(id))
            .unwrap();

        // Hit flash must decrement even when no AnimAssetSet exists.
        engine.sim.anim_states.get_mut(player_id).unwrap().hit_flash_frames = 2;
        engine.step_fixed(&InputFrame::default()).unwrap();
        assert_eq!(engine.sim.anim_states.get(player_id).unwrap().hit_flash_frames, 1);

        // Right-stick aim_dir must update player facing without getting overwritten by physics.
        let aim_frame = InputFrame {
            aim_dir: Some([0.0, -1.0]),
            ..InputFrame::default()
        };
        engine.step_fixed(&aim_frame).unwrap();
        assert_eq!(
            engine.sim.entities.get(player_id).unwrap().facing,
            pppixel_core::Facing8::North
        );

        // Save/load must resync time_sec back to the saved frame's timestamp.
        engine.save_slot("time_sync").unwrap();
        let saved_time = engine.time_sec;
        engine.step_fixed(&InputFrame::default()).unwrap();
        engine.step_fixed(&InputFrame::default()).unwrap();
        assert!(engine.time_sec > saved_time);
        engine.load_slot("time_sync").unwrap();
        assert!((engine.time_sec - saved_time).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&root);
    }
}
