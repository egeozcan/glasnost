-- Wild Bloom: overlapping lagoons, wandering trails and crystal seams.
map.require_version(1)
local r = map.radius
map.rect(-r, -r, r, r, "green")
for i in range(1, r*2) do
    local x = map.rand(-r, r)
    local y = map.rand(-r, r)
    local w = map.rand(4, 14)
    if map.noise(x, y, 1) < 28000 then
        map.disc(x, y, w, "rough")
    else
        map.disc(x, y, w+2, "sand")
        map.disc(x, y, w, "water")
    end
end

-- Winding branches join the common clearing at different angles.
local starts, fields = map.ring(r-20), map.ring(r-38)
local cx, cy = map.rand(-12, 12), map.rand(-12, 12)
for _, p in ipairs(starts) do
    p.dx, p.dy = map.rand(-3, 3), map.rand(-3, 3)
    local x, y = p.x+p.dx, p.y+p.dy
    for j in range(1, 4) do
        local a = (x*(4-j) + cx) // (5-j) + map.rand(-8, 8)
        local b = (y*(4-j) + cy) // (5-j) + map.rand(-8, 8)
        map.line(x, y, a, b, 4, "clear")
        map.line(x, y, a, b, 1, "sand")
        if j == 3 then map.disc(a, b, 3, "ore", map.rand(4, 11)) end
        x, y = a, b
    end
    map.line(x, y, cx, cy, 4, "clear")
end
for i in range(1, map.rand(4, 9)) do
    local x, y = map.rand(-r//3, r//3), map.rand(-r//3, r//3)
    local a, b = x + map.rand(-7, 7), y + map.rand(-7, 7)
    map.line(x, y, a, b, 3, "green")
    map.line(x, y, a, b, 1, "gems", map.rand(5, 11))
end
-- Anchor one rich vein to the junction. Other seams can be on islands,
-- but at least one must survive the home clearings and have a land route.
local x, y = cx//3, cy//3
map.line(x, y, cx, cy, 4, "green")
map.line(x, y, cx, cy, 2, "gems", map.rand(6, 11))
for i, p in ipairs(starts) do
    map.base(p.x+p.dx, p.y+p.dy, fields[i].x+p.dx, fields[i].y+p.dy)
end
