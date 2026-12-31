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
    _pad: i32,
    // Physical target dimensions (size * render_scale).
    target_size: vec2<i32>,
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
// bytes in bits 8 to 15 and 16 to 23; the colour, and the blended weights
// or the wave's k.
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
    out.depth = vec4<u32>(0u, 0u, 0xFFFFFFFFu, 0u);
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

struct Fragment {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_main(in: Varyings) -> Fragment {
    let S = view.render_scale;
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
    let in_dia = select(
        in_diamond(local.x, local.y),
        in_diamond_scaled(tex.x, tex.y, tex_size.x, tex_size.y),
        asset_scale > 1,
    );
    if index == 0u && !((in.paint.y & 1u) == 1u && in_dia) {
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
        pix.color = vec4<f32>(expand(c.r >> 3u, 5u), expand(c.g >> 2u, 6u), expand(c.b >> 3u, 5u), 0.0);
        pix.depth = f32(depth) / 65536.0;
        return pix;
    }
    let direct = (in.paint.y & 32u) != 0u;
    var row = i32(in.paint.x);
    var count = in.paint.z;
    var rho = in.paint.w;
    if direct {
        row = i32(in.paint.x & 65535u);
        count = in.paint.x >> 16u;
        rho = in.paint.w & 65535u;
    }
    var gain = 127u * 127u;
    if count > 0u {
        // S-0104 claim 15: row = min(N - 1, floor(a * rho * (N - 1) / 32258)),
        // a the pixel's light-alpha value after the covers (S-0110 claim 5).
        gain = textureLoad(light_alpha, world_px, 0).r * rho;
        let span = i32(count) - 1;
        row = row + min(span, (i32(gain) * span) / 32258);
    }
    // design: render (#151): a pixel whose row is past the scene's rows is not drawn and stores no depth, as on the CPU
    if row >= view.rows {
        discard;
    }
    let column = row / view.rows_per_column;
    let y = row - column * view.rows_per_column;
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
        if palette == 0u {
            let rgb = texel.rgb;
            let c = min(rgb * gain / (127u * 127u), vec3<u32>(255u));
            out.color = vec4<f32>(expand(c.r >> 3u, 5u), expand(c.g >> 2u, 6u), expand(c.b >> 3u, 5u), 0.0);
        }
    }
    if !direct || palette != 0u {
        out.color = textureLoad(rows, vec2<i32>(column * 256 + i32(palette), y), 0);
    }
    let code = (in.paint.y >> 1u) & 3u;
    let mask = in.paint.y >> 16u;
    if code == 0u && mask != 0u {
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
    if code != 0u {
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
    if coverage < 255u {
        let s = packed(out.color);
        let d = packed(textureLoad(backdrop, px, 0));
        let c = (s * coverage + d * (255u - coverage) + vec3<u32>(127u)) / 255u;
        out.color = vec4<f32>(expand(c.r, 5u), expand(c.g, 6u), expand(c.b, 5u), 0.0);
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
    let d = widened(px);
    var c: vec3<u32>;
    if kind == 0u {
        // S-0518 claim 23: opaque, light-alpha does not apply.
        var out0: Fragment;
        out0.color = colour565(in.paint.y);
        out0.depth = f32(depth) / 65536.0;
        return out0;
    } else if kind == 1u {
        // S-0518 F7.
        let l = unpack_rgb(in.paint.y);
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
        let al = in.paint.z;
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
        let l = vec3<u32>((p.r >> 3u) << 3u, (p.g >> 2u) << 2u, (p.b >> 3u) << 3u);
        if a == 127u {
            c = l;
        } else {
            c = min((l * a) / 128u, vec3<u32>(255u));
        }
    } else {
        // S-0607 F5: the source pixel as before the wave drew, boosted; a
        // source beyond the view is the nearest view pixel (design: render
        // (#151), spots.rs wave_source), preserving the subpixel within it.
        let src_world = clamp(world_px + in.companion.xy, vec2<i32>(0), view.size - vec2<i32>(1));
        let src_px = src_world * S + (px - world_px * S);
        let s = widened(src_px);
        let k = in.paint.z;
        c = vec3<u32>(min(s.r + ((k / 2u) * s.r) / 256u, 255u), s.g, min(s.b + (4u * k * s.b) / 256u, 255u));
    }
    var out: Fragment;
    out.color = colour565(pack565(c));
    out.depth = f32(depth) / 65536.0;
    return out;
}
