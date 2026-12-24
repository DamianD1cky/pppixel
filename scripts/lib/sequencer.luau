-- Deterministic keyframe sequencer helpers for PPPixel V4 scenes.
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

return Sequencer
