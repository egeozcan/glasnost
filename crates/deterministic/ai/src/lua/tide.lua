-- Tide · Glasnost skirmish API v1
-- This file runs once per decision. Keep only small facts in memory.
local level = game.difficulty
local wave = ({ easy = 8, normal = 5, hard = 3 })[level]
local turn = (memory.turn or 0) + 1
memory.turn = turn

-- Locate the base again on every turn. Unit handles last one decision.
local count, yard, mcv = {}, nil, nil
for _, unit in ipairs(game.own) do
    count[unit.role] = (count[unit.role] or 0) + 1
    if unit.role == "yard" then yard = yard or unit end
    if unit.role == "mcv" then mcv = mcv or unit end
end
local home = yard or mcv or game.own[1]
if not home then return end
if not memory.x or yard then memory.x, memory.y = home.x, home.y end
if mcv and not yard then
    -- If the starting spot stays blocked, try a short move, then deploy again.
    if turn % 12 == 0 then
        local d = turn % 24 == 0 and 4 or -4
        order.move(mcv, mcv.x + d, mcv.y)
    elseif mcv.resting then
        order.deploy(mcv)
    end
end

-- Choose from this faction's actual sidebar. No type IDs or fixed prices.
local offers, placing, busy, committed = {}, false, false, 0
for _, item in ipairs(game.icons) do
    if item.ready and item.kind == "building" and yard and not placing then
        order.place_near(item, yard)
        placing = true
    elseif item.ready and item.kind ~= "building" then
        -- A factory can lose power just as a unit finishes. Click again
        -- if the automatic release missed its chance.
        busy = true
        order.build(item)
    elseif item.stage > 0 then
        committed = committed + item.price
        if item.kind ~= "building" then busy = true end
        if item.on_hold and game.credits > 0 then order.build(item) end
    elseif item.available then
        local old = offers[item.role]
        if not old or item.price < old.price then offers[item.role] = item end
        if item.role == "army" and item.kind == "vehicle" then
            local vehicle = offers.tank
            if not vehicle or item.price < vehicle.price then offers.tank = item end
        end
    end
end

local function missing(role)
    if not count[role] then return offers[role] end
end
local next_building = missing("power") or missing("refinery") or missing("barracks")
    or missing("factory")
if game.power < game.drain or (count.factory and game.power - game.drain < 10) then
    next_building = offers.power or next_building
end
local miners = count.harvester or 0
local army = count.army or 0
local miner = miners < 2 and count.refinery and offers.harvester

-- Construction and training draw from one balance. Before any miner
-- earns money, allow for the full cost of unfinished purchases.
local budget = game.credits
if miners == 0 then budget = budget - committed end
local function buy(item)
    if not item or item.price > budget then return false end
    order.build(item)
    budget = budget - item.price
    return true
end

-- Fund the first miner before expanding. If mining is unavailable,
-- try to keep at least one scout in the field.
if miners == 0 and not busy then
    busy = buy(miner) or (army == 0 and buy(offers.army))
end
if not placing then buy(next_building) end
if not busy then
    local recruit = miner or (army % 3 ~= 0 and offers.tank) or offers.army
    if not buy(recruit) and miners == 0 then buy(offers.army) end
end

local function distance(p)
    local dx, dy = p.x - memory.x, p.y - memory.y
    return dx * dx + dy * dy
end

local ore, enemy
for _, field in ipairs(game.ore) do
    if not ore or distance(field) < distance(ore) then ore = field end
end
for _, other in ipairs(game.contacts) do
    if other.relation == "enemy" and (not enemy or distance(other) < distance(enemy)) then
        enemy = other
    end
end

-- Without contact, scout the public start markers. Rotate destinations
-- sooner on watery maps where a route is more likely to end at the shore.
local map = game.map
local interval = (map.water_percent or 0) >= 20 and 24 or 48
local trip = (turn - 1) // interval
local candidates = {}
for _, mark in ipairs(map.starts) do
    if distance(mark) > 100 then candidates[#candidates + 1] = mark end
end
local x, y
if #candidates > 0 then
    local mark = candidates[trip % #candidates + 1]
    x, y = mark.x, mark.y
else
    -- No usable preview. Try the opposite side, then explore the quarters.
    local span = map.width + map.height
    local u = ({1, 3, 3, 1})[trip % 4 + 1] * map.width // 4
    local v = ({1, 1, 3, 3})[trip % 4 + 1] * map.height // 4
    x, y = u + v, map.width - u + v
    if trip % 5 == 0 then x, y = span - memory.x, span - memory.y end
end

local sent = 0
for _, unit in ipairs(game.own) do
    if sent >= 40 then break end
    if unit.role == "harvester" and unit.resting and ore then
        order.harvest(unit, ore)
        sent = sent + 1
    elseif unit.role == "army" then
        if enemy and (unit.resting or turn % 6 == 0) then
            order.attack(unit, enemy)
            sent = sent + 1
        elseif not enemy and unit.resting and (army >= wave or sent == 0 or not yard) then
            order.attack_move(unit, x, y)
            sent = sent + 1
        end
    end
end
