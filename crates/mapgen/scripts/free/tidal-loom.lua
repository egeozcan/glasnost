-- Tidal Loom: replicate a single sector. Two starts use a half turn.
map.require_version(1)
local r = map.radius
local copies = 4
if map.players == 2 then copies = 2 end
local function orbit(x, y, radius, tile)
    for k in range(0, copies-1) do
        local u, v = map.turn(x, y, k * (4 // copies))
        map.disc(u, v, radius, tile)
    end
end

-- Broad bands of colour under a circular reservoir with scalloped edges.
for i in range(1, 24) do
    orbit(map.rand(0, r), map.rand(-r, r), map.rand(5, 14), "green")
end
local basin = map.rand(22, r // 2)
map.disc(0, 0, basin+4, "sand")
map.disc(0, 0, basin, "water")
for i in range(1, 6) do
    orbit(basin, map.rand(-14, 14), map.rand(5, 14), "water")
end
local inner = map.rand(11, 16)
map.disc(0, 0, inner, "green")
orbit(inner-3, 0, 3, "ore")

-- A pinwheel of angled causeways. Every junction has another way out.
local shift = map.rand(5, 11)
for k in range(0, 3) do
    local x, y = map.turn(basin+11, 0, k)
    local u, v = map.turn(shift, inner-4, k)
    map.line(x, y, u, v, 3, "pave")
end
-- Paint the rim as its own layer so every intersection gets the same finish.
for k in range(0, 3) do
    local x, y = map.turn(basin+11, 0, k)
    local a, b = map.turn(0, basin+11, k)
    map.line(x, y, a, b, 2, "sand")
end
local starts, fields = map.ring(r-20), map.ring(r-38)
for _, p in ipairs(starts) do
    map.line(p.x, p.y, p.x // 2, p.y // 2, 4, "sand")
    map.line(p.x // 2, p.y // 2, 0, 0, 2, "pave")
end
map.disc(0, 0, 7, "clear")
map.disc(0, 0, 4, "gems")
for i, p in ipairs(starts) do
    map.base(p.x, p.y, fields[i].x, fields[i].y)
end
