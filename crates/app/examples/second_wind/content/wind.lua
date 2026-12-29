-- SPDX-License-Identifier: CC0-1.0
-- Eight vehicles, one second wind each. A new match gets empty memory.
local boosted = 0
local vehicle

for _, e in ipairs(game.events) do
    if e.kind == "start" then
        game.notify("Second Wind! Below half health, each vehicle heals once and hits 50% harder.")
    elseif e.kind == "damaged" then
        -- Several hits can land together. Only survivors have a unit handle.
        local u = e.unit
        local key = "v" .. e.id
        if u and u.kind == "vehicle" and e.health * 2 < u.max_health and not memory[key] then
            unit.repair(u, u.max_health // 4)
            unit.set_firepower(u, 150)
            memory[key] = game.tick + 90
            boosted = boosted + 1
            vehicle = u.name
        end
    elseif e.kind == "destroyed" then
        memory["v" .. e.id] = nil
    elseif e.kind == "timer" then
        for _, u in ipairs(game.units) do
            local key = "v" .. u.id
            local expires = memory[key]
            if expires and expires > 0 and game.tick >= expires then
                unit.set_firepower(u, 100)
                memory[key] = 0 -- Spent. Zero is truthy in Lua.
            end
        end
    end
end

if boosted == 1 then
    game.notify("Second Wind! " .. vehicle .. " repaired. +50% firepower.")
elseif boosted > 1 then
    game.notify("Second Wind! " .. boosted .. " vehicles repaired. +50% firepower.")
end
