// Draws every app icon and brand mark from logo/bark/bark.json.
//
//   node design/brand/_tools/gen-bark-icons.mjs
//
// Needs Node 22+, macOS (iconutil) and `sharp` installed anywhere up the tree from the directory you run it in.
// Every size is drawn from the vectors at that size, so nothing is scaled down.
//
// Writes:
//   logo/bark/*.svg and app-icon-1024.png, readme-header.webp
//   apps/macos/{Fairspoken,FairspokenServer}/Resources/Assets.xcassets/AppIcon.appiconset/*.png
//   apps/macos/Fairspoken/Resources/Assets.xcassets/{BrandTile,MenuBarMark}.imageset
//   apps/macos/Packages/FairspokenUI/Sources/FairspokenUI/BarkMarkPaths.swift
//   src-tauri/icons: every PNG, icon.icns, icon.ico, the iOS set and the Android set
//   src/assets/brand/bark-mark.svg, bark-wordmark.svg and bark-tile.svg
//   src-tauri/src/host/dashboard.html: the header tile's inline image
import { readFileSync, writeFileSync, readdirSync, mkdirSync, rmSync, existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const OUT = REPO + 'design/brand/logo/bark/';
const sharp = createRequire(path.join(process.cwd(), 'x.js'))('sharp');
const round = (v, p = 3) => +v.toFixed(p);
const BARK = JSON.parse(readFileSync(OUT + 'bark.json', 'utf8'));
const { blocks, eyes, colors, tilt, tiltPivot, open, chinPivot, wordmark } = BARK;

// ── The mark ─────────────────────────────────────────────────────────────
// Absolute M, L, H, V, Q and Z commands, turned about the pivots into plain M, L, Q and Z.
function tokens(d) { return d.match(/[MLHVQZ]|-?[\d.]+/g); }
function mapPath(d, f) {
  const t = tokens(d); let i = 0, cmd = '', x = 0, y = 0, out = '';
  const num = () => Number(t[i++]), pt = (a, b) => { const [u, v] = f(a, b); return `${round(u, 1)} ${round(v, 1)}`; };
  while (i < t.length) {
    if (/[A-Z]/.test(t[i])) { cmd = t[i++]; if (cmd === 'Z') { out += 'Z'; continue; } }
    if (cmd === 'H') x = num(); else if (cmd === 'V') y = num();
    else if (cmd === 'Q') { const a = num(), b = num(); x = num(); y = num(); out += `Q${pt(a, b)} ${pt(x, y)}`; continue; }
    else { x = num(); y = num(); }
    out += `${cmd === 'M' ? 'M' : 'L'}${pt(x, y)}`; if (cmd === 'M') cmd = 'L';
  }
  return out;
}
const turn = (deg, [cx, cy]) => { const a = (deg * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a); return (x, y) => [cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c]; };
const lean = turn(tilt, tiltPivot), drop = turn(open, chinPivot);
const head = ['earBack', 'earFront', 'head', 'snout', 'nose'].map((k) => mapPath(blocks[k], lean));
const face = mapPath(eyes, lean);
const chin = mapPath(blocks.chin, lean), chinOpen = mapPath(blocks.chin, (x, y) => lean(...drop(x, y)));
const hinge = lean(...chinPivot).map((v) => round(v, 1));
const word = wordmark.letters.map(([, x, slanted, d]) => mapPath(d, (u, v) => [u + x + (slanted ? v * wordmark.slant : 0), v])).join('');
function bounds(...paths) {
  const n = paths.flatMap((d) => d.match(/-?[\d.]+/g).map(Number)), xs = n.filter((_, i) => i % 2 === 0), ys = n.filter((_, i) => i % 2);
  const x = Math.min(...xs), y = Math.min(...ys); return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
}
const BOX = bounds(...head, chinOpen), WORD = bounds(word);
const view = (b) => `${round(b.x, 1)} ${round(b.y, 1)} ${round(b.w, 1)} ${round(b.h, 1)}`;
/** The mark in one colour. `eye` paints the eyes, and without it they are holes. */
const mark = (fill, eye) => eye
  ? `<path fill="${fill}" d="${head.join('')}${chinOpen}"/><path fill="${eye}" d="${face}"/>`
  : `<mask id="eyes" maskUnits="userSpaceOnUse" x="-100" y="-300" width="1800" height="1800"><path fill="#fff" d="M-100-300H1700V1500H-100Z"/><path fill="#000" d="${face}"/></mask><path mask="url(#eyes)" fill="${fill}" d="${head.join('')}${chinOpen}"/>`;
const svg = (box, body, extra = '') => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}"${extra}>${body}</svg>\n`;
/** The mark centred in a square `size` across at (x, y), `share` of it wide. */
const placed = (x, y, size, share, body) => { const k = (size * share) / BOX.w; return `<g transform="translate(${round(x + size / 2 - (BOX.x + BOX.w / 2) * k)} ${round(y + size / 2 - (BOX.y + BOX.h / 2) * k)}) scale(${round(k, 5)})">${body}</g>`; };
const dataUri = (text) => `data:image/svg+xml;base64,${Buffer.from(text).toString('base64')}`;

// ── The tile ─────────────────────────────────────────────────────────────
// Apple's macOS grid: an 824 body on a 1024 canvas, 100 in from each side, with
// continuous corners and a soft shadow in the margin.
function continuousRect(x, y, size, radius = 185.4, steps = 48) {
  const e = 1.528 * radius;
  const n = Math.log(2) / -Math.log(1 - (radius * (1 - Math.SQRT1_2)) / e);
  const pts = [];
  const corners = [[x + size - e, y + e, 1, -1], [x + size - e, y + size - e, 1, 1], [x + e, y + size - e, -1, 1], [x + e, y + e, -1, -1]];
  corners.forEach(([cx, cy, sx, sy], k) => {
    for (let i = 0; i <= steps; i++) {
      let t = (i / steps) * (Math.PI / 2);
      if (k % 2 === 0) t = Math.PI / 2 - t;
      pts.push(`${round(cx + sx * e * Math.cos(t) ** (2 / n), 2)} ${round(cy + sy * e * Math.sin(t) ** (2 / n), 2)}`);
    }
  });
  return `M${pts.join('L')}Z`;
}
const TILE = continuousRect(100, 100, 824);
/** The icon's drawing. Bark Server tells itself apart with ruled lines behind the dog, like the front of a rack. */
function tileSvg({ server = false, px = 1024 } = {}) {
  // Small icons give the dog more of the tile.
  const share = px <= 16 ? 0.9 : px <= 32 ? 0.84 : px <= 64 ? 0.78 : 0.72, k = Math.max(1, 64 / px);
  const rules = server ? `<g clip-path="url(#t)" stroke="${colors.blueOnDark}" stroke-opacity=".28" stroke-width="${Math.min(8 * k, 30)}">${[0, 1, 2, 3, 4, 5, 6].map((i) => `<path d="M100 ${218 + i * 98}H924"/>`).join('')}</g>` : '';
  return svg('0 0 1024 1024', `<defs><clipPath id="t"><path d="${TILE}"/></clipPath><filter id="s" x="-10%" y="-10%" width="120%" height="125%"><feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#000" flood-opacity=".32"/></filter></defs><path d="${TILE}" fill="${colors.tile}" filter="url(#s)"/>${rules}${placed(100, 100, 824, share, mark(colors.blueOnDark, colors.cream))}`, ` width="${px}" height="${px}"`);
}
const fullBleed = (px, share = 0.68) => svg('0 0 1024 1024', `<path fill="${colors.tile}" d="M0 0H1024V1024H0Z"/>${placed(0, 0, 1024, share, mark(colors.blueOnDark, colors.cream))}`, ` width="${px}" height="${px}"`);
const png = (text, w, h = w) => sharp(Buffer.from(text), { density: 72 }).resize(w, h).png({ compressionLevel: 9 }).toBuffer();
const icon = (px, o = {}) => png(tileSvg({ ...o, px }), px);

// ── Brand files ──────────────────────────────────────────────────────────
const markSvg = svg(view(BOX), mark(colors.blue, colors.cream)), monoSvg = svg(view(BOX), mark(colors.ink));
const wordSvg = svg(view(WORD), `<path fill="${colors.ink}" fill-rule="evenodd" d="${word}"/>`);
const gap = 300, wk = 700 / WORD.h, lockW = BOX.w + gap + WORD.w * wk;
const lockup = (dog, eye, ink) => svg(`${round(BOX.x, 1)} ${round(BOX.y, 1)} ${round(lockW, 1)} ${round(BOX.h, 1)}`, `${mark(dog, eye)}<path fill="${ink}" fill-rule="evenodd" transform="translate(${round(BOX.x + BOX.w + gap - WORD.x * wk)} ${round(BOX.y + BOX.h - 110 - (WORD.y + WORD.h) * wk)}) scale(${round(wk, 4)})" d="${word}"/>`);
for (const [name, text] of [['bark-mark', markSvg], ['bark-mark-mono', monoSvg], ['bark-wordmark', wordSvg], ['bark-lockup-on-light', lockup(colors.blue, colors.cream, colors.ink)], ['bark-lockup-on-dark', lockup(colors.blueOnDark, colors.cream, colors.cream)], ['bark-tile', fullBleed(1024)]]) writeFileSync(`${OUT}${name}.svg`, text);
writeFileSync(OUT + 'app-icon-1024.png', await icon(1024));

// ── macOS ────────────────────────────────────────────────────────────────
const MAC_SIZES = [16, 32, 128, 256, 512].flatMap((pt) => [[pt, 1], [pt, 2]]);
for (const [dir, server] of [['Fairspoken', false], ['FairspokenServer', true]]) {
  const out = `${REPO}apps/macos/${dir}/Resources/Assets.xcassets/AppIcon.appiconset/`;
  for (const [pt, s] of MAC_SIZES) writeFileSync(`${out}icon_${pt}x${pt}${s === 2 ? '@2x' : ''}.png`, await icon(pt * s, { server }));
}
async function imageSet(name, file, scales, draw, properties) {
  const dir = `${REPO}apps/macos/Fairspoken/Resources/Assets.xcassets/${name}.imageset/`;
  mkdirSync(dir, { recursive: true });
  const images = [];
  for (const s of scales) { const filename = `${file}${s > 1 ? `@${s}x` : ''}.png`; writeFileSync(dir + filename, await draw(s)); images.push({ filename, idiom: 'mac', scale: `${s}x` }); }
  writeFileSync(dir + 'Contents.json', JSON.stringify({ images, info: { author: 'xcode', version: 1 }, ...(properties && { properties }) }, null, 2) + '\n');
}
await imageSet('BrandTile', 'brand-tile', [1, 2], (s) => png(fullBleed(128 * s, 0.76), 128 * s));
// The menu bar's mark: one colour with the eyes cut out, which the menu bar tints.
{
  const H = 16, w = Math.ceil((H * BOX.w) / BOX.h);
  await imageSet('MenuBarMark', 'menu-bar-mark', [1, 2], (s) => png(svg(view(BOX), mark('#000'), ` width="${w * s}" height="${H * s}"`), w * s, H * s), { 'template-rendering-intent': 'template' });
}

// ── Tauri ────────────────────────────────────────────────────────────────
const TAURI = REPO + 'src-tauri/icons/';
for (const file of readdirSync(TAURI)) {
  const m = file.match(/^(?:(\d+)x\1(@2x)?|Square(\d+)x\3Logo|StoreLogo|icon)\.png$/);
  if (!m) continue;
  const px = file === 'icon.png' ? 512 : file === 'StoreLogo.png' ? 50 : m[3] ? Number(m[3]) : Number(m[1]) * (m[2] ? 2 : 1);
  writeFileSync(TAURI + file, await icon(px));
}
const iconset = path.join(tmpdir(), `bark-${process.pid}.iconset`);
mkdirSync(iconset, { recursive: true });
for (const [pt, s] of MAC_SIZES) writeFileSync(`${iconset}/icon_${pt}x${pt}${s === 2 ? '@2x' : ''}.png`, await icon(pt * s));
execFileSync('iconutil', ['-c', 'icns', iconset, '-o', TAURI + 'icon.icns']);
rmSync(iconset, { recursive: true });
{
  const sizes = [32, 16, 24, 48, 64, 256];
  const images = [];
  for (const px of sizes) images.push(await icon(px));
  const header = Buffer.alloc(6 + 16 * sizes.length);
  header.writeUInt16LE(1, 2); header.writeUInt16LE(sizes.length, 4);
  let offset = header.length;
  sizes.forEach((px, i) => {
    const e = 6 + 16 * i;
    header.writeUInt8(px % 256, e); header.writeUInt8(px % 256, e + 1);
    header.writeUInt16LE(1, e + 4); header.writeUInt16LE(32, e + 6);
    header.writeUInt32LE(images[i].length, e + 8); header.writeUInt32LE(offset, e + 12);
    offset += images[i].length;
  });
  writeFileSync(TAURI + 'icon.ico', Buffer.concat([header, ...images]));
}
// iOS draws its own corners, so its icons are full-bleed.
if (existsSync(TAURI + 'ios')) {
  for (const file of readdirSync(TAURI + 'ios')) {
    const m = file.match(/^AppIcon-([\d.]+)(?:x[\d.]+)?@(\d)x/);
    if (!m) continue;
    const px = Math.round(Number(m[1]) * Number(m[2]));
    writeFileSync(`${TAURI}ios/${file}`, await sharp(await png(fullBleed(px), px)).flatten({ background: colors.tile }).png().toBuffer());
  }
}
// Android's adaptive icons are 108 dp with the middle 72 dp visible.
for (const [d, k] of [['mdpi', 1], ['hdpi', 1.5], ['xhdpi', 2], ['xxhdpi', 3], ['xxxhdpi', 4]]) {
  const dir = `${TAURI}android/mipmap-${d}`;
  if (!existsSync(dir)) continue;
  writeFileSync(`${dir}/ic_launcher_foreground.png`, await png(fullBleed(108 * k, 0.44), 108 * k));
  for (const f of ['ic_launcher.png', 'ic_launcher_round.png']) if (existsSync(`${dir}/${f}`)) writeFileSync(`${dir}/${f}`, await icon(48 * k));
}
if (existsSync(TAURI + 'android/values/ic_launcher_background.xml')) {
  writeFileSync(TAURI + 'android/values/ic_launcher_background.xml',
    `<?xml version="1.0" encoding="utf-8"?>\n<resources>\n  <color name="ic_launcher_background">${colors.tile}</color>\n</resources>\n`);
}

// ── Web ──────────────────────────────────────────────────────────────────
mkdirSync(REPO + 'src/assets/brand', { recursive: true });
// The apps' own copy keeps the chin as a path of its own, so that the pill can move it.
const appMark = svg(view(BOX), `<path fill="${colors.blue}" d="${head.join('')}"/><path class="chin" fill="${colors.blue}" d="${chinOpen}"/><path class="eyes" fill="${colors.cream}" d="${face}"/>`);
for (const [name, text] of [['bark-mark', appMark], ['bark-wordmark', wordSvg], ['bark-tile', fullBleed(256, 0.76)]]) writeFileSync(`${REPO}src/assets/brand/${name}.svg`, text);
{
  const file = REPO + 'src-tauri/src/host/dashboard.html', html = readFileSync(file, 'utf8');
  const tag = /(<img class="logo-photo" src=")[^"]*(")/;
  if (!tag.test(html)) throw new Error('dashboard.html: no <img class="logo-photo" src="…"> to update');
  writeFileSync(file, html.replace(tag, `$1${dataUri(fullBleed(64, 0.78))}$2`));
}

// ── README header: the lockup on the night painting ──────────────────────
{
  const W = 1920, H = 840, dogs = await sharp(REPO + 'design/brand/paintings/howl.webp').resize(W, H, { fit: 'cover', position: 'bottom' }).toBuffer();
  const lw = 640, lh = Math.round((lw * BOX.h) / lockW), corner = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}"><rect width="${W}" height="${H}" rx="72"/></svg>`);
  const card = await sharp(dogs).composite([{ input: await png(lockup(colors.cream, colors.tile, colors.cream), lw, lh), left: 130, top: 130 }]).png().toBuffer();
  await sharp(card).composite([{ input: corner, blend: 'dest-in' }]).webp({ quality: 84 }).toFile(OUT + 'readme-header.webp');
}

// ── Swift (FairspokenUI's BarkMark and BarkWordmark) ─────────────────────
writeFileSync(REPO + 'apps/macos/Packages/FairspokenUI/Sources/FairspokenUI/BarkMarkPaths.swift', `// Generated by design/brand/_tools/gen-bark-icons.mjs from design/brand/logo/bark/bark.json. Do not edit.
import CoreGraphics

enum BarkMarkPaths {
    /// The mark's extent with the mouth open.
    static let box = CGRect(x: ${round(BOX.x, 1)}, y: ${round(BOX.y, 1)}, width: ${round(BOX.w, 1)}, height: ${round(BOX.h, 1)})
    /// The ears, the head, the snout and the nose.
    static let head = "${head.join('')}"
    static let eyes = "${face}"
    /// The chin with the mouth shut. It swings about \`hinge\`, by \`open\` degrees in the logo.
    static let chin = "${chin}"
    static let hinge = CGPoint(x: ${hinge[0]}, y: ${hinge[1]})
    static let open = ${open}.0

    /// The name in the lettering of BuildDog's wordmark (even-odd).
    static let wordBox = CGRect(x: ${round(WORD.x, 1)}, y: ${round(WORD.y, 1)}, width: ${round(WORD.w, 1)}, height: ${round(WORD.h, 1)})
    static let word = "${word}"
}
`);
console.log('done');
