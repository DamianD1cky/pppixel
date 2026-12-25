mod bindings;
pub mod host;
pub mod luau_vm;

pub use bindings::normalize_module_name;
pub use host::{
    facing_to_str, parse_facing_str, parse_time_of_day, AppliedSideEffects, CameraCmd, CombatCmd,
    CommandBuffer, EntityCmd, EnvCmd, SaveCmd, ScriptErrorInfo, ScriptHost, ScriptReloadReport,
    ScriptStepMetrics, UiCmd, DEFAULT_WATCHDOG_LIMIT_MS,
};
pub use luau_vm::LuauScriptHost;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pppixel_core::{
        AnimFrameEvent, BlackboardValue, BodyKind, Collider2D, Facing8, InputAction, InputFrame,
        MultiLayerTileMap, SimEntity, SimWorld, TileLayer, UiIntent, WorldPos25D,
    };

    use super::*;

    fn demo_world() -> (SimWorld, MultiLayerTileMap) {
        let mut sim = SimWorld::new(42);
        sim.spawn_entity(SimEntity {
            stable_id: 1,
            name: "hero".into(),
            asset_key: "knight".into(),
            asset_id: None,
            pos: WorldPos25D::new(4.0, 4.0, 0.0),
            vel: [0.0, 0.0],
            facing: Facing8::South,
            body_kind: BodyKind::Dynamic,
            collider: Collider2D::Circle { radius: 0.35 },
            is_player: true,
            active: true,
        });
        sim.spawn_entity(SimEntity {
            stable_id: 2,
            name: "raider".into(),
            asset_key: "raider".into(),
            asset_id: None,
            pos: WorldPos25D::new(4.8, 4.0, 0.0),
            vel: [0.0, 0.0],
            facing: Facing8::West,
            body_kind: BodyKind::Dynamic,
            collider: Collider2D::Circle { radius: 0.35 },
            is_player: false,
            active: true,
        });
        let mut map = MultiLayerTileMap::new(16, 16, 1.0, "harbor");
        for y in 0..16 {
            for x in 0..16 {
                map.set_tile(TileLayer::Ground, x, y, 1);
            }
        }
        (sim, map)
    }

    #[test]
    fn stateless_script_survives_midrun_vm_reset_with_identical_hash() {
        let mut mods = BTreeMap::new();
        mods.insert(
            "combat/calc".into(),
            r#"
            local M = {}
            function M.step_damage(base, combo)
                return base + combo * 3
            end
            return M
            "#
            .into(),
        );
        mods.insert(
            "main".into(),
            r#"
            local calc = require("combat/calc")
            function on_init(world, ctx)
                ctx:bb_set("combo", 0)
            end
            function on_fixed_step(world, ctx, input, dt)
                local pid = world:player_id()
                if not pid then return end
                local x, y, z = world:get_pos(pid)
                ctx:set_pos(pid, x + input.move_x * dt * 2.0, y + input.move_y * dt * 2.0, z)
                local combo = world:bb_get("combo") or 0
                if input.pressed.primary_attack then
                    local near = world:query_circle(x, y, 1.5)
                    for _, tid in ipairs(near) do
                        if tid ~= pid then
                            ctx:apply_damage(tid, calc.step_damage(10, combo), 4)
                            ctx:set_hitstop(2)
                        end
                    end
                    ctx:bb_set("combo", combo + 1)
                end
            end
            "#
            .into(),
        );

        let run_sim = |reset_at_frame: Option<u32>| -> String {
            let (mut sim, map) = demo_world();
            let mut host = LuauScriptHost::default();
            let rep = host.reload_from_sources("main", &mods);
            assert!(rep.ok, "reload failed: {:?}", rep.error);
            assert_eq!(rep.loaded_modules, vec!["main", "combat/calc"]);

            let mut cmds = CommandBuffer::default();
            host.call_on_init(&sim, &map, &mut cmds).unwrap();
            cmds.apply_to_sim(&mut sim);

            for frame in 0..40u32 {
                if reset_at_frame == Some(frame) {
                    host.reset_vm().unwrap();
                }
                sim.sim_frame += 1;
                let mut inp = InputFrame {
                    move_vec: [0.5, 0.0],
                    ..Default::default()
                };
                if frame % 10 == 5 {
                    inp.pressed.push(InputAction::PrimaryAttack);
                }
                cmds.clear();
                host.call_on_fixed_step(&sim, &map, &inp, 1.0 / 60.0, &mut cmds)
                    .unwrap();
                cmds.apply_to_sim(&mut sim);
            }
            sim.compute_state_hash()
        };

        let continuous = run_sim(None);
        let with_vm_reset = run_sim(Some(20));
        assert_eq!(
            continuous, with_vm_reset,
            "stateless Luau script must produce identical sim_state_hash across mid-run VM reset"
        );
    }

    #[test]
    fn strict_stateless_vm_reset_catches_illegal_lua_upvalue_state() {
        let mut mods = BTreeMap::new();
        mods.insert(
            "main".into(),
            r#"
            local secret_counter = 0
            function on_fixed_step(world, ctx, input, dt)
                secret_counter = secret_counter + 1
                ctx:bb_set("obs", secret_counter)
            end
            "#
            .into(),
        );

        let run_sim = |reset_at: Option<u32>| -> String {
            let (mut sim, map) = demo_world();
            let mut host = LuauScriptHost::default();
            assert!(host.reload_from_sources("main", &mods).ok);
            let mut cmds = CommandBuffer::default();
            for frame in 0..10u32 {
                if reset_at == Some(frame) {
                    host.reset_vm().unwrap();
                }
                sim.sim_frame += 1;
                cmds.clear();
                host.call_on_fixed_step(&sim, &map, &InputFrame::default(), 1.0 / 60.0, &mut cmds)
                    .unwrap();
                cmds.apply_to_sim(&mut sim);
            }
            sim.compute_state_hash()
        };

        assert_ne!(
            run_sim(None),
            run_sim(Some(5)),
            "hidden Lua upvalue counter must diverge under --strict-stateless VM reset"
        );
    }

    #[test]
    fn sandbox_blocks_path_traversal_io_and_watchdog_trips_on_infinite_loop() {
        let mut mods = BTreeMap::new();
        mods.insert("main".into(), r#"local bad = require("../secret")"#.into());
        let mut host = LuauScriptHost::new(8);
        let rep = host.reload_from_sources("main", &mods);
        assert!(!rep.ok);
        assert!(rep
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("path traversal"));

        // Verify io / os.execute are absent in sandbox.
        let mut mods_io = BTreeMap::new();
        mods_io.insert(
            "main".into(),
            r#"
            function on_init(world, ctx)
                ctx:bb_set("has_io", io ~= nil)
                ctx:bb_set("has_os_exec", os ~= nil and os.execute ~= nil)
            end
            "#
            .into(),
        );
        assert!(host.reload_from_sources("main", &mods_io).ok);
        let (mut sim, map) = demo_world();
        let mut cmds = CommandBuffer::default();
        host.call_on_init(&sim, &map, &mut cmds).unwrap();
        cmds.apply_to_sim(&mut sim);
        assert_eq!(sim.bb_get("has_io"), Some(&BlackboardValue::Bool(false)));
        assert_eq!(
            sim.bb_get("has_os_exec"),
            Some(&BlackboardValue::Bool(false))
        );

        // Watchdog trips on infinite loop within 8ms budget.
        let mut mods_loop = BTreeMap::new();
        mods_loop.insert(
            "main".into(),
            r#"
            function on_fixed_step(world, ctx, input, dt)
                while true do end
            end
            "#
            .into(),
        );
        assert!(host.reload_from_sources("main", &mods_loop).ok);
        let err = host
            .call_on_fixed_step(&sim, &map, &InputFrame::default(), 1.0 / 60.0, &mut cmds)
            .unwrap_err();
        assert!(err.to_string().contains("watchdog"));
        assert_eq!(host.last_error().unwrap().code, "E_SCRIPT_WATCHDOG");
    }

    #[test]
    fn keep_last_good_reload_preserves_working_vm_and_hooks() {
        let mut good = BTreeMap::new();
        good.insert(
            "main".into(),
            r#"
            return {
                on_ui_intent = function(world, ctx, intent)
                    ctx:bb_set("last_intent", intent.kind .. ":" .. intent.payload)
                end,
                on_anim_event = function(world, ctx, sid, ev)
                    ctx:bb_set("last_ev", ev.kind)
                end,
            }
            "#
            .into(),
        );
        let mut host = LuauScriptHost::default();
        assert!(host.reload_from_sources("main", &good).ok);

        // Attempt broken reload -> must fail AND keep last good VM running!
        let mut broken = BTreeMap::new();
        broken.insert("main".into(), "function broken( syntax error".into());
        let rep = host.reload_from_sources("main", &broken);
        assert!(!rep.ok);
        assert!(rep.kept_last_good);
        assert!(host.last_error().is_some());

        let (mut sim, map) = demo_world();
        let mut cmds = CommandBuffer::default();
        host.call_on_ui_intent(
            &sim,
            &map,
            &UiIntent {
                kind: "skill".into(),
                payload: "slash".into(),
            },
            &mut cmds,
        )
        .unwrap();
        host.call_on_anim_event(
            &sim,
            &map,
            1,
            &AnimFrameEvent::EmitSignal {
                signal: "footstep".into(),
            },
            &mut cmds,
        )
        .unwrap();
        cmds.apply_to_sim(&mut sim);
        assert_eq!(
            sim.bb_get("last_intent"),
            Some(&BlackboardValue::Str("skill:slash".into()))
        );
        assert_eq!(
            sim.bb_get("last_ev"),
            Some(&BlackboardValue::Str("emit_signal".into()))
        );
    }

    #[test]
    fn sandbox_strips_nondeterministic_globals_rejects_nan_and_honors_dynamic_tile_blocks() {
        let mut sources = BTreeMap::new();
        sources.insert(
            "main".into(),
            r#"
            return {
                on_fixed_step = function(world, ctx, input, dt)
                    ctx:bb_set("has_os_clock", os ~= nil and os.clock ~= nil)
                    ctx:bb_set("has_math_random", math ~= nil and math.random ~= nil)
                    ctx:bb_set("los_clear", world:raycast(0.5, 0.5, 3.5, 0.5))
                    local ok_nan = pcall(function()
                        ctx:bb_set("bad_nan", 0/0)
                    end)
                    ctx:bb_set("nan_allowed", ok_nan)
                end,
            }
            "#
            .into(),
        );

        let mut host = LuauScriptHost::default();
        assert!(host.reload_from_sources("main", &sources).ok);

        let (mut sim, map) = demo_world();
        let mut cmds = CommandBuffer::default();
        host.call_on_fixed_step(&sim, &map, &InputFrame::default(), 1.0 / 60.0, &mut cmds)
            .unwrap();
        cmds.apply_to_sim(&mut sim);
        assert_eq!(sim.bb_get("has_os_clock"), Some(&BlackboardValue::Bool(false)));
        assert_eq!(
            sim.bb_get("has_math_random"),
            Some(&BlackboardValue::Bool(false))
        );
        assert_eq!(sim.bb_get("los_clear"), Some(&BlackboardValue::Bool(true)));
        assert_eq!(sim.bb_get("nan_allowed"), Some(&BlackboardValue::Bool(false)));

        // Dynamically block tile (2, 0) in SimWorld::tile_runtime and confirm raycast observes it.
        sim.tile_runtime.blocked_overrides.insert((2, 0), true);
        let mut cmds2 = CommandBuffer::default();
        host.call_on_fixed_step(&sim, &map, &InputFrame::default(), 1.0 / 60.0, &mut cmds2)
            .unwrap();
        cmds2.apply_to_sim(&mut sim);
        assert_eq!(sim.bb_get("los_clear"), Some(&BlackboardValue::Bool(false)));
    }
}
