-- Lookout. Deploy, establish an income and send small patrols around
-- the map's numbered starts. The host gives each seat its own memory.
if game.version ~= 1 then return end
memory.turn = (memory.turn or 0) + 1
local yard, army, owned = nil, {}, {}
for _, unit in ipairs(game.own) do
    owned[unit.role] = true
    if unit.role == "mcv" and unit.resting then order.deploy(unit) end
    if unit.role == "yard" then yard = unit end
    if unit.role == "army" then army[#army + 1] = unit end
end

local want, budget = {}, game.credits
for _, item in ipairs(game.icons) do
    if item.ready then
        if item.kind == "building" then
            if yard then order.place_near(item, yard) end
        else
            order.build(item)
        end
    elseif item.on_hold and budget > 0 then
        order.build(item)
    elseif item.available and item.stage == 0 then
        local old = want[item.role]
        if not old or item.price < old.price then want[item.role] = item end
    end
end
local function buy(item)
    if item and item.price <= budget then
        order.build(item)
        budget = budget - item.price
    end
end
if game.power < game.drain then
    buy(want.power)
else
    for _, role in ipairs({"power", "refinery", "barracks", "factory"}) do
        if not owned[role] and want[role] then
            buy(want[role])
            break
        end
    end
end
if owned.refinery and not owned.harvester then
    buy(want.harvester)
elseif owned.harvester and #army < 18 then
    buy(want.army)
end

-- Allies and neutral pieces are contacts too. When no enemy is visible,
-- patrol the public starts for twelve decisions at each objective.
local marks = game.map.starts
local target
for _, contact in ipairs(game.contacts) do
    if contact.relation == "enemy" then
        target = contact
        break
    end
end
local goal
if #marks > 0 then
    goal = marks[1 + (memory.turn // 12) % #marks]
end
for i, unit in ipairs(army) do
    if i > 24 then break end
    if target then
        order.attack(unit, target)
    elseif goal and unit.resting and (i == 1 or #army >= 4) then
        order.attack_move(unit, goal.x, goal.y)
    end
end
