-- Switchyard: reflect every draw across the vertical screen axis.
map.require_version(1)
local r = map.radius
local function twin(x, y, width, material)
    map.disc(x, y, width, material)
    local u, v = map.mirror(x, y)
    map.disc(u, v, width, material)
end
local function tracks(x, y, a, b, width, material)
    map.line(x, y, a, b, width, material)
    local u, v = map.mirror(x, y)
    local c, d = map.mirror(a, b)
    map.line(u, v, c, d, width, material)
end

-- Pairs of freight yards on the flanks, then two long, straight canals.
for i in range(1, 38) do
    local x, y = map.rand(-r, r), map.rand(-r, r)
    local tone = "rough"
    if i % 2 == 0 then tone = "sand" end
    twin(x, y, map.rand(4, 12), tone)
end
local bank = map.rand(13, 19)
local width = map.rand(3, 5)
tracks(-r, -r+bank, r-bank, r, width+2, "sand")
tracks(-r, -r+bank, r-bank, r, width, "water")
for i in range(1, 7) do
    local t = map.rand(-r // 2, r // 2)
    twin(t+bank, t, map.rand(4, 10), "water")
end

-- The two high-capacity crossings move with the seed.
local reach = r // 2
for _, step in ipairs({-1, 1}) do
    local t = step * map.rand(9, reach-6)
    tracks(t-reach, t+reach, t+reach, t-reach, 3, "pave")
    twin(t+11, t-11, 3, "ore")
end
map.line(-reach, -reach, reach, reach, 2, "pave")
local starts, fields = map.ring(r-20), map.ring(r-38)
for _, p in ipairs(starts) do
    map.line(p.x, p.y, 0, 0, 3, "pave")
end
map.rect(-7, -7, 7, 7, "sand")
map.disc(0, 0, 4, "gems")
for i, p in ipairs(starts) do
    map.base(p.x, p.y, fields[i].x, fields[i].y)
end
