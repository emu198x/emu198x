// Run after building this crate with wasm-pack --target web --release.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { once } from 'node:events';

const chrome = process.env.CHROME_BIN || (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'google-chrome');
const files = new Map([
  ['/collision.mjs', ['./fixtures/meteor-storm/collision.mjs', 'text/javascript']],
  ['/emu198x_spectrum_web.js', ['../pkg/emu198x_spectrum_web.js', 'text/javascript']],
  ['/emu198x_spectrum_web_bg.wasm', ['../pkg/emu198x_spectrum_web_bg.wasm', 'application/wasm']],
]);
const page = `<!doctype html><meta charset="utf-8"><script type="module">
  try {
    const [{default: init, Spectrum}, {checkCollision, checkCollisionReplay, checkEditedCollisionReplay}] = await Promise.all([
      import('./emu198x_spectrum_web.js'), import('./collision.mjs')
    ]);
    await init();
    const observations = checkCollision(Spectrum);
    const replay = checkCollisionReplay(Spectrum);
    const editedReplay = checkEditedCollisionReplay(Spectrum);
    await fetch('/result', {method: 'POST', body: JSON.stringify({observations, replay, editedReplay})});
  } catch (error) {
    await fetch('/result', {method: 'POST', body: JSON.stringify({error: String(error.stack || error)})});
  }
</script>`;

const profile = await mkdtemp(join(tmpdir(), 'emu198x-meteor-storm-'));
const result = Promise.withResolvers();
const server = createServer(async (request, response) => {
  if (request.method === 'POST' && request.url === '/result') {
    try {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      result.resolve(JSON.parse(Buffer.concat(chunks)));
      response.end();
    } catch (error) {
      result.reject(error);
      response.writeHead(400).end();
    }
  } else if (request.url === '/') {
    response.writeHead(200, { 'Content-Type': 'text/html' }).end(page);
  } else if (files.has(request.url)) {
    try {
      const [path, type] = files.get(request.url);
      const content = await readFile(new URL(path, import.meta.url));
      response.writeHead(200, { 'Content-Type': type }).end(content);
    } catch (error) {
      result.reject(error);
      response.writeHead(500).end();
    }
  } else {
    response.writeHead(404).end();
  }
});

let browser;
const timer = setTimeout(() => result.reject(new Error('Chrome did not report a collision result')), 30_000);
try {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  browser = spawn(chrome, [
    '--headless', '--no-first-run', '--no-default-browser-check',
    `--user-data-dir=${profile}`, `http://127.0.0.1:${server.address().port}/`,
  ], { stdio: 'ignore' });
  browser.on('error', result.reject);
  const closed = new Promise(resolve => browser.once('close', resolve));
  browser.on('exit', (code, signal) => result.reject(new Error(`Chrome exited (${code ?? signal})`)));
  try {
    const { error, observations, replay, editedReplay } = await result.promise;
    assert.equal(error, undefined, error);
    assert.equal(observations.length, 2);
    console.log('Meteor Storm collision decisions in Chrome:', JSON.stringify(observations));
    assert.equal(replay.length, 2);
    console.log('Meteor Storm collision replay in Chrome:', JSON.stringify(replay));
    console.log('Meteor Storm edited replay in Chrome:', JSON.stringify(editedReplay));
  } finally {
    browser.kill();
    await closed;
  }
} finally {
  clearTimeout(timer);
  server.close();
  // Chrome helpers can finish writing the profile just after the parent exits.
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
