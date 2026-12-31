// Comic Boom. Hand-lettered paths, no font or external artwork.
// Run with Node and redirect stdout to boom.svg. See README.md for rasterization.

const width = 176, height = 144, columns = 5, rows = 4;
const ink = '#21142d', red = '#ee203e', gold = '#ffcb13', paper = '#fff9df';

const defs = `
<linearGradient id="fire" x2="0" y2="1">
  <stop stop-color="#fff593"/><stop offset=".46" stop-color="#ffdc22"/>
  <stop offset="1" stop-color="#ff8316"/>
</linearGradient>
<linearGradient id="type" x2="0" y2="1">
  <stop stop-color="#ffffff"/><stop offset=".52" stop-color="#fffef0"/>
  <stop offset=".53" stop-color="#fff4b1"/><stop offset="1" stop-color="#ffda3b"/>
</linearGradient>
<pattern id="dots" patternUnits="userSpaceOnUse" width="4.4" height="4.4" patternTransform="rotate(32)">
 <circle cx="2.2" cy="2.2" r="1.25" fill="#ed4420"/>
</pattern>
<path id="blast" d="M-59 4 L-73 -14 -47 -10 -58 -34 -27 -20 -32 -44 -12 -24 0 -39 7 -23 35 -43 30 -21 54 -30 47 -14 73 -15 58 2 70 14 42 13 54 34 24 22 17 42 4 25 -17 40 -17 24 -43 37 -36 21 -62 25 -51 11 -73 12Z"/>
<path id="inner" d="M-46 6 -64 -10 -39 -7 -50 -26 -21 -16 -27 -34 -10 -17 -1 -31 5 -16 29 -33 25 -16 47 -24 42 -10 65 -12 51 3 62 10 34 9 46 27 19 18 15 34 4 19 -13 33 -12 18 -37 30 -30 16 -55 20 -43 9 -61 10Z"/>
<path id="star" d="M0 -8 2.4 -2.6 8 -2.1 3.5 1.8 4.9 7 0 4 -5 7 -3.4 1.7 -8 -2.5 -2.2 -2.6Z"/>
<path id="spark" d="M0 -7 Q1 -1 5 0 Q1 1 0 7 Q-1 1 -5 0 Q-1 -1 0 -7"/>
<g id="word" fill-rule="evenodd">
  <path d="M-51 -12 Q-27 -20 -33 -3 Q-34 -1 -37 0 C-28 1 -31 12 -40 13 L-51 14Z M-44 -8 L-44 -2 Q-34 -6 -44 -8Z M-44 3 L-44 9 Q-33 5 -44 3Z" transform="rotate(-6 -41 0)"/>
  <ellipse cx="-21" cy="-1" rx="10.6" ry="14.6" transform="rotate(-7 -21 -1)"/>
  <ellipse cx="1" cy="-2" rx="10.4" ry="15.3" transform="rotate(7 1 -2)"/>
  <path d="M12 12 15 -16 24 -15 27 -3 32 -14 41 -13 39 14 31 13 33 0 26 11 22 0 20 13Z"/>
  <path d="M44 4 45 -16 55 -17 49 4Z M43 10 A4.3 4.3 0 1 0 51.6 10 A4.3 4.3 0 1 0 43 10" transform="rotate(6 48 0)"/>
</g>`;

function use(id, fill, strokeWidth = 0, stroke = ink, transform = '') {
  return `<use xlink:href="#${id}" fill="${fill}" stroke="${stroke}" stroke-width="${strokeWidth}" transform="${transform}"/>`;
}

function word(t) {
  const pupil = t < 5 ? 2 : t < 9 ? -1 : t < 13 ? 1 : 0;
  let s = use('word', ink, 5, ink, 'translate(0 3)') + use('word', red, 1, red, 'translate(0 3)') +
    use('word', 'url(#type)', 2.6);
  for (const [cx, cy, sign] of [[-21, -1, 1], [1, -2, -1]]) {
    const x = cx + sign * 2.5;
    s += `<ellipse cx="${cx}" cy="${cy}" rx="7.9" ry="11.5" fill="#fff"/>`;
    if (t === 10) {
      s += `<path d="M${cx - 5} ${cy + 1} q5 -6 10 -1" stroke="${ink}" stroke-width="2.8" fill="none"/>`;
    } else {
      s += `<ellipse cx="${x}" cy="${cy + pupil}" rx="4.4" ry="${t === 9 ? 4 : 7}" fill="${ink}"/>
       <circle cx="${x - 1}" cy="${cy + pupil - 2}" r="1.55" fill="white"/>`;
    }
  }
  return `<g transform="skewX(-9)">${s}</g>`;
}

// Punch out, bounce back, glance sideways and blink, squash, then pop.
// [horizontal scale, vertical scale, rotation in degrees] for each visible pose.
const poses = [
  [.33, .45, 0], [.65, .8, 4], [1.01, 1.04, -4], [1.04, 1.1, -9],
  [.94, .9, -6], [.97, .96, -5], [1, 1, -7], [1, .99, -7],
  [1, .98, -7], [1.01, .96, -7], [1.015, .91, -7], [1, 1.01, -7],
  [1, 1, -7], [.97, .98, -7], [1.01, .8, -5], [.78, .91, -4],
  [.46, .62, 2], [.17, .31, 8],
];

// Star origin, size, and takeoff delay in frames.
const stars = [
  [-64, -31, 1, 1], [61, 22, .95, 0], [-46, 38, .68, 2],
  [49, -40, .72, 1], [-69, 14, .62, 2], [67, -29, .5, 0],
];
const sparks = [
  [-52, -13, 1], [-19, 27, 0], [24, -25, 2],
  [46, 12, 0], [-9, -9, 3], [8, 14, 2],
];

function draw(t) {
  const up = Math.min(20, 2 * t) + Math.max(0, t - 12) * 2;
  let s = '';
  const pose = poses[t];
  if (pose) {
    const [sx, sy, rot] = pose;
    const transform = `scale(${sx} ${sy}) rotate(${rot})`;
    let b = use('blast', ink, 4.5, ink, 'translate(0 2)') + use('blast', red, 1, paper)
      + use('inner', 'url(#fire)', 1.6) + use('inner', 'url(#dots)')
      + use('inner', '#ffed4f', 0, ink, 'scale(.84 .76)');
    if (t === 0) b += use('inner', 'white');
    else b += word(t);
    s += `<g transform="translate(0 ${-up}) ${transform}">${b}</g>`;
  }
  // Bits of the blast fly out on separate arcs.
  for (const [x, y, size, delay] of stars) {
    const a = t - delay;
    if (a < 0 || a > 16) continue;
    const r = Math.min(1, .32 + .2 * a) + .01 * a;
    const scale = size * Math.min(1, (a + 1) * .35, (17 - a) * .16);
    const transform = `translate(${x * r} ${y * r - up + a * a * .07}) rotate(${x * 2 + a * 13}) scale(${scale})`;
    s += use('star', gold, 2.3, ink, transform);
  }
  if (t > 11) {
    for (const [x, y, delay] of sparks) {
      const a = t - 12 - delay;
      if (a < 0) continue;
      const scale = Math.min(1, (a + 1) * .5, (20 - t) * .36);
      s += use('spark', paper, 1, ink, `translate(${x} ${y - up - a * 1.7}) scale(${scale})`);
    }
  }
  return s;
}

const pics = Array.from({ length: columns * rows }, (_, t) => {
  const x = (t % columns + .5) * width;
  const y = (Math.floor(t / columns) + .5) * height + 14;
  return `<g transform="translate(${x} ${y})">${draw(t)}</g>`;
});
const w = width * columns, h = height * rows;
process.stdout.write(`<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${w * 3}" height="${h * 3}" viewBox="0 0 ${w} ${h}" stroke-linejoin="round" stroke-linecap="round"><defs>${defs}</defs>${pics.join('\n')}</svg>`);
