-- Pure stateless HUD & CJK dialogue helper module.
local Hud = {}

function Hud.init(ctx)
    ctx:ui_set_slot("title", "暮色海港 · 酒馆巡逻")
    ctx:ui_set_slot("任务", "巡视码头并击退海盗斥候")
    ctx:ui_set_slot("连击", "0")
    ctx:ui_set_slot("equip_panel", "open")
    ctx:ui_set_slot("equip_weapon", "主手: 港卫精钢剑 (+18 攻)")
    ctx:ui_set_slot("equip_armor", "护甲: 潮汐锁子甲 (+12 防)")
    ctx:ui_set_slot("equip_charm", "饰品: 灯塔琥珀徽章")
    ctx:ui_dialogue("海港守望者", "潮水已涨至石阶，东侧栈桥发现海盗斥候！")
end

function Hud.sync(world, ctx)
    local hits = world:bb_get("combat_hits") or 0
    ctx:ui_set_slot("连击", tostring(hits))
end

function Hud.on_intent(world, ctx, intent)
    if intent.kind == "dialogue_advance" then
        ctx:ui_clear_dialogue()
        ctx:ui_toast("按 WASD 移动，左键挥剑，E 键交互，I 键装备", 3.0)
    elseif intent.kind == "toggle_equipment" then
        local cur = world:bb_get("equip_open")
        local next_open = not (cur == nil or cur == true)
        ctx:bb_set("equip_open", next_open)
        ctx:ui_set_slot("equip_panel", next_open and "open" or "closed")
    end
end

return Hud
