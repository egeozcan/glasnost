-- The host reads only this private queue. These helpers have no callbacks.
local queue = _orders
_orders = nil
local function emit(kind, a, b, c)
    queue[#queue + 1] = {kind, a, b, c}
end

order = {
    deploy      = function(unit)           emit("deploy", unit) end,
    stop        = function(unit)           emit("stop", unit) end,
    guard       = function(unit)           emit("guard", unit) end,
    scatter     = function(unit)           emit("scatter", unit) end,
    move        = function(unit, x, y)     emit("move", unit, x, y) end,
    attack_move = function(unit, x, y)     emit("attack_move", unit, x, y) end,
    attack      = function(unit, contact)  emit("attack", unit, contact) end,
    harvest     = function(unit, ore)      emit("harvest", unit, ore) end,
    build       = function(icon)           emit("build", icon) end,
    hold        = function(icon)           emit("hold", icon) end,
    cancel      = function(icon)           emit("cancel", icon) end,
    place       = function(icon, x, y)     emit("place", icon, x, y) end,
    place_near  = function(icon, building) emit("place_near", icon, building) end,
}

local function step(items, i)
    i = i + 1
    if items[i] ~= nil then return i, items[i] end
end
function ipairs(items)
    return step, items, 0
end

function range(first, last)
    local i = first
    return function()
        if i ~= nil and i <= last then
            local value = i
            if i == last then i = nil else i = i + 1 end
            return value
        end
    end
end
