// Map scene drawing on the GPU: the same depth rules as `compose.rs`
// (S-0102 F1 to F3), inside WebGL2 limits (no storage buffers, integer
// texel fetches only). Each instance is one scene item.

struct View {
    // World pixel of view pixel (0, 0).
    origin: vec2<i32>,
    // View size in pixels.
    size: vec2<i32>,
    // Depth reference C (S-0102 F1).
    reference: i32,
    // Number of palette rows per column of the rows texture.
    rows_per_column: i32,
    // Number of palette rows the scene has (#151).
    rows: i32,
    // The magnetic wave's view-edge margin (S-0607 claim 25).
    wave_margin: i32,
    // Physical pixels per logical view pixel (1..=4).
    render_scale: i32,
    // Presentation flags:
    //   bit 0: true-colour 24-bit rows, smooth light interpolation & blending
    //   bit 1: sharp-bilinear filtering for upscaled 1× indexed sprites/tiles
    //   bit 2: HiDPI anti-aliased spots / beams / bolts
    flags: u32,
    // Physical target dimensions (size * render_scale).
    target_size: vec2<i32>,
    // Biome fog RGB in xyz and fog strength (0..=204) in w.
    biome_fog: vec4<u32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var atlas: texture_2d_array<u32>;
@group(0) @binding(2) var rows: texture_2d<f32>;
// Light-alpha value of each view pixel (S-0104 claim 15, S-0110 claim 5).
@group(0) @binding(3) var light_alpha: texture_2d<u32>;
// The target's pixels drawn before a translucent item, under that item
// (S-0102 claim 32).
@group(0) @binding(4) var backdrop: texture_2d<f32>;
// Direct-colour plane: [R, G, B, palette_index] per texel (Rgba8Uint).
@group(0) @binding(5) var rgba_atlas: texture_2d_array<u32>;

struct Instance {
    // Atlas x, y, layer, and width | height << 16.
    @location(0) image: vec4<u32>,
    // World x, world y, depth bias, tile reference row (world).
    @location(1) place: vec4<i32>,
    // Depth image atlas x, y, layer (0xFFFFFFFF: none), flags: bits 0 and 1
    // the depth kind (tile, flat, slope, upright), bit 2 set for a profile
    // drawing with a companion depth image, whose atlas slot x, y and layer
    // are then x, y and z.
    @location(2) depth: vec4<u32>,
    // Palette row (the table's first row when z > 0; a pixel particle's
    // colour when y bit 3 is set); y: bit 0 set for a tile diamond (no
    // transparent index), bits 1 and 2 the translucency code (S-0102 claim
    // 32), bit 3 a pixel particle (S-0616 claim 28), bits 16 to 31 the protection colour mask K
    // (S-0102 claim 34, F9); z the shade table's row count N for a drawing
    // that reads the light-alpha values, else 0; w its rho. With bit 5
    // (direct colour), x packs row | N << 16, z the RGBA slot x | y << 16
    // and w the rho | slot layer << 16.
    @location(3) paint: vec4<u32>,
    // The companion depth image's world x, y, width and height; for a tile
    // with depth data, its depth image's width and height in z and w.
    @location(4) companion: vec4<i32>,
};

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) image: vec4<u32>,
    @location(1) @interpolate(flat) place: vec4<i32>,
    @location(2) @interpolate(flat) depth: vec4<u32>,
    @location(3) @interpolate(flat) paint: vec4<u32>,
    @location(4) @interpolate(flat) companion: vec4<i32>,
};

@vertex
fn vs_main(@builtin(vertex_index) v: u32, inst: Instance) -> Varyings {
    var corners = array<vec2<i32>, 6>(
        vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1),
        vec2<i32>(0, 1), vec2<i32>(1, 0), vec2<i32>(1, 1),
    );
    let tex_size = vec2<i32>(i32(inst.image.w & 0xFFFFu), i32(inst.image.w >> 16u));
    let asset_scale = i32(((inst.depth.w >> 3u) & 3u) + 1u);
    let logical_size = tex_size / asset_scale;
    let p = inst.place.xy - view.origin + corners[v] * logical_size;
    let ndc = vec2<f32>(
        f32(p.x) / f32(view.size.x) * 2.0 - 1.0,
        1.0 - f32(p.y) / f32(view.size.y) * 2.0,
    );
    var out: Varyings;
    out.position = vec4<f32>(ndc, 0.5, 1.0);
    out.image = inst.image;
    out.place = inst.place;
    out.depth = inst.depth;
    out.paint = inst.paint;
    out.companion = inst.companion;
    return out;
}

// A spot's instance in the spot buffer (#117): world x, world y, depth
// bias, and the kind in bits 0 to 7 with the offset's x and y as signed
// bytes in bits 8 to 15 and 16 to 23 and the open corners in bits 24 to 27;
// the colour, and the blended weights or the wave's k.
struct SpotIn {
    @location(0) place: vec4<i32>,
    @location(1) paint: vec2<u32>,
};

// A spot's 1 x 1 quad, with the varyings `fs_spot` reads.
@vertex
fn vs_spot(@builtin(vertex_index) v: u32, s: SpotIn) -> Varyings {
    var corners = array<vec2<i32>, 6>(
        vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1),
        vec2<i32>(0, 1), vec2<i32>(1, 0), vec2<i32>(1, 1),
    );
    let p = s.place.xy - view.origin + corners[v];
    let ndc = vec2<f32>(
        f32(p.x) / f32(view.size.x) * 2.0 - 1.0,
        1.0 - f32(p.y) / f32(view.size.y) * 2.0,
    );
    let w = s.place.w;
    var out: Varyings;
    out.position = vec4<f32>(ndc, 0.5, 1.0);
    out.image = vec4<u32>(0u, 0u, 0xFFFFFFFFu, 1u | (1u << 16u));
    out.place = vec4<i32>(s.place.xyz, 0);
    // w: the corners `fs_spot` may round off (`SpotInstance::place`).
    out.depth = vec4<u32>(0u, 0u, 0xFFFFFFFFu, u32(w >> 24u) & 15u);
    out.paint = vec4<u32>(u32(w & 255), s.paint.x, s.paint.y, 0u);
    out.companion = vec4<i32>((w << 16u) >> 24u, (w << 8u) >> 24u, 0, 0);
    return out;
}

// d(r) of S-0102 F1 for view row r: (C − w) mod 65536, as the CPU's
// Frame::row_depth. In play C − w stays inside 0 … 65535.
fn row_depth(r: i32) -> i32 {
    return wrap_depth(view.reference - (r + view.origin.y));
}

// v mod 65536 with a non-negative remainder (S-0102 Constants: values wrap
// modulo 65536).
fn wrap_depth(v: i32) -> i32 {
    return ((v % 65536) + 65536) % 65536;
}

// Q(v) = trunc(v / 3) × 3 (S-0102 F2); v is positive in play.
fn quantise(v: i32) -> i32 {
    return (v / 3) * 3;
}

// Whether pixel (c, r) of a 60 × 29 box is one of a tile diamond's 900
// pixels (S-0010 Formulas, Diamond rows).
fn in_diamond(c: i32, r: i32) -> bool {
    if r < 0 || r > 28 {
        return false;
    }
    var f: i32;
    var n: i32;
    if r <= 14 {
        f = 28 - 2 * r;
        n = 4 * (r + 1);
    } else {
        f = 2 * (r - 14);
        n = 4 * (29 - r);
    }
    return c >= f && c < f + n;
}

// Scaled tile diamond test matching `glasnost_fmt::tmp::diamond_rows(tw, th)`
// for HD terrain tiles (`asset_scale > 1`).
fn in_diamond_scaled(c: i32, r: i32, tw: i32, th: i32) -> bool {
    let half = th / 2;
    if r < 0 || r >= th - 1 {
        return false;
    }
    var n: i32;
    if r < half {
        n = 4 * (r + 1);
    } else {
        n = 4 * (th - 1 - r);
    }
    let f = (tw - n) / 2;
    return c >= f && c < f + n;
}

// The source alpha a shadow multiplies the target's 8-bit channels by. With
// c = 127/255, round(v c) = floor(v / 2) for every v in 0 ... 255 (v / 2 -
// v / 510 is within 1/2 - 1/510 of floor(v / 2)), and 127/255 is exact in an
// 8-bit fixed-point blend unit. floor(v / 2) keeps the top 5 (6) bits of a
// halved expanded channel equal to the halved 5-bit (6-bit) channel, at every
// repeat, so `packed` reads the CPU's pixel.
// spec: S-0102 claim 26, F7 (each channel halved, rounded down)
// design: render (#79) (a factor under one half, so the blend's rounding to nearest gives the floor)
// design: render (#114) (the factor is the shadow's source alpha, not a blend constant)
const SHADOW_FACTOR: f32 = 127.0 / 255.0;

// Fetch a palette row entry from the rows texture.
fn fetch_row(row_idx: i32, palette: u32) -> vec4<f32> {
    let column = row_idx / view.rows_per_column;
    let y = row_idx - column * view.rows_per_column;
    return textureLoad(rows, vec2<i32>(column * 256 + i32(palette), y), 0);
}

// Look up a lit palette entry, interpolating smoothly between adjacent shade
// rows when `true_color` is active and `count > 0`.
fn sample_row_lit(base_row: i32, count: u32, gain: u32, palette: u32, true_color: bool) -> vec4<f32> {
    if count == 0u {
        return fetch_row(base_row, palette);
    }
    let span = i32(count) - 1;
    if !true_color || span <= 0 {
        let r = base_row + min(span, (i32(gain) * span) / 32258);
        return fetch_row(r, palette);
    }
    let pos = clamp(f32(gain) * f32(span) / 32258.0, 0.0, f32(span));
    let r0 = i32(floor(pos));
    let r1 = min(r0 + 1, span);
    let frac = pos - f32(r0);
    let c0 = fetch_row(base_row + r0, palette);
    if r1 == r0 || base_row + r1 >= view.rows {
        return c0;
    }
    let c1 = fetch_row(base_row + r1, palette);
    return mix(c0, c1, frac);
}

// Whether texel `(c, r)` is valid for sharp-bilinear filtering of an indexed
// sprite or tile diamond.
fn texel_valid(c: i32, r: i32, idx: u32, is_diamond: bool, asset_scale: i32, tex_size: vec2<i32>) -> bool {
    if !is_diamond {
        return idx != 0u;
    }
    if asset_scale > 1 {
        return in_diamond_scaled(c, r, tex_size.x, tex_size.y);
    }
    return in_diamond(c, r);
}

struct Fragment {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_main(in: Varyings) -> Fragment {
    let S = view.render_scale;
    let true_color = (view.flags & 1u) != 0u;
    let sharp_filter = (view.flags & 2u) != 0u;
    let px = vec2<i32>(floor(in.position.xy));
    let world_px = px / S;
    let top_left = in.place.xy - view.origin;
    let local = world_px - top_left;
    let tex_size = vec2<i32>(i32(in.image.w & 0xFFFFu), i32(in.image.w >> 16u));
    let asset_scale = i32(((in.depth.w >> 3u) & 3u) + 1u);
    let logical_size = tex_size / asset_scale;
    let local_phys = px - top_left * S;
    let tex = clamp(
        ((2 * local_phys + vec2<i32>(1)) * tex_size) / (2 * logical_size * S),
        vec2<i32>(0),
        tex_size - vec2<i32>(1),
    );
    let index = textureLoad(atlas, vec2<i32>(in.image.xy) + tex, i32(in.image.z), 0).r;
    let is_diamond = (in.paint.y & 1u) == 1u;
    let in_dia = select(
        in_diamond(local.x, local.y),
        in_diamond_scaled(tex.x, tex.y, tex_size.x, tex_size.y),
        asset_scale > 1,
    );
    if index == 0u && !(is_diamond && in_dia) {
        discard;
    }

    let flags = in.depth.w;
    let kind = flags & 3u;
    let height = logical_size.y;
    var depth: i32;
    if (flags & 4u) != 0u {
        // S-0102 claim 31, F5: a pixel outside the companion's stored
        // rectangle is not drawn and writes no depth.
        let c = world_px - (in.companion.xy - view.origin);
        if c.x < 0 || c.y < 0 || c.x >= in.companion.z || c.y >= in.companion.w {
            discard;
        }
        var a = i32(textureLoad(atlas, vec2<i32>(in.depth.xy) + c, i32(in.depth.z), 0).r);
        if a >= 128 {
            a = a - 256;
        }
        // S-0102 F2: with a companion every row takes the anchor value (flat
        // d(r₀) + β, slope Q(d(r₀) + β), upright d(r₁) + β), minus a.
        let r0 = top_left.y;
        var anchor: i32;
        if kind == 1u {
            anchor = row_depth(r0) + in.place.z;
        } else if kind == 2u {
            anchor = quantise(row_depth(r0) + in.place.z);
        } else {
            anchor = row_depth(r0 + height - 1) + in.place.z;
        }
        depth = anchor - a;
    } else if kind == 0u {
        // Tile (S-0102 F3): (e + d(t + 30)) mod 65536, before the test.
        let t = in.place.w - view.origin.y;
        var e = 0;
        // design: render (#151): past a depth image smaller than its tile, e = 0, as the CPU reads
        if in.depth.z != 0xFFFFFFFFu && local.x < in.companion.z && local.y < in.companion.w {
            e = i32(textureLoad(atlas, vec2<i32>(in.depth.xy) + local, i32(in.depth.z), 0).r);
        }
        depth = wrap_depth(e + row_depth(t + 30));
    } else if kind == 1u {
        // Flat: d(r) + β.
        depth = row_depth(world_px.y) + in.place.z;
    } else if kind == 2u {
        // Slope: Q(d(r₀) + β) − ⌊2j / 3⌋, r₀ the first row of the
        // rectangle before clipping (S-0102 F2: clipping removes pixels only).
        let r0 = top_left.y;
        depth = quantise(row_depth(r0) + in.place.z) - (2 * (world_px.y - r0)) / 3;
    } else {
        // Upright: Q(d(r₁) + β) − ⌊(r₁ − r) / 3⌋, r₁ the last row of the
        // rectangle before clipping (S-0102 F2).
        let r1 = top_left.y + height - 1;
        depth = quantise(row_depth(r1) + in.place.z) - (r1 - world_px.y) / 3;
    }
    // A profile depth is a plain integer (S-0102 F2) and in play stays in
    // 0 … 65535, where the clamp changes nothing. Outside it the two paths
    // part only for a depth below 0: the CPU stores it modulo 65536 and
    // draws it over a stored 0, the GPU stores 0 and does not.
    depth = clamp(depth, 0, 65535);
    // The opaque pipelines blend source + target x source alpha (design: render
    // (#114)): a drawing gives alpha 0 and so its own colour, a shadow gives
    // black with alpha SHADOW_FACTOR and so the target darkened by it.
    if (in.paint.y & 16u) != 0u {
        var shade: Fragment;
        shade.color = vec4<f32>(0.0, 0.0, 0.0, SHADOW_FACTOR);
        shade.depth = f32(depth) / 65536.0;
        return shade;
    }
    if (in.paint.y & 8u) != 0u {
        // S-0616 claim 28: a pixel particle's own colour (x = R << 16 |
        // G << 8 | B), not drawn at light-alpha 0, each channel times a / 128
        // (truncated) below 127, packed to 5-6-5, opaque.
        let a = textureLoad(light_alpha, world_px, 0).r;
        if a == 0u {
            discard;
        }
        var c = vec3<u32>((in.paint.x >> 16u) & 255u, (in.paint.x >> 8u) & 255u, in.paint.x & 255u);
        if a < 127u {
            c = (c * a) / 128u;
        }
        var pix: Fragment;
        if true_color {
            pix.color = vec4<f32>(vec3<f32>(c) / 255.0, 0.0);
        } else {
            pix.color = vec4<f32>(expand(c.r >> 3u, 5u), expand(c.g >> 2u, 6u), expand(c.b >> 3u, 5u), 0.0);
        }
        pix.depth = f32(depth) / 65536.0;
        return pix;
    }
    let direct = (in.paint.y & 32u) != 0u;
    let shaded_palette = (in.paint.y & 64u) != 0u;
    let is_styled = (in.depth.w & 32u) != 0u;
    let tint_rgb = vec3<u32>(
        (in.depth.w >> 8u) & 255u,
        (in.depth.w >> 16u) & 255u,
        (in.depth.w >> 24u) & 255u,
    );
    let tint_mode = (in.paint.y >> 7u) & 7u;
    let tint_intensity = (in.paint.y >> 10u) & 31u;
    let is_additive = (in.paint.y & 32768u) != 0u;
    var base_row = i32(in.paint.x);
    var count = in.paint.z;
    var rho = in.paint.w;
    if direct {
        base_row = i32(in.paint.x & 65535u);
        count = in.paint.x >> 16u;
        rho = in.paint.w & 65535u;
    }
    var row = base_row;
    var gain = 127u * 127u;
    var a = 127u;
    if count > 0u {
        // S-0104 claim 15: row = min(N - 1, floor(a * rho * (N - 1) / 32258)),
        // a the pixel's light-alpha value after the covers (S-0110 claim 5).
        a = textureLoad(light_alpha, world_px, 0).r;
        gain = a * rho;
        let span = i32(count) - 1;
        row = base_row + min(span, (i32(gain) * span) / 32258);
    }
    // design: render (#151): a pixel whose row is past the scene's rows is not drawn and stores no depth, as on the CPU
    if row >= view.rows {
        discard;
    }
    if is_additive {
        let add_opacity = in.paint.y >> 16u;
        if add_opacity == 0u || (count > 0u && a == 0u) {
            discard;
        }
    }
    var out: Fragment;
    var coverage = 255u;
    var palette = index;
    if direct {
        // The coverage image is alpha. The colour plane in `rgba_atlas` holds
        // RGB and the palette index (0 for literal RGB), as in Scene::put_rgba.
        coverage = index;
        let origin = vec2<i32>(i32(in.paint.z & 65535u), i32(in.paint.z >> 16u));
        let layer = i32(in.paint.w >> 16u);
        let texel = textureLoad(rgba_atlas, origin + tex, layer, 0);
        palette = texel.a;
        if shaded_palette {
            let base_c = sample_row_lit(base_row, count, gain, palette, true_color);
            // The highlight is light the surface returns, so it fades with
            // the light: none in full shroud, its own strength from neutral
            // brightness on (compose.rs `highlight`).
            let spec_gain = min(gain, 127u * 127u);
            if true_color {
                let mul = f32(texel.r) / 128.0;
                let spec = f32(texel.g * spec_gain) / (127.0 * 127.0 * 255.0);
                let lit = clamp(base_c.rgb * mul + vec3<f32>(spec), vec3<f32>(0.0), vec3<f32>(1.0));
                out.color = vec4<f32>(lit, 0.0);
            } else {
                // Integers throughout, as the CPU reference computes it.
                let base8 = vec3<u32>(round(base_c.rgb * 255.0));
                let spec = texel.g * spec_gain / (127u * 127u);
                let q = min((base8 * texel.r + vec3<u32>(64u)) / 128u + vec3<u32>(spec), vec3<u32>(255u));
                out.color = vec4<f32>(expand(q.r >> 3u, 5u), expand(q.g >> 2u, 6u), expand(q.b >> 3u, 5u), 0.0);
            }
        } else if palette == 0u {
            if tint_mode == 7u {
                if a == 0u {
                    out.color = vec4<f32>(0.0, 0.0, 0.0, 0.0);
                } else {
                    let em = tint_intensity;
                    var eff_gain = gain;
                    if gain < 16129u {
                        eff_gain = gain + ((16129u - gain) * em + 15u) / 31u;
                    }
                    var graded = min((texel.rgb * eff_gain * tint_rgb) / 2064512u, vec3<u32>(255u));
                    let fog_s = view.biome_fog.w;
                    if a < 127u && fog_s > 0u {
                        let dim = 127u - a;
                        let f_w = min((fog_s * dim * (31u - em) + 1968u) / 3937u, 255u);
                        graded = (graded * (255u - f_w) + view.biome_fog.xyz * f_w + vec3<u32>(127u)) / 255u;
                    }
                    if true_color {
                        out.color = vec4<f32>(vec3<f32>(graded) / 255.0, 0.0);
                    } else {
                        out.color = vec4<f32>(expand(graded.r >> 3u, 5u), expand(graded.g >> 2u, 6u), expand(graded.b >> 3u, 5u), 0.0);
                    }
                }
            } else if true_color {
                let c = min(vec3<f32>(texel.rgb) * (f32(gain) / (127.0 * 127.0)), vec3<f32>(255.0)) / 255.0;
                out.color = vec4<f32>(c, 0.0);
            } else {
                let rgb = texel.rgb;
                let c = min(rgb * gain / (127u * 127u), vec3<u32>(255u));
                out.color = vec4<f32>(expand(c.r >> 3u, 5u), expand(c.g >> 2u, 6u), expand(c.b >> 3u, 5u), 0.0);
            }
        }
    }
    if !direct || (!shaded_palette && palette != 0u) {
        if sharp_filter && !direct && asset_scale < S && S > 1 {
            // Pure textureLoad 2×2 sharp-bilinear filter: keeps texel interiors
            // crisp while softening pixel-grid stair-stepping without samplers.
            let src_pos = (vec2<f32>(local_phys) + vec2<f32>(0.5)) * vec2<f32>(tex_size)
                / vec2<f32>(logical_size * S) - vec2<f32>(0.5);
            let t0 = vec2<i32>(floor(src_pos));
            let frac = src_pos - vec2<f32>(t0);
            // The blend ramp spans two physical pixels (a whole texel at
            // under 2x), so the pixels beside a texel edge take a quarter of
            // the neighbour. A one-pixel ramp falls between the pixel
            // centres of every whole-number ratio and blends nothing there.
            let sharpness = max(0.5 * f32(S) / f32(asset_scale), 1.0);
            let w = clamp((frac - vec2<f32>(0.5)) * sharpness + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
            let c0 = clamp(t0, vec2<i32>(0), tex_size - vec2<i32>(1));
            let c1 = clamp(t0 + vec2<i32>(1), vec2<i32>(0), tex_size - vec2<i32>(1));
            let atlas_o = vec2<i32>(in.image.xy);
            let atlas_l = i32(in.image.z);
            let i00 = textureLoad(atlas, atlas_o + vec2<i32>(c0.x, c0.y), atlas_l, 0).r;
            let i10 = textureLoad(atlas, atlas_o + vec2<i32>(c1.x, c0.y), atlas_l, 0).r;
            let i01 = textureLoad(atlas, atlas_o + vec2<i32>(c0.x, c1.y), atlas_l, 0).r;
            let i11 = textureLoad(atlas, atlas_o + vec2<i32>(c1.x, c1.y), atlas_l, 0).r;
            var sum_rgb = vec3<f32>(0.0);
            var sum_w = 0.0;
            let w00 = (1.0 - w.x) * (1.0 - w.y);
            let w10 = w.x * (1.0 - w.y);
            let w01 = (1.0 - w.x) * w.y;
            let w11 = w.x * w.y;
            if texel_valid(c0.x, c0.y, i00, is_diamond, asset_scale, tex_size) {
                sum_rgb += sample_row_lit(base_row, count, gain, i00, true_color).rgb * w00;
                sum_w += w00;
            }
            if texel_valid(c1.x, c0.y, i10, is_diamond, asset_scale, tex_size) {
                sum_rgb += sample_row_lit(base_row, count, gain, i10, true_color).rgb * w10;
                sum_w += w10;
            }
            if texel_valid(c0.x, c1.y, i01, is_diamond, asset_scale, tex_size) {
                sum_rgb += sample_row_lit(base_row, count, gain, i01, true_color).rgb * w01;
                sum_w += w01;
            }
            if texel_valid(c1.x, c1.y, i11, is_diamond, asset_scale, tex_size) {
                sum_rgb += sample_row_lit(base_row, count, gain, i11, true_color).rgb * w11;
                sum_w += w11;
            }
            if sum_w > 0.0 {
                out.color = vec4<f32>(sum_rgb / sum_w, 0.0);
            } else {
                out.color = sample_row_lit(base_row, count, gain, palette, true_color);
            }
        } else {
            out.color = sample_row_lit(base_row, count, gain, palette, true_color);
        }
        if tint_mode == 7u {
            if a == 0u {
                out.color = vec4<f32>(0.0, 0.0, 0.0, 0.0);
            } else {
                let fog_s = view.biome_fog.w;
                if a < 127u && fog_s > 0u {
                    let graded = vec3<u32>(round(out.color.rgb * 255.0));
                    let dim = 127u - a;
                    let f_w = min((fog_s * dim * 31u + 1968u) / 3937u, 255u);
                    let fogged = (graded * (255u - f_w) + view.biome_fog.xyz * f_w + vec3<u32>(127u)) / 255u;
                    if true_color {
                        out.color = vec4<f32>(vec3<f32>(fogged) / 255.0, 0.0);
                    } else {
                        out.color = vec4<f32>(expand(fogged.r >> 3u, 5u), expand(fogged.g >> 2u, 6u), expand(fogged.b >> 3u, 5u), 0.0);
                    }
                }
            }
        }
    }
    if tint_mode >= 1u && tint_mode <= 6u && tint_intensity > 0u && a > 0u {
        let c = vec3<u32>(round(out.color.rgb * 255.0));
        let t = tint_rgb;
        let s = tint_intensity;
        var res = c;
        if tint_mode == 1u {
            res = (c * (31u - s) + t * s + vec3<u32>(15u)) / 31u;
        } else if tint_mode == 2u {
            res = min(c + (t * s + vec3<u32>(15u)) / 31u, vec3<u32>(255u));
        } else if tint_mode == 3u {
            let mul = (c * t + vec3<u32>(127u)) / 255u;
            res = (c * (31u - s) + mul * s + vec3<u32>(15u)) / 31u;
        } else if tint_mode == 4u {
            let luma = (c.r * 77u + c.g * 150u + c.b * 29u + 128u) >> 8u;
            let tinted = min((vec3<u32>(luma) * t * 3u + vec3<u32>(255u)) / 510u, vec3<u32>(255u));
            res = (c * (31u - s) + tinted * s + vec3<u32>(15u)) / 31u;
        } else if tint_mode == 5u {
            let ao = vec2<i32>(in.image.xy);
            let al = i32(in.image.z);
            var is_edge = tex.x <= 0 || tex.x + 1 >= tex_size.x || tex.y <= 0 || tex.y + 1 >= tex_size.y;
            if !is_edge {
                let n_l = textureLoad(atlas, ao + vec2<i32>(tex.x - 1, tex.y), al, 0).r;
                let n_r = textureLoad(atlas, ao + vec2<i32>(tex.x + 1, tex.y), al, 0).r;
                let n_u = textureLoad(atlas, ao + vec2<i32>(tex.x, tex.y - 1), al, 0).r;
                let n_d = textureLoad(atlas, ao + vec2<i32>(tex.x, tex.y + 1), al, 0).r;
                is_edge = n_l == 0u || n_r == 0u || n_u == 0u || n_d == 0u;
            }
            let eff_s = select(s / 4u, min(31u, (s * 5u + 2u) / 4u), is_edge);
            res = (c * (31u - eff_s) + t * eff_s + vec3<u32>(15u)) / 31u;
        } else {
            let scan_y = local_phys.y / S;
            if (scan_y & 1) != 0 {
                let odd_s = (s * 9u + 10u) / 20u;
                let odd_t = vec3<u32>(t.r >> 1u, t.g >> 1u, t.b >> 1u);
                res = (c * (31u - odd_s) + odd_t * odd_s + vec3<u32>(15u)) / 31u;
            } else {
                res = (c * (31u - s) + t * s + vec3<u32>(15u)) / 31u;
            }
        }
        if true_color {
            out.color = vec4<f32>(vec3<f32>(res) / 255.0, 0.0);
        } else {
            out.color = vec4<f32>(expand(res.r >> 3u, 5u), expand(res.g >> 2u, 6u), expand(res.b >> 3u, 5u), 0.0);
        }
    }
    let code = (in.paint.y >> 1u) & 3u;
    let mask = in.paint.y >> 16u;
    if !is_additive && code == 0u && mask != 0u && !(is_styled && a == 0u) {
        // S-0102 claim 34 and F9: the opaque pixel becomes S | K, the packed
        // shaded pixel united with the mask.
        let s = packed(out.color);
        let u = ((s.r << 11u) | (s.g << 5u) | s.b) | mask;
        out.color = vec4<f32>(
            expand((u >> 11u) & 31u, 5u),
            expand((u >> 5u) & 63u, 6u),
            expand(u & 31u, 5u),
            0.0,
        );
    }
    if is_additive {
        let add_opacity = mask;
        let w = (coverage * add_opacity + 127u) / 255u;
        if w == 0u {
            discard;
        }
        if true_color {
            let d = textureLoad(backdrop, px, 0).rgb;
            let factor = (f32(coverage) / 255.0) * (f32(add_opacity) / 255.0);
            out.color = vec4<f32>(min(d + out.color.rgb * factor, vec3<f32>(1.0)), 0.0);
        } else {
            let sp = packed(out.color);
            let s8 = vec3<u32>((sp.r << 3u) | (sp.r >> 2u), (sp.g << 2u) | (sp.g >> 4u), (sp.b << 3u) | (sp.b >> 2u));
            let dp = packed(textureLoad(backdrop, px, 0));
            let d8 = vec3<u32>((dp.r << 3u) | (dp.r >> 2u), (dp.g << 2u) | (dp.g >> 4u), (dp.b << 3u) | (dp.b >> 2u));
            let add_c = min(d8 + (s8 * w + vec3<u32>(127u)) / 255u, vec3<u32>(255u));
            out.color = vec4<f32>(
                expand(add_c.r >> 3u, 5u),
                expand(add_c.g >> 2u, 6u),
                expand(add_c.b >> 3u, 5u),
                0.0,
            );
        }
    } else if code != 0u {
        if true_color {
            let d = textureLoad(backdrop, px, 0).rgb;
            var factor = 0.25;
            if code == 1u {
                factor = 0.75;
            } else if code == 2u {
                factor = 0.5;
            }
            out.color = vec4<f32>(mix(d, out.color.rgb, factor), 1.0);
        } else {
            // S-0102 claim 32 and F8: blend the packed source channels with the
            // packed channels already drawn there, each channel by itself.
            let s = packed(out.color);
            let d = packed(textureLoad(backdrop, px, 0));
            out.color = vec4<f32>(
                expand(blend(s.r, d.r, code), 5u),
                expand(blend(s.g, d.g, code), 6u),
                expand(blend(s.b, d.b, code), 5u),
                1.0,
            );
        }
    }
    if !is_additive && coverage < 255u {
        if true_color {
            let d = textureLoad(backdrop, px, 0).rgb;
            out.color = vec4<f32>(mix(d, out.color.rgb, f32(coverage) / 255.0), 0.0);
        } else {
            let s = packed(out.color);
            let d = packed(textureLoad(backdrop, px, 0));
            let c = (s * coverage + d * (255u - coverage) + vec3<u32>(127u)) / 255u;
            out.color = vec4<f32>(expand(c.r, 5u), expand(c.g, 6u), expand(c.b, 5u), 0.0);
        }
    }
    // Alpha 0 keeps an opaque drawing's own colour under the blend (design:
    // render (#114)); the translucent pipelines do not blend.
    out.color.a = 0.0;
    out.depth = f32(depth) / 65536.0;
    return out;
}

// The 5-6-5 channels of a colour whose 8-bit channels widen them by
// repeating their top bits (S-0103 claim 9; compose.rs expand565).
fn packed(c: vec4<f32>) -> vec3<u32> {
    let b = vec3<u32>(round(c.rgb * 255.0));
    return vec3<u32>(b.r >> 3u, b.g >> 2u, b.b >> 3u);
}

// A channel of `bits` bits widened to 8 bits, as a unit float.
fn expand(c: u32, bits: u32) -> f32 {
    return f32((c << (8u - bits)) | (c >> (2u * bits - 8u))) / 255.0;
}

// S-0102 F8 for one channel: each division rounds down before the sum.
fn blend(s: u32, d: u32, code: u32) -> u32 {
    if code == 1u {
        return 3u * (s / 4u) + d / 4u;
    } else if code == 2u {
        return s / 2u + d / 2u;
    }
    return s / 4u + 3u * (d / 4u);
}

// A 5-6-5 colour as a target colour (channels widened by repeating their
// top bits, as `packed` reads them back).
fn colour565(c: u32) -> vec4<f32> {
    return vec4<f32>(expand((c >> 11u) & 31u, 5u), expand((c >> 5u) & 63u, 6u), expand(c & 31u, 5u), 1.0);
}

// The target pixel at `p` drawn before the spot batch, widened to 8-bit
// channels with zero low bits (S-0518 F7 and F8, S-0607 F5).
fn widened(p: vec2<i32>) -> vec3<u32> {
    let s = packed(textureLoad(backdrop, p, 0));
    return vec3<u32>(s.r << 3u, s.g << 2u, s.b << 3u);
}

// 8-bit channels reduced to 5-6-5 by dropping the low bits.
fn pack565(c: vec3<u32>) -> u32 {
    return ((c.r >> 3u) << 11u) | ((c.g >> 2u) << 5u) | (c.b >> 3u);
}

fn unpack_rgb(w: u32) -> vec3<u32> {
    return vec3<u32>(w & 255u, (w >> 8u) & 255u, (w >> 16u) & 255u);
}

// Single-pixel drawings (spots.rs): paint.x the kind (0 opaque, 1 additive,
// 2 blended, 3 beam flash, 4 magnetic wave, 5 strike line, 6 strike line
// end marker), paint.y the colour (5-6-5 for opaque and the marker, else
// 8-bit channels red lowest), paint.z the blended weights
// T[w] | T[256 − w] << 16, the wave's k, the strike line's α or the
// marker's over-shroud switch, companion.xy the alpha or source offset,
// place.z the depth bias.
@fragment
fn fs_spot(in: Varyings) -> Fragment {
    let S = view.render_scale;
    let true_color = (view.flags & 1u) != 0u;
    let hidpi_spots = (view.flags & 4u) != 0u;
    let px = vec2<i32>(floor(in.position.xy));
    let world_px = px / S;
    let kind = in.paint.x;
    // S-0607 claim 25: no wave pixel within the margin of the view's edges.
    let m = view.wave_margin;
    if kind == 4u && (world_px.x < m || world_px.y < m || world_px.x >= view.size.x - m || world_px.y >= view.size.y - m) {
        discard;
    }
    var depth = row_depth(world_px.y) + in.place.z;
    if kind == 3u {
        // S-0514 F8: (d(r) + b) mod 65536.
        depth = ((depth % 65536) + 65536) % 65536;
    }
    depth = clamp(depth, 0, 65535);
    let a = textureLoad(light_alpha, world_px, 0).r;
    var sub_core = 1.0;
    if hidpi_spots && S > 1 {
        // Dims the outer corners of the drawing only: a corner the group's
        // other spots touch keeps its light, so a solid beam stays even.
        let sub_f = (vec2<f32>(px - world_px * S) + vec2<f32>(0.5)) / f32(S) - vec2<f32>(0.5);
        let off = abs(sub_f);
        let corner = select(0u, 1u, sub_f.x > 0.0) + select(0u, 2u, sub_f.y > 0.0);
        if min(off.x, off.y) > 0.01 && ((in.depth.w >> corner) & 1u) == 1u {
            sub_core = 1.0 - 0.5 * max(off.x + off.y - 0.25, 0.0);
        }
    }
    let d_back = textureLoad(backdrop, px, 0).rgb * 255.0;
    let d = select(widened(px), vec3<u32>(round(d_back)), true_color);
    var c: vec3<u32>;
    if kind == 0u {
        // S-0518 claim 23: opaque, light-alpha does not apply.
        var out0: Fragment;
        out0.color = colour565(in.paint.y);
        out0.depth = f32(depth) / 65536.0;
        return out0;
    } else if kind == 1u {
        // S-0518 F7.
        let l_raw = unpack_rgb(in.paint.y);
        let l = select(l_raw, vec3<u32>(round(vec3<f32>(l_raw) * sub_core)), hidpi_spots && S > 1);
        var t = d + (l * a) / 128u;
        var k = 0u;
        var x = 0u;
        for (var i = 0; i < 3; i++) {
            if t[i] >= 255u {
                k += 1u;
                x += t[i] - 255u;
            }
        }
        var spill = 0u;
        if k == 1u {
            spill = x / 2u;
        } else if k == 2u {
            spill = x;
        }
        for (var i = 0; i < 3; i++) {
            if t[i] < 255u {
                t[i] += spill;
            }
        }
        c = min(t, vec3<u32>(255u));
    } else if kind == 2u {
        // S-0518 F8, with the pair's first pixel's light-alpha (logical).
        let ap = clamp(world_px + in.companion.xy, vec2<i32>(0), view.size - vec2<i32>(1));
        let a2 = textureLoad(light_alpha, ap, 0).r;
        if a2 == 0u {
            discard;
        }
        let l = unpack_rgb(in.paint.y);
        let tw = in.paint.z & 0xFFFFu;
        let tr = in.paint.z >> 16u;
        c = d;
        for (var i = 0; i < 3; i++) {
            if l[i] > 0u {
                c[i] = min(((d[i] * tr + l[i] * tw) * a2) >> 15u, 255u);
            }
        }
    } else if kind == 5u {
        // S-0519 F8: not drawn where v = 0; capped at 255 (claim 27).
        if a == 0u {
            discard;
        }
        let l = unpack_rgb(in.paint.y);
        let al = select(in.paint.z, u32(round(f32(in.paint.z) * sub_core)), hidpi_spots && S > 1);
        c = min((((d * (256u - al)) / 256u + (l * al) / 256u) * a) / 128u, vec3<u32>(255u));
    } else if kind == 6u {
        // S-0519 claim 27: the end marker, opaque, no light-alpha shading;
        // with the over-shroud switch off (paint.z 0), not drawn at v = 0.
        // Its pipeline has no depth test.
        if in.paint.z == 0u && a == 0u {
            discard;
        }
        var out6: Fragment;
        out6.color = colour565(in.paint.y);
        out6.depth = 0.0;
        return out6;
    } else if kind == 3u {
        // S-0514 claim 25.
        if a == 0u {
            discard;
        }
        let p = unpack_rgb(in.paint.y);
        if true_color {
            let pf = vec3<f32>(p) * sub_core;
            let scaled = select(pf * (f32(a) / 128.0), pf, a == 127u);
            c = min(vec3<u32>(round(scaled)), vec3<u32>(255u));
        } else {
            let l = vec3<u32>((p.r >> 3u) << 3u, (p.g >> 2u) << 2u, (p.b >> 3u) << 3u);
            if a == 127u {
                c = l;
            } else {
                c = min((l * a) / 128u, vec3<u32>(255u));
            }
        }
    } else if kind == 7u {
        // AlphaBlend: straight alpha blend scaled by light-alpha; no-op when alpha == 0 or a == 0.
        let al = in.paint.z;
        if al == 0u || a == 0u {
            discard;
        }
        let l = unpack_rgb(in.paint.y);
        if true_color {
            let eff_a = (f32(al) / 255.0) * sub_core;
            let lit = (vec3<f32>(l) / 255.0) * min(f32(a) / 127.0, 1.0);
            let dst = textureLoad(backdrop, px, 0).rgb;
            var out7: Fragment;
            out7.color = vec4<f32>(mix(dst, lit, eff_a), 1.0);
            out7.depth = f32(depth) / 65536.0;
            return out7;
        } else {
            let a_clamped = min(a, 127u);
            let lit = (l * a_clamped + vec3<u32>(63u)) / 127u;
            c = (lit * al + d * (255u - al) + vec3<u32>(127u)) / 255u;
        }
    } else {
        // S-0607 F5: the source pixel as before the wave drew, boosted; a
        // source beyond the view is the nearest view pixel (design: render
        // (#151), spots.rs wave_source), preserving the subpixel within it.
        let src_world = clamp(world_px + in.companion.xy, vec2<i32>(0), view.size - vec2<i32>(1));
        let src_px = src_world * S + (px - world_px * S);
        let s = select(widened(src_px), vec3<u32>(round(textureLoad(backdrop, src_px, 0).rgb * 255.0)), true_color);
        let k = in.paint.z;
        c = vec3<u32>(min(s.r + ((k / 2u) * s.r) / 256u, 255u), s.g, min(s.b + (4u * k * s.b) / 256u, 255u));
    }
    var out: Fragment;
    if true_color {
        out.color = vec4<f32>(vec3<f32>(c) / 255.0, 1.0);
    } else {
        out.color = colour565(pack565(c));
    }
    out.depth = f32(depth) / 65536.0;
    return out;
}
