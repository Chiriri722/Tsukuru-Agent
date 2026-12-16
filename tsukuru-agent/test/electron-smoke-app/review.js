// Optional local recording. Only these synthetic BrowserWindows are sampled.
// The normal CI smoke has no multimedia dependency and keeps no captures.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { appRoot } = require('./nativeCli');
const { setTimeout: sleep } = require('node:timers/promises');

function createReview(root) {
  if (process.env.TSUKURU_SMOKE_REVIEW !== '1') {
    return { hold: async () => {}, finish: () => {} };
  }
  const parent = path.join(appRoot, 'tmp/pr11-review');
  fs.mkdirSync(parent, { recursive: true });
  const output = fs.mkdtempSync(path.join(parent, 'electron-'));
  const frames = path.join(root, 'frames');
  fs.mkdirSync(frames);
  const fps = 8;
  let index = 0;

  async function hold(window, name, screenshotOnly = false) {
    await sleep(300);
    const start = Date.now();
    for (let frame = 0; frame < fps * 3; frame++) {
      const page = await window.webContents.capturePage();
      if (page.isEmpty()) throw new Error('Electron returned an empty capture');
      const png = page.toPNG();
      if (screenshotOnly || frame === fps) fs.writeFileSync(path.join(output, name + '.png'), png);
      if (screenshotOnly) return;
      fs.writeFileSync(path.join(frames, String(index++).padStart(4, '0') + '.png'), png);
      await sleep(Math.max(0, start + (frame + 1) * 1000 / fps - Date.now()));
    }
  }
  function finish() {
    const target = path.join(output, 'pr11-review.mp4');
    const child = spawnSync(process.env.FFMPEG_PATH || 'ffmpeg', [
      '-nostdin', '-loglevel', 'error', '-framerate', String(fps), '-i', path.join(frames, '%04d.png'),
      '-vf', 'pad=ceil(iw/2)*2:ceil(ih/2)*2', '-c:v', 'libx264',
      '-pix_fmt', 'yuv420p', '-crf', '17', '-movflags', '+faststart', target,
    ], { windowsHide: true, timeout: 60000, encoding: 'utf8' });
    if (child.error) throw child.error;
    if (child.status !== 0) throw new Error(child.stderr);
    process.stderr.write('Saved ' + index / fps + 's Electron smoke capture in ' + path.relative(appRoot, output) + '\n');
  }
  return { hold, finish };
}

module.exports = { createReview };
