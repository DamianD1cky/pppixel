-- Deterministic stateless keyframe & timeline sequencer helpers for PPPixel V5 2.5D ARPG scenes.
-- Stores all timeline progress inside `SimWorld` blackboard keys (zero local Lua upvalue state).
local Sequencer = {}

local function clamp01(value: number): number
    if value < 0 then
        return 0
    elseif value > 1 then
        return 1
    end
    return value
end

function Sequencer.smoothstep(t: number): number
    local u = clamp01(t)
    return u * u * (3 - 2 * u)
end

function Sequencer.sample(keyframes: { { t: number, value: number } }, time: number, smooth: boolean?): number
    local count = #keyframes
    if count == 0 then
        return 0
    end
    if time <= keyframes[1].t then
        return keyframes[1].value
    end
    if time >= keyframes[count].t then
        return keyframes[count].value
    end
    for index = 1, count - 1 do
        local a = keyframes[index]
        local b = keyframes[index + 1]
        if time >= a.t and time <= b.t then
            local span = b.t - a.t
            if span <= 1e-6 then
                return b.value
            end
            local u = clamp01((time - a.t) / span)
            if smooth then
                u = Sequencer.smoothstep(u)
            end
            return a.value + (b.value - a.value) * u
        end
    end
    return keyframes[count].value
end

function Sequencer.advance_clock(world, ctx, key: string, dt: number): number
    local current = world:bb_get(key) or 0.0
    local next_t = current + dt
    ctx:bb_set(key, next_t)
    return next_t
end

function Sequencer.reset_clock(ctx, key: string)
    ctx:bb_set(key, 0.0)
end

return Sequencer
