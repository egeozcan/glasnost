-- SPDX-License-Identifier: CC0-1.0
-- Narrows. Source for one fixed two-player layout. Only the finished map
-- goes into the ZIP. Leave the starting squares clear for the two squads.
map.require_version(1)
for _, s in ipairs({-1, 1}) do
    map.disc(0, 20 * s, 15, "sand")
    map.disc(0, 20 * s, 13, "water")
    map.disc(0, 23 * s, 4, "green")
    map.disc(19 * s, 0, 15, "green")
    map.disc(19 * s, 0, 10, "clear")
    map.start(19 * s, 0)
end
map.line(-10, 0, 10, 0, 2, "pave")
