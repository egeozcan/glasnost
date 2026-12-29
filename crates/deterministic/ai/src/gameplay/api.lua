-- Gameplay API v1. Only this queue can request changes. No calls into Rust
-- while guest code is running. The host validates every original handle.
local queue = _changes
_changes = nil
local function emit(kind, target, value)
    queue[#queue + 1] = {kind, target, value}
end

game = {
    notify = function(text) emit("notify", text) end,
}

unit = {
    set_health    = function(u, hp)      emit("health", u, hp) end,
    repair        = function(u, amount)  emit("repair", u, amount) end,
    set_speed     = function(u, percent) emit("speed", u, percent) end,
    set_armour    = function(u, percent) emit("armour", u, percent) end,
    set_firepower = function(u, percent) emit("firepower", u, percent) end,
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
