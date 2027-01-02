-- Map API v1 / v2. The host keeps this table and reads it only after the script
-- exits. Never expose a way to emit anything other than a drawing operation.
local queue, log_queue, radius, seed, caps = _drawing, _logs, map.radius, map.seed, _caps
_drawing, _logs, _caps = nil, nil, nil
local function emit(kind, x, y, material, stage, x2, y2, width)
    queue[#queue + 1] = {kind, x, y, material, stage, x2, y2, width}
end

function map.log(v)
    if #log_queue < 32 then
        if v == nil then
            log_queue[#log_queue + 1] = "nil"
        else
            log_queue[#log_queue + 1] = v
        end
    end
end

function map.require_version(version)
    if version == 1 or version == 2 then
        map.version = version
    end
    emit("version", version)
end
function map.start(x, y) emit("start", x, y) end
function map.cell(x, y, material, stage) emit("cell", x, y, material, stage) end
function map.disc(x, y, r, material, stage)
    emit("disc", x, y, material, stage, nil, nil, r)
end
function map.rect(x, y, x2, y2, material, stage)
    emit("rect", x, y, material, stage, x2, y2)
end
function map.line(x, y, x2, y2, r, material, stage)
    emit("line", x, y, material, stage, x2, y2, r)
end

-- API v2 operations (rejected by the host unless map.require_version(2) is declared).
function map.elevate(x, y, r, level)
    emit("elevate", x, y, level, nil, nil, nil, r)
end
function map.elevate_rect(x, y, x2, y2, level)
    emit("elevate_rect", x, y, level, nil, x2, y2)
end
function map.tree(x, y, variant)
    emit("tree", x, y, variant)
end
function map.structure(x, y, role)
    emit("structure", x, y, role)
end
function map.biome(slug)
    emit("biome", slug)
end
function map.has_trees()
    return caps ~= nil and caps.trees == true
end
function map.has_structure(role)
    return caps ~= nil and caps.structures ~= nil and caps.structures[role] == true
end

function range(first, last)
    local i = first
    return function()
        if i ~= nil and i <= last then
            local value = i
            if i == last then i = nil else i = i + 1 end
            return value
        end
    end
end

function ipairs(items)
    local i = 0
    return function()
        i = i + 1
        if items[i] ~= nil then return i, items[i] end
    end
end

local function abs(x)
    if x < 0 then return -x end
    return x
end
function map.inside(x, y)
    return x >= -radius and x <= radius and y >= -radius and y <= radius
        and abs(x) + abs(y) <= radius
end
function map.cells()
    local x, y = 0, -radius
    return function()
        if y > radius then return end
        local a, b = x, y
        x = x + 1
        if x > radius - abs(y) then
            y = y + 1
            x = abs(y) - radius
        end
        return a, b
    end
end

function map.mirror(x, y) return y, x end
function map.turn(x, y, quarters)
    local n = quarters % 4
    if n == 1 then return -y, x end
    if n == 2 then return -x, -y end
    if n == 3 then return y, -x end
    return x, y
end

-- Integer mixing, independent of all game RNGs. Every shift works on
-- nonnegative 32-bit values. The high 31 bits scale a signed interval.
local mask = 4294967295
local function mix(v)
    v = v & mask
    v = ((v ~ (v >> 16)) * 2146121005) & mask
    v = ((v ~ (v >> 15)) * 2221713035) & mask
    return v ~ (v >> 16)
end
local state = seed
function map.rand(lo, hi)
    if lo > hi or lo < -2147483648 or hi > 2147483647 or hi - lo >= 2147483647 then
        emit("bad_range")
        return 0
    end
    state = (state + 2654435769) & mask
    return lo + ((mix(state) >> 1) * (hi - lo + 1) // 2147483648)
end
function map.noise(x, y, channel)
    return mix(seed + 73856093 * x + 19349663 * y + 83492791 * channel) >> 16
end

-- Optional scaffolding. Pick arbitrary starts with map.start instead.
local players = map.players
function map.ring(distance)
    local h = distance // 2
    local points = {}
    local function pair(x, y)
        if #points < players then points[#points + 1] = {x=x, y=y} end
        if #points < players then points[#points + 1] = {x=-x, y=-y} end
    end
    if players == 2 then pair(-h, h) end
    pair(-distance, 0)
    pair(0, -distance)
    pair(-h, h)
    pair(-h, -h)
    return points
end

function map.base(x, y, ore_x, ore_y)
    map.start(x, y)
    map.line(x, y, ore_x, ore_y, 4, "clear")
    map.disc(x, y, 11, "clear")
    -- Give harvesters a dry turning apron even on a tiny island.
    map.disc(ore_x, ore_y, 6, "clear")
    map.disc(ore_x, ore_y, 4, "ore")
end
