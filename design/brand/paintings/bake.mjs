// Paints every scene and writes the files that the apps ship.
//
//   node design/brand/paintings/bake.mjs           # every scene
//   node design/brand/paintings/bake.mjs --resize  # only remake the app files from the .webp masters here
//
// Needs Node 22+, Google Chrome, sips (macOS), and `playwright-core` and `sharp` installed anywhere up the tree from the
// directory you run it in.
//
// dog-day.png and dog-night.png are the dog that stands in the scenes. They were rendered from the 3D dog that the
// builddog.dev site draws (website/public/dogkit.js in the BuildDog repository).
import { createRequire } from 'node:module'
import { existsSync, readFileSync, writeFileSync, mkdirSync, rmSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const HERE = fileURLToPath(new URL('./', import.meta.url)), REPO = path.join(HERE, '../../../')
const need = createRequire(path.join(process.cwd(), 'x.js')), sharp = need('sharp')
const SCENES = ['howl', 'call', 'shore']

if (!process.argv.includes('--resize')) {
  const { chromium } = need('playwright-core')
  const server = createServer((q, r) => {
    const f = path.join(HERE, path.basename(q.url.split('?')[0]))
    if (existsSync(f)) r.end(readFileSync(f)); else r.writeHead(404).end()
  }).listen(0, '127.0.0.1')
  await new Promise((ok) => server.on('listening', ok))
  const browser = await chromium.launch({ channel: 'chrome' })
  await Promise.all(SCENES.map(async (scene) => {
    const page = await browser.newPage()
    await page.goto(`http://127.0.0.1:${server.address().port}/bake.html?scene=${scene}`)
    await page.waitForFunction(() => document.title === 'done', null, { timeout: 200000 })
    const png = Buffer.from((await page.evaluate(() => window.png())).split(',')[1], 'base64')
    // The first few columns can miss a stroke, so they are cut off.
    await sharp(png).extract({ left: 6, top: 0, width: 2394, height: 1400 }).resize(2400, 1400, { fit: 'fill' }).webp({ quality: 80, effort: 6 }).toFile(`${HERE}${scene}.webp`)
  }))
  await browser.close(); server.close()
}

// The sidebar stands on a quiet copy. Its tones are squeezed toward the theme's ground, which keeps the smallest sidebar text
// at 4.5:1 or better on it.
const QUIET = { howl: { gain: [0.17, 0.17, 0.17], ground: [0.025, 0.032, 0.06] }, call: { gain: [0.17, 0.15, 0.12], ground: [0.795, 0.795, 0.77] } }
const web = `${REPO}src/assets/paintings/`
mkdirSync(web, { recursive: true })
for (const [scene, q] of Object.entries(QUIET)) {
  const full = sharp(`${HERE}${scene}.webp`), quiet = full.clone().removeAlpha().linear(q.gain, q.ground.map((v) => v * 255))
  await full.clone().webp({ quality: 78, effort: 6 }).toFile(`${web}${scene}.webp`)
  await quiet.clone().webp({ quality: 70, effort: 6 }).toFile(`${web}${scene}-quiet.webp`)
  // Asset catalogues take HEIC, and not WebP.
  for (const [name, image, quality] of [[scene, full.clone(), 62], [`${scene}-quiet`, quiet.clone(), 55]]) {
    const png = path.join(tmpdir(), `${name}-${process.pid}.png`), set = `${REPO}apps/macos/Fairspoken/Resources/Assets.xcassets/Painting-${name}.imageset/`
    await image.png().toFile(png); mkdirSync(set, { recursive: true })
    execFileSync('sips', ['-s', 'format', 'heic', '-s', 'formatOptions', String(quality), png, '--out', `${set}${name}.heic`], { stdio: 'ignore' })
    rmSync(png)
    writeFileSync(`${set}Contents.json`, JSON.stringify({ images: [{ filename: `${name}.heic`, idiom: 'universal' }], info: { author: 'xcode', version: 1 } }, null, 2) + '\n')
  }
}
console.log('done')
