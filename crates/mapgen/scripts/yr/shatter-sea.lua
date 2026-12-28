-- Shatter Sea: cut branching channels through an open mainland.
map.require_version(1)
local r = map.radius
local function point()
    local x = map.rand(-r, r)
    local span = r - x
    if x < 0 then span = r + x end
    return x, map.rand(-span, span)
end

for i in range(1, 58) do
    local x, y = point()
    map.disc(x, y, map.rand(3, 14), "rough")
end
local x, y = point()
for i in range(1, map.rand(5, 9)) do
    local u, v = point()
    local width = map.rand(4, 11)
    map.line(x, y, u, v, width+2, "sand")
    map.line(x, y, u, v, width, "water")
    local a, b = point()
    map.line(u, v, a, b, map.rand(2, 6), "water")
    x, y = u, v
end

-- Build a chain of stepping stones. Each island has a route to the hub.
local hub_x, hub_y = map.rand(-10, 10), map.rand(-10, 10)
for i in range(1, 9) do
    local a, b = point()
    map.line(a, b, hub_x, hub_y, 2, "sand")
    map.disc(a, b, map.rand(5, 9), "green")
    map.disc(a, b, map.rand(2, 4), "gems", map.rand(3, 11))
end
local starts, fields = map.ring(r-20), map.ring(r-38)
for _, p in ipairs(starts) do
    p.dx, p.dy = map.rand(-3, 3), map.rand(-3, 3)
    local a, b = p.x + p.dx, p.y + p.dy
    local u, v = a // 2 + map.rand(-12, 12), b // 2 + map.rand(-12, 12)
    map.line(a, b, u, v, 3, "pave")
    map.line(u, v, hub_x, hub_y, 3, "pave")
end
map.disc(hub_x, hub_y, 6, "sand")

-- A last outcrop on a random arm. Keep it between the hub and the
-- closest home mines so even eight landing pads leave a rich island.
local u, v = map.turn((r-38)//2, map.rand(-2, 2), map.rand(0, 3))
map.line(hub_x, hub_y, u, v, 3, "sand")
map.disc(u, v, 6, "green")
map.disc(u, v, 3, "gems", map.rand(6, 11))
for i, p in ipairs(starts) do
    map.base(p.x + p.dx, p.y + p.dy, fields[i].x + p.dx, fields[i].y + p.dy)
end
