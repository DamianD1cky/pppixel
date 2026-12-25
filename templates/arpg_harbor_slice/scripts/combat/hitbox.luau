-- Pure stateless ARPG combat helper module (zero local mutable state).
local Combat = {}

local FACING_OFFSETS = {
    north = { 0.0, -0.75 },
    northeast = { 0.55, -0.55 },
    east = { 0.75, 0.0 },
    southeast = { 0.55, 0.55 },
    south = { 0.0, 0.75 },
    southwest = { -0.55, 0.55 },
    west = { -0.75, 0.0 },
    northwest = { -0.55, -0.55 },
}

function Combat.trigger_slash(world, ctx, attacker_id: number, facing_override: string?)
    local facing = facing_override or world:get_facing(attacker_id) or "south"
    local off = FACING_OFFSETS[facing] or { 0.0, 0.75 }
    ctx:enable_hitbox(attacker_id, 0.72, off[1], off[2], "harbor_slash")
    ctx:bb_set("slash_frames", 8)
end

function Combat.tick_slash(world, ctx, attacker_id: number)
    local rem = world:bb_get("slash_frames") or 0
    if rem > 0 then
        rem = rem - 1
        ctx:bb_set("slash_frames", rem)
        if rem == 0 then
            ctx:disable_hitbox(attacker_id)
        end
    end
end

function Combat.on_hit(world, ctx, attacker_id: number, target_id: number, damage_tag: string)
    ctx:apply_damage(target_id, 20, 6)
    ctx:set_hit_flash(target_id, 6)
    ctx:set_hitstop(3)
    ctx:camera_shake(0.08, 0.14)
    local tx, ty = world:get_pos(target_id)
    if tx and ty then
        ctx:spawn_burst(tx, ty, 0.5, 14, 2.2, 255, 215, 90, true)
    end
    local hits = (world:bb_get("combat_hits") or 0) + 1
    ctx:bb_set("combat_hits", hits)
end

return Combat
