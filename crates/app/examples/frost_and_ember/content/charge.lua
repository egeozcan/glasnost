-- SPDX-License-Identifier: CC0-1.0
-- Rush to the far start, then pursuit. Only public markers and visible contacts.
if game.version ~= 1 then return end
local lead = game.own[1]
if not lead then return end
local target
for _, contact in ipairs(game.contacts) do
    if contact.relation == "enemy" then target = contact; break end
end
local goal, distance = nil, -1
for _, mark in ipairs(game.map.starts) do
    local x, y = mark.x - lead.x, mark.y - lead.y
    local d = x * x + y * y
    if d > distance then goal, distance = mark, d end
end
for _, unit in ipairs(game.own) do
    if unit.kind == "vehicle" then
        if target then
            order.attack(unit, target)
        elseif goal and unit.resting then
            order.attack_move(unit, goal.x, goal.y)
        end
    end
end
