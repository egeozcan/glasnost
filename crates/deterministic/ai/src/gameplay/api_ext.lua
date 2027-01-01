-- Gameplay API v2 extension prelude. Loaded alongside api.lua and bound into
-- every Program::digest() with API_VERSION. Uses strictly integer Lua 5.4
-- syntax (no floats, no /, no ^, no numeric for, no long brackets).
local queue = _changes
local prng = _prng
local query_yield = _query_yield
_changes = nil
_prng = nil
_query_yield = nil

local function emit(a, b, c, d, e, f, g)
    queue[#queue + 1] = {a, b, c, d, e, f, g}
end

-- Deterministic 64-bit counter-mixed PRNG (two 32-bit unsigned lanes).
local MASK = 4294967295
local U31_MOD = 2147483648
local function mix32(v)
    v = v & MASK
    v = ((v ~ (v >> 16)) * 2146121005) & MASK
    v = ((v ~ (v >> 15)) * 2221713035) & MASK
    return v ~ (v >> 16)
end

local function next_u31()
    local s0 = (prng[1] + 2654435769) & MASK
    local carry = 0
    if s0 < prng[1] then
        carry = 1
    end
    local s1 = (prng[2] + 2246822519 + carry) & MASK
    prng[1] = s0
    prng[2] = s1
    prng[3] = true
    return mix32(s0 ~ mix32(s1)) >> 1
end

game.rand = function()
    return next_u31()
end

game.rand_int = function(lo, hi)
    if lo == nil or hi == nil then
        emit("bad_rand")
        return 0
    end
    if lo ~= (lo | 0) or hi ~= (hi | 0) then
        emit("bad_rand")
        return 0
    end
    if lo > hi or lo < -2147483648 or hi > 2147483647 or hi - lo > 2147483647 then
        emit("bad_rand")
        return 0
    end
    local span = hi - lo + 1
    local limit = U31_MOD - (U31_MOD % span)
    while true do
        local r = next_u31()
        if r < limit then
            return lo + (r % span)
        end
    end
end

-- On-demand bounded spatial, tag and read queries (Wait API).
game.units_in_radius = function(x, y, r, filter)
    return query_yield("units_in_radius", x, y, r, filter)
end
game.units_in_rect = function(x1, y1, x2, y2, filter)
    return query_yield("units_in_rect", x1, y1, x2, y2, filter)
end
game.buildings_in_radius = function(x, y, r, filter)
    return query_yield("buildings_in_radius", x, y, r, filter)
end
game.buildings_in_rect = function(x1, y1, x2, y2, filter)
    return query_yield("buildings_in_rect", x1, y1, x2, y2, filter)
end
game.units_with_tag = function(key, value, limit)
    return query_yield("units_with_tag", key, value, limit)
end
game.buildings_with_tag = function(key, value, limit)
    return query_yield("buildings_with_tag", key, value, limit)
end
game.unit_by_id = function(id)
    return query_yield("unit_by_id", id)
end
game.building_by_id = function(id)
    return query_yield("building_by_id", id)
end
game.house = function(h)
    return query_yield("house", h)
end
game.cell = function(x, y)
    return query_yield("cell", x, y)
end
game.is_explored = function(h, x, y)
    return query_yield("is_explored", h, x, y)
end

-- World, weapon, superweapon, terrain and custom outcome actions.
-- Pending handles are empty tables until the host decodes the queue. Keep
-- their identities private so a lone token cannot masquerade as an empty group.
local pending = {}
local function new_token()
    local tok = {}
    pending[tok] = true
    return tok
end

game.spawn_unit = function(name, owner, x, y, facing)
    local tok = new_token()
    emit("spawn_unit", tok, name, owner, x, y, facing)
    return tok
end
game.spawn_building = function(name, owner, x, y, instant)
    local tok = new_token()
    emit("spawn_building", tok, name, owner, x, y, instant)
    return tok
end
game.trigger_weapon = function(name, x, y, owner)
    emit("trigger_weapon", name, x, y, owner)
end
game.trigger_weapon_on = function(name, target, owner)
    emit("trigger_weapon_on", name, target, owner)
end
game.trigger_superweapon = function(sw, owner, x, y, sx, sy)
    emit("trigger_superweapon", sw, owner, x, y, sx, sy)
end
game.trigger_paradrop = function(owner, x, y, american)
    emit("trigger_paradrop", owner, x, y, american)
end
game.set_ore = function(x, y, stage, tib)
    emit("set_ore", x, y, stage, tib)
end
game.clear_overlay = function(x, y)
    emit("clear_overlay", x, y)
end
game.set_terrain = function(x, y, name)
    emit("set_terrain", x, y, name)
end
game.clear_terrain = function(x, y)
    emit("clear_terrain", x, y)
end
game.defeat_house = function(h, destroy_units)
    emit("defeat_house", h, destroy_units)
end
game.declare_winner = function(who)
    emit("declare_winner", who)
end
game.declare_draw = function()
    emit("declare_draw")
end

-- Extended unit actions.
unit.despawn = function(u)
    emit("despawn_unit", u)
end
unit.transform = function(u, name)
    local tok = new_token()
    emit("transform_unit", tok, u, name)
    return tok
end
unit.set_owner = function(u, owner)
    emit("unit_owner", u, owner)
end
unit.order_move = function(u, x, y)
    emit("order_move", u, x, y)
end
unit.order_attack_move = function(u, x, y)
    emit("order_attack_move", u, x, y)
end
unit.order_attack = function(u, target)
    emit("order_attack", u, target)
end
unit.order_attack_cell = function(u, x, y)
    emit("order_attack_cell", u, x, y)
end
unit.order_stop = function(u)
    emit("order_stop", u)
end
unit.order_deploy = function(u)
    emit("order_deploy", u)
end
unit.order_guard = function(u)
    emit("order_guard", u)
end
unit.order_scatter = function(u)
    emit("order_scatter", u)
end
unit.set_tag = function(u, key, value)
    emit("unit_set_tag", u, key, value)
end
unit.clear_tags = function(u)
    emit("unit_clear_tags", u)
end
unit.get_tag = function(u, key)
    if u ~= nil and u.tags ~= nil then
        return u.tags[key]
    end
    return nil
end

game.order_group = function(units, kind, a, b)
    if kind ~= "move"
        and kind ~= "attack_move"
        and kind ~= "attack"
        and kind ~= "attack_cell"
        and kind ~= "stop"
        and kind ~= "deploy"
        and kind ~= "guard"
        and kind ~= "scatter"
    then
        emit("bad_order")
        return
    end
    if units == nil or pending[units] then
        emit("bad_order")
        return
    end
    -- Check the entire shape now, before the caller can reuse the array.
    local n = query_yield("order_group", units)
    local i = 0
    while i < n do
        i = i + 1
        local u = units[i]
        if kind == "move" then
            emit("order_move", u, a, b)
        elseif kind == "attack_move" then
            emit("order_attack_move", u, a, b)
        elseif kind == "attack" then
            emit("order_attack", u, a)
        elseif kind == "attack_cell" then
            emit("order_attack_cell", u, a, b)
        elseif kind == "stop" then
            emit("order_stop", u)
        elseif kind == "deploy" then
            emit("order_deploy", u)
        elseif kind == "guard" then
            emit("order_guard", u)
        elseif kind == "scatter" then
            emit("order_scatter", u)
        end
    end
end

-- Building actions.
building = {
    set_health = function(b, hp)
        emit("bldg_health", b, hp)
    end,
    repair = function(b, amount)
        emit("bldg_repair", b, amount)
    end,
    despawn = function(b)
        emit("despawn_bldg", b)
    end,
    transform = function(b, name)
        local tok = new_token()
        emit("transform_bldg", tok, b, name)
        return tok
    end,
    set_owner = function(b, owner)
        emit("bldg_owner", b, owner)
    end,
    set_tag = function(b, key, value)
        emit("bldg_set_tag", b, key, value)
    end,
    clear_tags = function(b)
        emit("bldg_clear_tags", b)
    end,
    get_tag = function(b, key)
        if b ~= nil and b.tags ~= nil then
            return b.tags[key]
        end
        return nil
    end,
}

-- House economy, diplomacy and shroud actions.
house = {
    add_credits = function(h, delta)
        emit("add_credits", h, delta)
    end,
    set_credits = function(h, amount)
        emit("set_credits", h, amount)
    end,
    set_power_offset = function(h, out, drain)
        emit("set_power", h, out, drain)
    end,
    add_power_offset = function(h, out, drain)
        emit("add_power", h, out, drain)
    end,
    set_ally = function(a, b, allied, mutual)
        emit("set_ally", a, b, allied, mutual)
    end,
    reveal_area = function(h, x, y, r)
        emit("reveal_area", h, x, y, r)
    end,
    reveal_map = function(h)
        emit("reveal_map", h)
    end,
    shroud_area = function(h, x, y, r)
        emit("shroud_area", h, x, y, r)
    end,
    shroud_map = function(h)
        emit("shroud_map", h)
    end,
}
