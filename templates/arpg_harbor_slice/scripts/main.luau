-- Harbor Tavern 2.5D ARPG Flagship Vertical Slice (Stateless Luau Contract).
local Combat = require("combat/hitbox")
local Hud = require("ui/hud")

local M = {}

function M.on_init(world, ctx)
    ctx:bb_set("combat_hits", 0)
    ctx:bb_set("slash_frames", 0)
    ctx:bb_set("dodge_frames", 0)
    Hud.init(ctx)
end

function M.on_fixed_step(world, ctx, input, dt)
    local pid = world:player_id()
    if not pid then
        return
    end

    local dodge = world:bb_get("dodge_frames") or 0
    if input.pressed["dodge"] and dodge == 0 then
        dodge = 10
        ctx:bb_set("dodge_frames", dodge)
        ctx:set_invuln(pid, true)
    end

    local speed = 3.2
    if dodge > 0 then
        speed = 6.0
        dodge = dodge - 1
        ctx:bb_set("dodge_frames", dodge)
        if dodge == 0 then
            ctx:set_invuln(pid, false)
        end
    end

    ctx:set_vel(pid, input.move_x * speed, input.move_y * speed)

    local mx, my = input.move_x or 0, input.move_y or 0
    local moving = (mx * mx + my * my) > 0.01
    local facing = world:get_facing(pid) or "south"
    local ax, ay = input.aim_dir_x, input.aim_dir_y
    if ax and ay and (ax * ax + ay * ay) > 0.01 then
        if math.abs(ax) >= math.abs(ay) then
            facing = ax > 0 and "east" or "west"
        else
            facing = ay > 0 and "south" or "north"
        end
    elseif moving then
        if math.abs(mx) >= math.abs(my) then
            facing = mx > 0 and "east" or "west"
        else
            facing = my > 0 and "south" or "north"
        end
    end

    local slash_rem = world:bb_get("slash_frames") or 0
    if input.pressed["primary_attack"] then
        ctx:play_anim(pid, "attack", facing, true)
        Combat.trigger_slash(world, ctx, pid, facing)
    else
        Combat.tick_slash(world, ctx, pid)
        if slash_rem <= 0 then
            ctx:play_anim(pid, moving and "walk" or "idle", facing, false)
        end
    end

    -- Subtle water ripple near the southern harbor waterline every 30 frames.
    local frame = world:sim_frame()
    if frame % 30 == 0 then
        local px, py = world:get_pos(pid)
        if px and py and py > 6.0 then
            ctx:push_ripple(px, py + 0.5, 0.35)
        end
    end

    Hud.sync(world, ctx)
end

function M.on_hit(world, ctx, attacker_id, target_id, damage_tag)
    Combat.on_hit(world, ctx, attacker_id, target_id, damage_tag)
end

function M.on_interact(world, ctx, actor_id, target_id)
    ctx:ui_dialogue("海港酒馆掌柜", "今晚海风很烈，旅人请先喝杯暖酒再出发。")
end

function M.on_ui_intent(world, ctx, intent)
    Hud.on_intent(world, ctx, intent)
end

return M
