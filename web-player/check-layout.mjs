// Real Chrome layout and native keyboard input, with no extra dependencies.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const chrome = process.env.CHROME_BIN || (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'google-chrome');
const profiles = await readFile(path.join(root, 'crates/runtime-commodore-amiga/src/profiles.rs'), 'utf8');
const displayNames = profiles.split('pub const fn display_name(self)')[1]?.split('/// RAM layout')[0];
const models = [...(displayNames || '').matchAll(/Self::\w+ => "([^"]+)"/g)].map(match => match[1]);
assert(models.length >= 18, 'Read the real Amiga model names; an empty fixture must fail');
const server = createServer(async (request, response) => {
  try {
    const pathname = new URL(request.url, 'http://localhost').pathname;
    if (pathname === '/web-player/layout-models.json') {
      response.setHeader('Content-Type', 'application/json');
      response.end(JSON.stringify(models));
      return;
    }
    // The builder copies these two helpers in beside the player's own files.
    const shared = {'/web-player/src/mouse.js': 'mouse.js', '/web-player/src/audio.js': 'audio.js'}[pathname];
    const filename = path.resolve(root, shared ? `crates/emu198x-commodore-web/example/${shared}` : '.' + decodeURIComponent(pathname));
    if (!filename.startsWith(root + path.sep)) throw new Error('Outside fixture root');
    const content = await readFile(filename);
    response.setHeader('Content-Type', ({'.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript'})[path.extname(filename)] || 'application/octet-stream');
    response.end(content);
  } catch { response.writeHead(404); response.end(); }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const temporary = await mkdtemp(path.join(tmpdir(), 'emu198x-layout-'));
let socket, child;
try {
  child = spawn(chrome, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${temporary}`,
    '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
  let launchError;
  child.on('error', error => { launchError = error; });
  let port;
  for (let attempt = 0; attempt < 100; attempt++) {
    if (launchError) throw launchError;
    try { port = Number((await readFile(path.join(temporary, 'DevToolsActivePort'), 'utf8')).split('\n')[0]); break; }
    catch { await delay(50); }
  }
  assert(port, 'Chrome did not open its debugging endpoint within five seconds');
  const targets = await fetch(`http://127.0.0.1:${port}/json/list`, {signal: AbortSignal.timeout(5000)}).then(response => response.json());
  socket = new WebSocket(targets.find(target => target.type === 'page').webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('Chrome debugging socket timed out')), 5000);
    socket.onopen = () => { clearTimeout(timer); resolve(); };
    socket.onerror = error => { clearTimeout(timer); reject(error); };
  });
  let serial = 0;
  const pending = new Map();
  socket.onmessage = ({data}) => {
    const message = JSON.parse(data), entry = pending.get(message.id);
    if (!entry) return;
    pending.delete(message.id); clearTimeout(entry.timer);
    if (message.error) entry.reject(new Error(JSON.stringify(message.error)));
    else entry.resolve(message.result);
  };
  const call = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++serial;
    const timer = setTimeout(() => { pending.delete(id); reject(new Error(`${method} timed out`)); }, 10000);
    pending.set(id, {resolve, reject, timer}); socket.send(JSON.stringify({id, method, params}));
  });
  const evaluate = async expression => {
    const result = await call('Runtime.evaluate', {expression, awaitPromise: true, returnByValue: true});
    assert(!result.exceptionDetails, JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  await call('Page.enable');
  const receipts = [];
  for (const width of [320, 390, 1280]) for (const theme of ['light', 'dark']) {
    await call('Emulation.setDeviceMetricsOverride', {width, height: 900, deviceScaleFactor: 1, mobile: false});
    await call('Emulation.setEmulatedMedia', {features: [{name: 'prefers-color-scheme', value: theme}]});
    const url = `http://127.0.0.1:${server.address().port}/web-player/check-layout.html?width=${width}&theme=${theme}${process.argv.includes('--negative') ? '&negative=1' : ''}`;
    await call('Page.navigate', {url});
    let ready = false;
    for (let attempt = 0; attempt < 100; attempt++) {
      ready = await evaluate(`location.href === ${JSON.stringify(url)} && document.readyState === "complete" && Boolean(window.ready)`);
      if (ready) break;
      await delay(20);
    }
    assert(ready, 'Layout fixture did not load');
    await evaluate('window.ready');
    await evaluate(`document.documentElement.style.colorScheme = ${JSON.stringify(theme)}`);
    const bounds = await evaluate(`(() => {
      const root = document.querySelector('emu198x-player').shadowRoot;
      return {viewport: innerWidth, document: document.documentElement.scrollWidth,
        controls: ['variant', 'slot'].map(id => {
          const control = root.getElementById(id), box = control.getBoundingClientRect();
          const label = control.closest('label').getBoundingClientRect();
          return {id, left: box.left, right: box.right, width: box.width, height: box.height,
            labelLeft: label.left, labelRight: label.right, options: control.options.length};
        })};
    })()`);
    assert.equal(bounds.viewport, width, 'Test must run at the requested CSS viewport width');
    assert(bounds.document <= width, `${width}/${theme}: document overflows to ${bounds.document}px`);
    for (const control of bounds.controls) {
      assert(control.left >= 24 && control.right <= width - 24 + 1, JSON.stringify(control));
      assert(control.labelLeft >= 24 && control.labelRight <= width - 24 + 1, JSON.stringify(control));
      assert(control.width >= 44 && control.height >= 44 && control.options > 1, JSON.stringify(control));
    }
    // Tab from the canvas through the production template to the model select.
    await evaluate("document.querySelector('emu198x-player').shadowRoot.getElementById('screen').focus()");
    for (let attempt = 0; attempt < 20; attempt++) {
      await call('Input.dispatchKeyEvent', {type: 'keyDown', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9});
      await call('Input.dispatchKeyEvent', {type: 'keyUp', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9});
      if (await evaluate("document.querySelector('emu198x-player').shadowRoot.activeElement?.id === 'variant'")) break;
    }
    assert(await evaluate("document.querySelector('emu198x-player').shadowRoot.activeElement?.id === 'variant'"), 'Model must be reachable by Tab');
    assert(await evaluate("document.querySelector('emu198x-player').shadowRoot.activeElement.matches(':focus-visible')"), 'Keyboard focus must be visible');
    const before = await evaluate("document.querySelector('emu198x-player').shadowRoot.activeElement.value");
    // Native typeahead stays in Blink on every platform. On macOS arrows open
    // an OS popup which CDP cannot drive (chrome-devtools-mcp issue #3033).
    for (const key of 'Commodore Amiga 1200') {
      await call('Input.dispatchKeyEvent', {type: 'keyDown', key, text: key});
      await call('Input.dispatchKeyEvent', {type: 'keyUp', key});
    }
    const selection = await evaluate(`({value: document.querySelector('emu198x-player').shadowRoot.getElementById('variant').value, changes: window.changes})`);
    assert(selection.value !== before && selection.changes > 0, `Native keyboard selection must change the model: ${JSON.stringify({before, selection})}`);
    if (process.env.PLAYER_LAYOUT_SCREENSHOTS) {
      const {data} = await call('Page.captureScreenshot');
      await writeFile(path.join(process.env.PLAYER_LAYOUT_SCREENSHOTS, `${width}-${theme}.png`), Buffer.from(data, 'base64'));
    }
    receipts.push({width, theme, document: bounds.document, controls: bounds.controls, keyboard: 'passed'});
  }
  // A program waiting for ROM files: the choosers must be what the visitor sees.
  for (const [width, model] of [[390, 'a500'], [1280, 'a500'], [1280, 'a1200']]) {
    await call('Emulation.setDeviceMetricsOverride', {width, height: 800, deviceScaleFactor: 1, mobile: false});
    const url = `http://127.0.0.1:${server.address().port}/web-player/check-rom-files.html?width=${width}&model=${model}`;
    await call('Page.navigate', {url});
    let ready = false;
    for (let attempt = 0; attempt < 100 && !ready; attempt++) {
      ready = await evaluate(`location.href === ${JSON.stringify(url)} && document.readyState === "complete" && Boolean(window.ready)`);
      if (!ready) await delay(20);
    }
    assert(ready, 'ROM file fixture did not load');
    await evaluate('window.ready');
    const state = () => evaluate(`(() => {
      const root = document.querySelector('emu198x-player').shadowRoot;
      const shown = id => root.getElementById(id).checkVisibility();
      return {focus: root.activeElement?.id, boots: window.boots, status: root.getElementById('status').textContent,
        intro: root.getElementById('firmware-intro').textContent,
        shown: ['screen', 'kickstart', 'boot', 'choose-media', 'fullscreen', 'sound', 'variant', 'save-settings', 'report', 'error-help'].filter(shown),
        start: root.getElementById('boot').getBoundingClientRect().bottom, said: root.getElementById('status').getBoundingClientRect().top,
        document: document.documentElement.scrollWidth};
    })()`);
    const until = async (test, message) => {
      for (let attempt = 0; attempt < 100; attempt++) { const now = await state(); if (test(now)) return now; await delay(20); }
      assert.fail(`${width}: ${message}: ${JSON.stringify(await state())}`);
    };
    const press = id => evaluate(`document.querySelector('emu198x-player').shadowRoot.getElementById('${id}').click()`);
    const hand = () => evaluate("window.player.loadMedia({name: 'game.adf', bytes: new Uint8Array(8)}).catch(error => String(error))");
    assert.match((await state()).intro, /^This computer needs ROM files to start\./, `${model}: say that the ROM files are needed`);

    assert.equal(await hand(), false, 'A program waits while ROM files are missing');
    let now = await state();
    assert.deepEqual(now.shown, ['kickstart', 'boot', 'report'], 'Only the ROM choosers, Start and problem reports while a program waits');
    assert.equal(now.focus, 'kickstart'); assert.equal(now.status, '', 'Asking for a ROM is not an error');
    assert(now.start <= 800, `${width}: Start must be on screen, not at ${now.start}px`);
    assert(now.document <= width, `${width}: ROM files overflow to ${now.document}px`);
    if (process.env.PLAYER_LAYOUT_SCREENSHOTS) {
      const {data} = await call('Page.captureScreenshot');
      await writeFile(path.join(process.env.PLAYER_LAYOUT_SCREENSHOTS, `roms-${width}.png`), Buffer.from(data, 'base64'));
    }
    await hand();
    assert.equal((await state()).status, '', 'Opening the program again is not a mistake');
    await press('boot');
    now = await until(value => value.status, 'Start without a ROM must say what is missing');
    assert.match(now.status, /^Still needed: Kickstart/); assert(!now.shown.includes('error-help')); assert.equal(now.boots, 0);

    // Closing the section goes back to the screen and its own button.
    await evaluate("document.querySelector('emu198x-player').shadowRoot.querySelector('#firmware-settings summary').click()");
    now = await until(value => value.shown.includes('screen'), 'Closing ROM files must bring the screen back');
    for (const id of ['choose-media', 'variant', 'save-settings']) assert(now.shown.includes(id), `${id} must return`);
    await press('begin');
    await until(value => value.shown.includes('kickstart'), 'The button on the screen must ask again');

    // A refused ROM is an error, beside Start, with the choosers still there.
    await evaluate(`(() => {
      const files = new DataTransfer(); files.items.add(new File([new Uint8Array(8)], 'kick.rom'));
      document.querySelector('emu198x-player').shadowRoot.getElementById('kickstart').files = files.files; window.refuse = true;
    })()`);
    await press('boot');
    now = await until(value => value.status.includes('Not a Kickstart ROM.'), 'A refused ROM must be reported');
    assert(now.shown.includes('kickstart') && now.shown.includes('error-help') && !now.shown.includes('screen'));
    assert(now.said >= now.start, 'The error belongs after Start');
    await evaluate('window.refuse = false');
    await press('boot');
    now = await until(value => value.status === 'Running', 'The right ROM must start the program');
    for (const id of ['screen', 'choose-media', 'fullscreen', 'sound', 'variant', 'save-settings']) assert(now.shown.includes(id), `${id} must return once running`);
    assert(!now.shown.includes('kickstart')); assert.equal(now.focus, 'screen');
    receipts.push({width, model, romFiles: 'passed'});
  }
  // A program asks only for the ROM of a drive that can read it. Each model has
  // its own names for them, and a visitor choosing their own files sees them all.
  for (const [model, kernal, drives, files] of [
    ['c64', 'kernal', ['drive'], {'game.prg': [], 'game.d64': ['drive'], 'game.g64': ['drive']}],
    ['c64-ntsc', 'commodore-c64-kernal-rom', ['commodore-1541-dos-rom', 'commodore-1581-dos-rom'],
      {'game.prg': [], 'game.d64': ['commodore-1541-dos-rom'], 'game.d81': ['commodore-1581-dos-rom']}],
  ]) {
    const url = `http://127.0.0.1:${server.address().port}/web-player/check-rom-files.html?model=${model}`;
    await call('Page.navigate', {url});
    let ready = false;
    for (let attempt = 0; attempt < 100 && !ready; attempt++) {
      ready = await evaluate(`location.href === ${JSON.stringify(url)} && document.readyState === "complete" && Boolean(window.ready)`);
      if (!ready) await delay(20);
    }
    assert(ready, 'C64 ROM file fixture did not load');
    await evaluate('window.ready');
    const shown = () => evaluate(`(() => {
      const root = document.querySelector('emu198x-player').shadowRoot;
      return ${JSON.stringify([kernal, ...drives])}.filter(id => root.getElementById(id).checkVisibility());
    })()`);
    const click = selector => evaluate(`document.querySelector('emu198x-player').shadowRoot.querySelector('${selector}').click()`);
    await click('#begin');
    for (let attempt = 0; attempt < 100 && !(await shown()).length; attempt++) await delay(20);
    assert.deepEqual(await shown(), [kernal, ...drives], `${model}: with no program chosen, offer every ROM`);
    for (const [name, wanted] of Object.entries(files)) {
      assert.equal(await evaluate(`window.player.loadMedia({name: '${name}', bytes: new Uint8Array(8)}).catch(error => String(error))`), false);
      assert.deepEqual(await shown(), [kernal, ...wanted], `${model}: ROMs asked for with ${name}`);
    }
    // Closing and reopening the section is for changing ROMs: offer them all.
    await evaluate("window.player.loadMedia({name: 'game.prg', bytes: new Uint8Array(8)})");
    await click('#firmware-settings summary');
    for (let attempt = 0; attempt < 100 && (await shown()).length; attempt++) await delay(20);
    await delay(50);
    await click('#firmware-settings summary');
    assert.deepEqual(await shown(), [kernal, ...drives], `${model}: the ROM files section offers every ROM`);
    receipts.push({model, driveRoms: 'passed'});
  }
  // On a touch screen each console gets a pad shaped like its own, just under
  // the screen, with no button off the edge or on top of another.
  const pads = [['nintendo-nes', 'nes', ['B', 'A'], ['Select', 'Start']], ['nintendo-game-boy', 'game-boy', ['B', 'A'], ['Select', 'Start']],
    ['sega-master-system', 'sega', ['1', '2'], ['Pause']], ['sega-mega-drive', 'mega-drive-6', ['A', 'B', 'C', 'X', 'Y', 'Z'], ['Mode', 'Start']],
    ['sega-mega-drive', 'mega-drive', ['A', 'B', 'C'], ['Start'], {padType: 'three'}],
    ['snk-neo-geo', 'neo-geo', ['A', 'B', 'C', 'D'], ['Select', 'Start']], ['atari-2600', 'joystick', ['Fire'], ['Select', 'Reset']]];
  await call('Emulation.setTouchEmulationEnabled', {enabled: true, maxTouchPoints: 5});
  const padLayout = () => evaluate(`(() => {
    const root = document.querySelector('emu198x-player').shadowRoot, pad = root.getElementById('pad');
    const box = element => { const r = element.getBoundingClientRect(); return {left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height}; };
    const buttons = [...pad.querySelectorAll('button')].filter(button => button.checkVisibility());
    return {shape: pad.dataset.pad, shown: pad.checkVisibility(), document: document.documentElement.scrollWidth,
      player: box(document.querySelector('emu198x-player')), screen: box(root.querySelector('.screen-wrap')), pad: box(pad), dpad: box(pad.querySelector('.dpad')),
      faces: [...pad.querySelectorAll('.actions button')].filter(button => button.checkVisibility()).map(button => button.textContent),
      system: [...pad.querySelectorAll('.system-buttons button')].filter(button => button.checkVisibility()).map(button => button.textContent),
      buttons: buttons.map(button => ({label: button.textContent || button.getAttribute('aria-label'), fits: button.scrollWidth <= button.clientWidth, ...box(button)}))};
  })()`);
  // The screen takes its size from the first frame, which moves the pad; measure once it is still.
  const settledPad = async () => {
    let before = '';
    for (let attempt = 0; attempt < 50; attempt++) {
      await evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))');
      const layout = await padLayout(), now = JSON.stringify(layout);
      if (now === before) return layout;
      before = now;
    }
    throw new Error('The pad did not stop moving');
  };
  const openPad = async (family, width, preferences = {}, player = 0) => {
    await call('Emulation.setDeviceMetricsOverride', {width, height: 800, deviceScaleFactor: 1, mobile: true});
    const url = `http://127.0.0.1:${server.address().port}/web-player/check-pad.html?family=${family}&width=${width}${player ? `&player=${player}` : ''}&preferences=${encodeURIComponent(JSON.stringify(preferences))}`;
    await call('Page.navigate', {url});
    let ready = false;
    for (let attempt = 0; attempt < 100 && !ready; attempt++) {
      ready = await evaluate(`location.href === ${JSON.stringify(url)} && document.readyState === "complete" && Boolean(window.ready)`);
      if (!ready) await delay(20);
    }
    assert(ready, `${family}: pad fixture did not load`);
    await evaluate('window.ready');
  };
  // The cross follows one thumb into a diagonal and round to another direction;
  // a second thumb presses a face button meanwhile; each finger lets go of only
  // its own keys.
  await openPad(pads[0][0], 390);
  const touch = (type, points) => call('Input.dispatchTouchEvent', {type, touchPoints: points});
  const inputs = async () => (await evaluate('window.inputs.splice(0)')).sort();
  for (const [family, , faces, , preferences = {}] of pads) {
    await evaluate(`window.mount(${JSON.stringify(family)}, ${JSON.stringify(preferences)})`);
    const {dpad, buttons} = await settledPad(), face = buttons.find(button => button.label === faces[0]);
    const at = (x, y) => ({x: dpad.left + dpad.width * x, y: dpad.top + dpad.height * y});
    const thumb = {x: face.left + face.width / 2, y: face.top + face.height / 2, id: 2};
    await touch('touchStart', [{...at(.85, .15), id: 1}]);
    assert.deepEqual(await inputs(), ['right+', 'up+'], `${family}: the top-right of the cross is a diagonal`);
    await touch('touchMove', [{...at(.15, .5), id: 1}]);
    assert.deepEqual(await inputs(), ['left+', 'right-', 'up-'], `${family}: rolling the thumb left lets go of up and right`);
    await touch('touchStart', [{...at(.15, .5), id: 1}, thumb]);
    const pressed = await inputs();
    assert(pressed.length === 1 && pressed[0].endsWith('+'), `${family}: a second thumb presses one face button, ${pressed}`);
    await touch('touchEnd', [thumb]);
    assert.deepEqual(await inputs(), [pressed[0].replace('+', '-')], `${family}: lifting the second thumb lets go of only its button`);
    await touch('touchEnd', [{...at(.15, .5), id: 1}]);
    assert.deepEqual(await inputs(), ['left-'], `${family}: lifting the first thumb lets go of the direction`);
    receipts.push({family, touch: 'passed'});
  }
  // The fixture's player fills the window less its margins; a site can embed it
  // narrower than that, as code198x.com's 293px Dash column on a 390px phone.
  for (const [family, shape, faces, system, preferences = {}] of pads) for (const [width, player] of [[320, 0], [390, 0], [390, 293], [320, 280]]) {
    await openPad(family, width, preferences, player);
    const layout = await settledPad(), at = player ? `${width}/${player}` : `${width}`;
    assert.equal(layout.shape, shape, `${family}: pad shape`);
    assert(layout.shown, `${family}: the pad shows on a touch screen`);
    assert(layout.document <= width, `${family}/${at}: document overflows to ${layout.document}px`);
    assert(layout.pad.top - layout.screen.bottom < 24, `${family}/${at}: the pad sits under the screen ${JSON.stringify(layout)}`);
    assert.deepEqual(layout.faces, faces, `${family}: face buttons in the pad's order`);
    assert.deepEqual(layout.system, system, `${family}: system buttons`);
    for (const button of layout.buttons) {
      assert(button.left >= layout.player.left && button.right <= layout.player.right, `${family}/${at}: ${button.label} inside the player`);
      assert(button.width >= 32 && button.height >= 32, `${family}/${at}: ${button.label} big enough to touch`);
      assert(button.fits, `${family}/${at}: ${button.label} fits its button`);
    }
    for (const [a, b] of layout.buttons.flatMap((a, i) => layout.buttons.slice(i + 1).map(b => [a, b])))
      assert(a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top, `${family}/${at}: ${a.label} and ${b.label} overlap`);
    if (process.env.PLAYER_LAYOUT_SCREENSHOTS) {
      const {data} = await call('Page.captureScreenshot');
      await writeFile(path.join(process.env.PLAYER_LAYOUT_SCREENSHOTS, `pad-${shape}-${at.replace('/', '-')}.png`), Buffer.from(data, 'base64'));
    }
    // Only the three-button choice holds Mode through the first frame, the pad's power-up.
    const commands = await evaluate('window.commands');
    const powerUp = commands.slice(commands.indexOf('boot') + 1, commands.indexOf('boot') + 4);
    if (preferences.padType === 'three') assert.deepEqual(powerUp, ['mode+', 'step', 'mode-'], `${family}: three-button power-up`);
    else assert(!commands.includes('step'), `${family}: no held Mode at power-up, ${commands}`);
    receipts.push({family, width, player: layout.player.width, pad: shape, layout: 'passed'});
  }
  console.log(JSON.stringify({status: 'PASS', receipts}, null, 2));
} finally {
  socket?.close();
  if (child && child.exitCode === null && child.pid) {
    const exited = new Promise(resolve => child.once('exit', resolve));
    child.kill();
    const timer = setTimeout(() => child.kill('SIGKILL'), 2000);
    await exited; clearTimeout(timer);
  }
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  // Chrome's helper processes can still write to the profile after the
  // browser exits, so deleting it can meet ENOTEMPTY; fs.rm retries that.
  await rm(temporary, {recursive: true, force: true, maxRetries: 5, retryDelay: 200});
}
