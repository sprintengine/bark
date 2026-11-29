// Crops the pixel-art logo and traces it to vectors.
//
//   node design/brand/_tools/trace-dog-art.mjs
//
// Needs Node 22+, sharp (`npm i sharp` anywhere up the tree from the directory you run
// it in) and potrace on the PATH.
//
// Source:
//   logo/dog/dog-art-source.png   the artwork as drawn: a border collie barking into a
//                                 microphone, pixel art in black, white and greys
//
// Writes (on a 1024 grid, the art centred with a margin so it sits inside the icon tile):
//   logo/dog/dog-art.svg    every tone, black ground included: the logo
//   logo/dog/dog-mark.svg   the one-colour mark: the white shapes and the floor line,
//                           even-odd, for whatever it sits on to be the dog's black
// and, from SMALL below, a hand-placed drawing for sizes where the art turns to mush:
//   logo/dog/dog-small.svg        the 16 px icon, pixel for pixel: the dog's head in
//                                 profile, barking, on the black tile
//   logo/dog/dog-mark-small.svg   its silhouette in one colour, the eye cut out
//
// Each pixel is snapped to the nearest of the art's tones, a majority filter clears the
// one- and two-pixel rims the source's soft edges leave between tones, and potrace
// traces each tone with sharp corners (alphamax 0), as pixel art wants. Tones are
// stacked lightest on top, each layer covering every lighter one, so neighbouring
// layers never leave a seam.
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const DOG = REPO + 'design/brand/logo/dog/';

async function load(name) {
  try { return await import(name); } catch {}
  const mod = await import(createRequire(path.join(process.cwd(), 'x.js')).resolve(name));
  return mod.default ?? mod;
}
const sharp = (await load('sharp')).default ?? (await load('sharp'));

// ── Crop ─────────────────────────────────────────────────────────────────
// The art's extent in the source (anything brighter than 40 on its black ground),
// measured once: 160–1094 across, 201–997 down. The crop is square, centred on it,
// with the art's width 86% of the side.
const ART = { x0: 160, y0: 201, x1: 1095, y1: 998 };
const SIDE = Math.round((ART.x1 - ART.x0) / 0.86);
const CX = (ART.x0 + ART.x1) / 2, CY = (ART.y0 + ART.y1) / 2;
const crop = { left: Math.round(CX - SIDE / 2), top: Math.round(CY - SIDE / 2), width: SIDE, height: SIDE };

// Traced at 2048 for smooth steps; the paths are written on a 1024 grid.
const N = 2048, GRID = 1024;
const { data: grey } = await sharp(DOG + 'dog-art-source.png')
  .extract(crop).resize(N, N, { kernel: 'lanczos3' }).greyscale().raw().toBuffer({ resolveWithObject: true });

// ── Tones ────────────────────────────────────────────────────────────────
// The art's flat tones, read from a histogram of its untextured regions.
const TONES = [0, 19, 58, 75, 160, 182, 210, 255];
const cls = new Uint8Array(N * N);
for (let i = 0; i < cls.length; i++) {
  let best = 0;
  for (let k = 1; k < TONES.length; k++) if (Math.abs(grey[i] - TONES[k]) < Math.abs(grey[i] - TONES[best])) best = k;
  cls[i] = best;
}

// Majority filter, 7×7, twice: a pixel takes the commonest tone around it.
function majority(src, r) {
  const out = new Uint8Array(src.length);
  const counts = new Uint16Array(TONES.length);
  for (let y = 0; y < N; y++) {
    for (let x = 0; x < N; x++) {
      counts.fill(0);
      for (let dy = -r; dy <= r; dy++) {
        const yy = Math.min(N - 1, Math.max(0, y + dy)) * N;
        for (let dx = -r; dx <= r; dx++) counts[src[yy + Math.min(N - 1, Math.max(0, x + dx))]]++;
      }
      let best = src[y * N + x];
      for (let k = 0; k < TONES.length; k++) if (counts[k] > counts[best]) best = k;
      out[y * N + x] = best;
    }
  }
  return out;
}
const clean = majority(majority(cls, 3), 3);

// ── Trace ────────────────────────────────────────────────────────────────
const work = mkdtempSync(path.join(tmpdir(), 'dog-trace-'));
/**
 * Traces an n×n mask (`inside(i)` for each pixel) with potrace; returns an absolute
 * M/L/Z path, each pixel `k` units wide.
 */
function potrace(n, inside, k) {
  const pgm = Buffer.alloc(n * n);
  for (let i = 0; i < pgm.length; i++) pgm[i] = inside(i) ? 0 : 255;
  const file = path.join(work, 'mask.pgm');
  writeFileSync(file, Buffer.concat([Buffer.from(`P5\n${n} ${n}\n255\n`), pgm]));
  const json = JSON.parse(execFileSync('potrace', ['-b', 'geojson', '-a', '0', '-t', '40', '-o', '-', file], { maxBuffer: 1 << 28 }).toString());
  // potrace's GeoJSON puts the origin bottom-left, one unit per pixel.
  const fmt = (v) => String(+(v * k).toFixed(1));
  const rings = [];
  for (const f of json.features) {
    const polys = f.geometry.type === 'MultiPolygon' ? f.geometry.coordinates : [f.geometry.coordinates];
    for (const poly of polys) {
      for (const ring of poly) {
        const pts = ring.slice(0, -1).map(([x, y]) => `${fmt(x)} ${fmt(n - y)}`);
        rings.push(`M${pts[0]}L${pts.slice(1).join('L')}Z`);
      }
    }
  }
  return rings.join('');
}
/** Traces the art's pixels whose tone `inside` picks, on the 1024 grid. */
const trace = (inside) => potrace(N, (i) => inside(clean[i]), GRID / N);

const layers = [];
for (let k = 1; k < TONES.length; k++) {
  const hex = '#' + TONES[k].toString(16).padStart(2, '0').repeat(3);
  layers.push(`  <path fill="${hex}" fill-rule="evenodd" d="${trace((c) => c >= k)}"/>`);
}
// The mark: the floor grey (210) and white.
const mark = trace((c) => TONES[c] >= 200);

// ── The small drawing ────────────────────────────────────────────────────
// Below about 20 px the art's scene is noise, so the 16 px icon is drawn by hand: the
// head in profile, mouth open, with the collie's dark back of the head and ears in grey
// and three bark lines. ' ' is outside the tile (a 1 px margin, corners cut), '.' the
// tile's black, '+' grey, '#' white.
const SMALL = `
                
  ............  
 ..+..+........ 
 ..++.++.....#. 
 ..++++##...#.. 
 .+++++###..... 
 .++.+#####.... 
 .++++#####+... 
 .++#######.... 
 .+++###....##. 
 .++######..... 
 .++#####...... 
 .+####.....#.. 
 .+####......#. 
  ............  
                `.slice(1).split('\n');
if (SMALL.length !== 16 || SMALL.some((r) => r.length !== 16)) throw new Error('SMALL must be 16 rows of 16');
const SMALL_TONES = { '.': '#000', '+': '#a0a0a0', '#': '#fff' };
const runs = Object.fromEntries(Object.keys(SMALL_TONES).map((ch) => [ch, '']));
SMALL.forEach((row, y) => {
  for (const m of row.matchAll(/([.+#])\1*/g)) runs[m[1]] += `M${m.index} ${y}h${m[0].length}v1h-${m[0].length}Z`;
});
writeFileSync(DOG + 'dog-small.svg', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16" height="16" shape-rendering="crispEdges">
  <title>Bark, small</title>
  <!-- The 16 px icon, drawn pixel for pixel in design/brand/_tools/trace-dog-art.mjs:
       the sheepdog's head in profile, barking, on the black tile. -->
${Object.entries(SMALL_TONES).map(([ch, fill]) => `  <path fill="${fill}" d="${runs[ch]}"/>`).join('\n')}
</svg>
`);
// Its silhouette: every grey and white pixel, traced at 8× so the outline is exact.
const UP = 8;
const markSmall = potrace(16 * UP, (i) => '+#'.includes(SMALL[Math.floor(i / (16 * UP) / UP)][Math.floor((i % (16 * UP)) / UP)]), 1 / UP);
rmSync(work, { recursive: true });

writeFileSync(DOG + 'dog-art.svg', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${GRID} ${GRID}" width="${GRID}" height="${GRID}">
  <title>Bark</title>
  <!-- A border collie barking into a microphone, pixel art traced from
       dog-art-source.png by design/brand/_tools/trace-dog-art.mjs. Each tone covers
       every lighter one; the lightest is drawn last. -->
  <rect width="${GRID}" height="${GRID}" fill="#000"/>
${layers.join('\n')}
</svg>
`);

// The mark's extent, for the Swift and Android copies to fit it.
let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
for (const [, x, y] of mark.matchAll(/([\d.]+) ([\d.]+)/g)) {
  x0 = Math.min(x0, +x); x1 = Math.max(x1, +x); y0 = Math.min(y0, +y); y1 = Math.max(y1, +y);
}
const box = { x: Math.floor(x0), y: Math.floor(y0), w: Math.ceil(x1) - Math.floor(x0), h: Math.ceil(y1) - Math.floor(y0) };
writeFileSync(DOG + 'dog-mark.svg', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box.x} ${box.y} ${box.w} ${box.h}" width="${box.w}" height="${box.h}">
  <title>Bark mark</title>
  <!-- The one-colour mark, on dog-art.svg's 1024 grid: the art's white shapes and its
       floor line, even-odd. Whatever it sits on is the dog's black. Generated by
       design/brand/_tools/trace-dog-art.mjs. -->
  <path id="dog" fill="#fff" fill-rule="evenodd" d="${mark}"/>
</svg>
`);
// The silhouette fills columns 2–13 and rows 2–13 of the 16 grid.
writeFileSync(DOG + 'dog-mark-small.svg', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="2 2 12 12" width="120" height="120">
  <title>Bark mark, small</title>
  <!-- The one-colour mark for small sizes, on dog-small.svg's 16 grid: the barking
       head's silhouette with the eye cut out, even-odd. Generated by
       design/brand/_tools/trace-dog-art.mjs. -->
  <path id="dog" fill="#fff" fill-rule="evenodd" d="${markSmall}"/>
</svg>
`);
console.log('crop', crop, 'mark box', box);
