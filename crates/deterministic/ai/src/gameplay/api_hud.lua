-- Gameplay HUD API prelude (#634). Loaded only when a v2 script declares
-- hud = true. Queues compact declarative HUD commands into the private
-- host queue for validation and atomic staging at batch end.
local queue = _changes
_changes = nil

game.hud = {
    set = function(id, record)
        queue[#queue + 1] = {"hud_set", id, record}
    end,
    remove = function(id)
        queue[#queue + 1] = {"hud_remove", id}
    end,
    clear = function()
        queue[#queue + 1] = {"hud_clear"}
    end,
}
