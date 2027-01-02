-- Gameplay mission API prelude (#631). Loaded only when a v2 + hud + start
-- program is bound to a verified campaign mission. Uses strictly integer Lua
-- syntax and populates read-only helpers installed on game.mission by the host.
local queue = _changes
_changes = nil
local fns = _mission_fns
_mission_fns = nil

fns.objective = function(id, status)
    queue[#queue + 1] = {"mission_objective", id, status}
end

fns.transmit = function(id, ticks)
    queue[#queue + 1] = {"mission_transmit", id, ticks}
end
