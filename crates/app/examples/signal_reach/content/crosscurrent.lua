-- Crosscurrent. Four locks feed a shallow central reservoir. The dry
-- banks lead around it while the shortcuts cross the two gem islands.
map.require_version(1)
local r = map.radius
local reach = map.rand(16, 22)
local crossing = map.rand(7, 11)
local width = map.rand(2, 4)
for q in range(0, 3) do
    for i in range(1, 12) do
        local x, y = map.turn(map.rand(8, r), map.rand(0, r), q)
        map.disc(x, y, map.rand(4, 10), "green")
    end
end

-- Keep the locks rotationally symmetric. Paint all water before roads.
for q in range(0, 3) do
    local x, y = map.turn(reach, 0, q)
    local u, v = map.turn(reach, reach, q)
    map.line(x, y, u, v, 7, "sand")
end
map.disc(0, 0, reach, "water")
for q in range(0, 3) do
    local x, y = map.turn(reach - 3, 0, q)
    local u, v = map.turn(reach - 3, reach, q)
    map.line(x, y, u, v, 4, "water")
end
for q in range(0, 3) do
    local x, y = map.turn(reach + 5, crossing, q)
    local u, v = map.turn(-crossing, crossing, q)
    map.line(x, y, u, v, width, "pave")
end
for _, sign in ipairs({-1, 1}) do
    local axis = sign * crossing
    map.disc(axis, axis, 5, "sand")
    map.disc(axis, axis, 3, "gems", 8)
end

local homes, mines = map.ring(r - 20), map.ring(r - 38)
for i, p in ipairs(homes) do
    map.base(p.x, p.y, mines[i].x, mines[i].y)
end
