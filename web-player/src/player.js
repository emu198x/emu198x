import {extraButtons,playerExtras} from './player-extras.js';
import {writePreferences} from './preferences.js';
import {sessionControls} from './session-controls.js';
import {amigaMouse} from './mouse.js';
import {framePresenter} from './presentation.js';
import {joystickFor,withJoystick} from './joystick.js';
import {gunzip,gunzippedName} from './gzip.js';
export function mountPlayer(root, system, asset, selectVariant) {
const $ = id => root.getElementById(id);
const listeners = new AbortController();
const listen = (target, type, handler) => target.addEventListener(type, handler, {signal:listeners.signal});
let disposed = false, animation;
const variant=system.variants?.find(entry=>entry.id===(system.selectedVariant || system.defaultVariant));
const fleet=system.kind==='fleet' || (variant && variant.id!==system.defaultVariant);
// Only the 48K Spectrums can carry bundled firmware, and only in a build that
// embedded the verified ROM in its wasm; the catalogue says which.
const bundledFirmware=system.kind==='spectrum' && Boolean(variant?.firmware?.some(entry=>entry.bundled));
const cartridge = system.console ?? ['nes','game-boy'].includes(system.kind);
let keymap={};
const slots=fleet ? variant.slots : [];
const slot=()=>slots.find(entry=>entry.id===$('slot').value) || slots[0];
// The tapes and disks this machine can save to. The default C64 has no second drive.
const savable=(variant?.slots || []).filter(entry=>entry.saves && (fleet || entry.id!=='drive-9'));
let warned;
const mouseMachine=system.family==='commodore-amiga' || system.kind==='amiga';
const canvas = $('screen'), presenter = framePresenter(canvas);
let worker, serial = 0, generation = 0, running = false, busy = false, last = 0;
let audioContext, audioNode, gainNode, volume=0.7, persistence, sessionSeed, extras, exampleMedia;
let mounted={};
const pending = new Map(), held = new Map(), steering = new Map();
function status(message, error = false) { $('status').textContent = message; $('status').classList.toggle('error',error); $('error-help').hidden=!error; }
// Disk drive ROMs, by the disks each drive reads. The C64's default model names
// its 1541 ROM `drive`; the other models use the catalogue's names.
const driveRoms={drive:['d64','g64'],'commodore-1541-dos-rom':['d64','g64'],'commodore-1581-dos-rom':['d81']};
// While a machine waits for its ROM files, the choosers stand in for the blank
// screen, and controls that do nothing yet are hidden (see player.css).
function askForRoms(asking) {
  $('setup').classList.toggle('asking',asking);
  root.querySelectorAll('.help:not(#report)').forEach(section=>{section.hidden=asking;});
  // A program handed to the player is already chosen, for this model.
  $('choose-media').classList.toggle('settled',asking && Boolean(exampleMedia));
  root.querySelector('.model-controls').hidden=asking && Boolean(exampleMedia);
  // Nor does it need the ROM of a drive that can't read it.
  for(const [id,disks] of Object.entries(driveRoms)) {
    const input=$(id);
    if(input)input.closest('label').hidden=asking && Boolean(exampleMedia) && !disks.includes(exampleMedia.format);
  }
  $('firmware-settings').open=asking;
}
const asking=()=>$('setup').classList.contains('asking');
const missingRom=()=>[...root.querySelectorAll('#firmware input[required]')].find(input=>!persistence.hasFirmware(input));
function rpc(command,...args) {
  if (!worker) return Promise.reject(new Error('Start a machine first.'));
  const id = ++serial;
  return new Promise((resolve,reject) => {
    const timer = setTimeout(() => { pending.delete(id); reject(new Error('The emulator did not respond. Restart to try again.')); },60000);
    pending.set(id,{resolve,reject,timer}); worker.postMessage({id,command,args});
  });
}
function send(events) {
  if (!worker || !events.length) return;
  const current = generation;
  rpc('input',events).catch(error => { if(current === generation) { pause(); status(String(error),true); } });
}
function release() {
  send([...held.values()].flat().map(([type,name])=>[type,name,false])); held.clear(); steering.clear();
  root.querySelectorAll('#pad button').forEach(button=>button.setAttribute('aria-pressed','false'));
}
const mouse = amigaMouse({canvas,button:$('capture-mouse'),hint:$('mouse-hint'),send,releaseKeys:release,framebufferSize:presenter.size,pixelAspectRatio:presenter.aspect,pictureBox:presenter.pictureBox});
function clearAudio() { audioNode?.port.postMessage('clear'); }
function stop() {
  mouse.setEnabled(false); release(); generation++; running = false; busy = false;
  worker?.terminate(); worker = undefined;
  for (const {reject,timer} of pending.values()) { clearTimeout(timer); reject(new Error('Machine restarted.')); }
  persistence?.stopped(); warned=undefined;
  pending.clear(); clearAudio(); $('pause').disabled = $('step').disabled = true;
}
function pause() {
  mouse.setEnabled(false); release(); running = false; clearAudio();
  $('pause').textContent = 'Resume'; $('step').disabled = !worker;
}
function resume() {
  running = true; last = performance.now(); clearAudio();
  mouse.setEnabled(mouseMachine); $('pause').textContent = 'Pause'; $('step').disabled = true; canvas.focus();
}
async function setupAudio() {
  if (!audioContext) {
    audioContext = new AudioContext(); await audioContext.audioWorklet.addModule(asset('audio.js'));
    if(disposed) { await audioContext.close(); throw new Error('Player closed.'); }
    audioNode = new AudioWorkletNode(audioContext,'emulator-audio',{outputChannelCount:[2]}); gainNode=audioContext.createGain();gainNode.gain.value=volume;audioNode.connect(gainNode);gainNode.connect(audioContext.destination);
  }
  await audioContext.resume();
}
async function readFile(input) {
  const selected = input.files[0];
  if (!selected) { if (input.required) throw new Error(`Choose ${input.dataset.label || 'a cartridge'}.`); return new Uint8Array(); }
  if (selected.size > 32 * 1024 * 1024) throw new Error('Choose an unpacked file smaller than 32 MiB.');
  return new Uint8Array(await selected.arrayBuffer());
}
// A file's types: its own and, when it is packed, the one inside it.
const extension=name=>name.split('.').pop().toLowerCase();
const accepts=(accept,name)=>[name,gunzippedName(name) ?? name].every(part=>accept.split(',').includes(`.${extension(part)}`));
async function mediaFile() {
  if(exampleMedia)return exampleMedia;
  const selected = $('media').files[0];
  if (!selected) { await readFile($('media')); return null; }
  const unpacked=gunzippedName(selected.name), name=unpacked ?? selected.name, format=extension(name);
  const accept=fleet ? slot()?.accept || '' : system.media;
  if (!accepts(accept,selected.name)) throw new Error(`Choose one of these formats: ${accept}.`);
  const bytes=await readFile($('media'));
  return {name,format,slot:fleet ? (slot()?.id==='snapshot' ? format : slot()?.id) : undefined,bytes:unpacked ? await gunzip(bytes) : bytes};
}
async function startMachine(propagateErrors = false) {
  if(disposed || $('start').disabled)return;
  if(typeof WebAssembly==='undefined' || typeof Worker==='undefined'){status('This browser cannot run the emulator. WebAssembly and web workers are required.',true);return;}
  await persistence.ready();
  if(disposed || $('start').disabled)return;
  if(system.family==='atari-800xl' && ![...root.querySelectorAll('#firmware input')].some(input=>persistence.hasFirmware(input)) && !$('media').files.length && !exampleMedia) { askForRoms(true); status('Choose an OS ROM or a cartridge to start.'); return; }
  if(cartridge && !$('media').files.length && !exampleMedia) { $('media').click(); return; }
  const missing=missingRom();
  if(missing) {
    // Asking is the next step, not a fault. Only pressing Start too soon gets a
    // nudge, not a page handing over its program again.
    status(asking() && !propagateErrors ? `Still needed: ${missing.dataset.label}.` : '');
    askForRoms(true); missing.focus(); return;
  }
  stop(); const current = generation;
  $('start').disabled = $('begin').disabled = $('choose-media').disabled = $('boot').disabled = true; status('Starting…');
  try {
    let audioWarning='';
    if ($('sound').checked)try {await setupAudio();}catch {$('sound').checked=false;audioWarning=' Sound is unavailable; the machine is running muted.';}
    const roms = {};
    for (const input of root.querySelectorAll('#firmware input[type=file]')) {
      if (!input.disabled) roms[input.id] = await persistence.readFirmware(input,readFile);
    }
    const media = await mediaFile();
    if (current !== generation) return;
    worker = new Worker(asset('worker.js'),{type:'module'});
    worker.onmessage = ({data}) => {
      const request = pending.get(data.id); if (!request) return;
      pending.delete(data.id); clearTimeout(request.timer);
      data.error ? request.reject(new Error(data.error)) : request.resolve(data.result);
    };
    worker.onerror = event => { if(current === generation) { stop(); status(event.message || 'Emulator failed to load. Please restart.',true); } };
    const bootArgs=[system.kind,roms,media,audioContext?.sampleRate || 48000,fleet ? {family:system.family,id:variant.id,...(bundledFirmware && {bundled:true})} : null];
    const boot=await rpc('boot',...bootArgs);
    sessionSeed=bootArgs; mounted={}; if(media)rememberMedia(media);
    await keepAll();
    await persistence.remember(roms);
    keymap=boot?.keymap || {};
    if (current !== generation) return;
    // A six-button pad held with Mode as it powers up answers as a three-button
    // pad: hold Mode for the first frame, as a player would.
    if (extras.threeButton()) {
      await rpc('input',[['button','mode',true]]); const first=await rpc('step'); await rpc('input',[['button','mode',false]]);
      if (current !== generation) return;
      draw(first);
    }
    showPad();
    $('pause').disabled = false; $('pause').hidden = $('start').hidden = false; $('standby').hidden = true; $('choose-media').hidden = fleet && !slots.length;
    askForRoms(false); $('start').textContent = 'Restart'; resume(); persistence.started(); status('Running'+audioWarning); return true;
  } catch(error) { if(current === generation) { stop(); $('standby').hidden=false; status(String(error),true); } if(propagateErrors)throw error; }
  finally { if(!disposed)$('start').disabled = $('begin').disabled = $('choose-media').disabled = $('boot').disabled = false; }
}
$('setup').onsubmit=event=>{event.preventDefault();startMachine();};
$('begin').onclick=()=>cartridge ? $('media').click() : startMachine();
$('choose-media').onclick=()=>$('media').click();
function draw(result) {
  mouse.setGuestPointer(result.pointer);
  presenter.draw(result);
  if(running && $('sound').checked && audioNode && result.audio.length) audioNode.port.postMessage(result.audio,[result.audio.buffer]);
}
async function tick(now) {
  if(disposed)return;
  animation=requestAnimationFrame(tick);
  if(!running || busy || document.hidden) return;
  const elapsed=now-last; last=now; busy=true; const current=generation;
  try { const result=await rpc('tick',elapsed); if(current===generation)draw(result); }
  catch(error) { if(current===generation) { pause(); status(String(error),true); } }
  finally { if(current===generation)busy=false; }
}
animation=requestAnimationFrame(tick);
$('pause').onclick=()=>{ if(running) { pause(); status('Paused.'); } else { resume(); status('Running.'); } };
$('step').onclick=async()=>{
  if(busy || !worker)return; busy=true; const current=generation;
  try { const result=await rpc('step'); if(current===generation)draw(result); }
  catch(error) { if(current===generation)status(String(error),true); }
  finally { if(current===generation)busy=false; }
};
$('sound').onchange=async()=>{
  const current=generation; clearAudio();
  try { if($('sound').checked) { await setupAudio(); if(worker && current===generation)await rpc('audioRate',audioContext.sampleRate); } }
  catch(error) { $('sound').checked=false; status(String(error),true); }
};
$('media').onchange=async()=>{
  if(!$('media').files.length)return;
  exampleMedia=undefined;
  if(cartridge || (fleet && slot()?.kind==='Cartridge')) { await startMachine(); return; }
  if(!worker) { status(missingRom() ? 'Media ready. Choose your ROM files, then press Start.' : 'Media ready. Press Start.'); return; }
  const current=generation;
  try { const media=await mediaFile(); if(media && current===generation) { await replaceable(mediaSlot(media)); await rpc('load',media.slot || media.format,media.bytes); await rpc('keep',mediaSlot(media)); if(current===generation){rememberMedia(media);persistence.mediaChanged();status('Media loaded.');} } }
  catch(error) { if(current===generation){$('media').value='';status(error.message || String(error),true);} }
};
// A key's input events, once the joystick has had first refusal.
const joystick=joystickFor(system.family);
const controls=code=>withJoystick(code,joystick,$('joystick').checked,machineKeys(code));
function machineKeys(code) {
  if(fleet && cartridge) {
    const family=system.family;
    if(family.startsWith('nintendo-')) {
      const name={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',KeyX:'a',KeyZ:'b',Enter:'start',ShiftRight:'select'}[code];
      return name ? [['button',name]] : [];
    }
    // The Mega Drive pad has three face buttons, A B C, and Start; Mode is
    // the six-button pad's extra button. The Neo Geo has A B C D, Start
    // and Select.
    if(extraButtons[family]) {
      const extra=Object.fromEntries(Object.entries(extraButtons[family]).map(([name,key])=>[key,name]));
      const name={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',KeyX:'a',KeyZ:'b',...extra,Enter:'start',ShiftRight:family==='sega-mega-drive'?'mode':'select'}[code];
      return name ? [['button',name]] : [];
    }
    const directions={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right'};
    if(directions[code])return [['button',directions[code]]];
    if(code==='KeyX' || code==='KeyZ')return [['button',code==='KeyX'?'fire1':'fire2']];
    if(/^Digit[0-9]$/.test(code))return [['key',code.slice(5)]];
    if(code==='Enter')return [['key',family==='sega-game-gear'?'start':family.startsWith('sega-')?'pause':family==='atari-5200'?'start':family==='coleco-colecovision'?'1':'reset']];
    if(code==='ShiftRight')return [['key',family.startsWith('sega-') || family==='atari-5200'?'pause':family==='coleco-colecovision'?'2':'select']];
    if(code==='NumpadMultiply')return [['key','star']];
    if(code==='NumpadDivide')return [['key','hash']];
    return [];
  }
  if(fleet)return (keymap[code] || []).map(name=>['key',name]);
  if(['nes','game-boy'].includes(system.kind)) {
    const name={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',KeyX:'a',KeyZ:'b',Enter:'start',ShiftRight:'select'}[code];
    return name ? [['button',name]] : [];
  }
  if(system.kind==='spectrum') return [['code',code]];
  const shared={Enter:'enter',Space:'space',ArrowDown:'down',ArrowRight:'right',Backspace:'delete',ShiftLeft:'lshift',ShiftRight:'rshift',ControlLeft:'ctrl',ControlRight:'ctrl',Comma:'comma',Period:'period',Slash:'slash',Minus:'minus',Equal:'equals'};
  const name=/^Key[A-Z]$/.test(code)?code.slice(3):/^Digit[0-9]$/.test(code)?code.slice(5):/^F([1-9]|10)$/.test(code)?code.toLowerCase():shared[code];
  const special=system.kind==='c64'
    ? {ArrowUp:['lshift','down'],ArrowLeft:['lshift','right'],F2:['lshift','f1'],F4:['lshift','f3'],F6:['lshift','f5'],F8:['lshift','f7'],Escape:['runstop'],AltLeft:['commodore'],AltRight:['commodore'],Home:['home'],Semicolon:['semicolon'],Quote:['colon'],BracketLeft:['at'],BracketRight:['asterisk'],Backquote:['leftarrow']}
    : {ArrowUp:['up'],ArrowLeft:['left'],Backspace:['backspace'],ControlLeft:['control'],ControlRight:['control'],AltLeft:['lalt'],AltRight:['ralt'],MetaLeft:['lamiga'],MetaRight:['ramiga'],Escape:['escape'],Delete:['delete'],Semicolon:['semicolon'],Quote:['apostrophe'],BracketLeft:['lbracket'],BracketRight:['rbracket'],Backslash:['backslash'],Backquote:['backquote']};
  return (special[code] || (name?[name]:[])).map(name=>['key',name]);
}
function down(id,events) { if(!running || held.has(id) || !events.length)return; held.set(id,events); send(events.map(([type,name])=>[type,name,true])); }
function up(id) {
  const events=held.get(id); if(!events)return; held.delete(id);
  const others=[...held.values()].flat().map(event=>event.join(':'));
  send(events.filter(event=>!others.includes(event.join(':'))).map(([type,name])=>[type,name,false]));
}
canvas.addEventListener('keydown',event=>{
  // Always let Tab leave the screen. Escape remains available to pointer lock.
  if(!running || event.repeat || event.code==='Tab')return;
  const events=controls(extras?.mapKey(event.code) ?? event.code); if(!events.length)return; event.preventDefault(); down(event.code,events);
});
listen(window,'keyup',event=>{ if(held.has(event.code)) { event.preventDefault(); up(event.code); } });
canvas.addEventListener('blur',release);
if(joystick) {
  const show=()=>{ $('joystick-hint').hidden=!$('joystick').checked; };
  $('joystick').checked=joystick.startsOn || Boolean(system.joystick); $('joystick-label').hidden=false; $('joystick-hint').textContent=joystick.hint; show();
  // Let go first, so a key held across the change can't stick down.
  $('joystick').onchange=()=>{ release(); show(); };
}
canvas.addEventListener('contextmenu',event=>event.preventDefault());
listen(window,'blur',()=>{ if(running) { pause(); status('Paused while the player is unfocused.'); } });
listen(document,'visibilitychange',()=>{ if(document.hidden && running)pause(); });
listen(window,'pagehide',stop);
const padKey={up:'ArrowUp',down:'ArrowDown',left:'ArrowLeft',right:'ArrowRight',a:'KeyX',b:'KeyZ',c:'KeyC',d:'KeyV',x:'KeyA',y:'KeyS',z:'KeyD',start:'Enter',select:'ShiftRight'};
// The cross is one control, as on the real pad: where the thumb rests picks one
// direction or a diagonal, and rolling the thumb changes it without lifting.
const dpad=root.querySelector('#pad .dpad');
function directionsAt(event) {
  const box=dpad.getBoundingClientRect();
  const x=(event.clientX-box.left)/box.width-.5, y=(event.clientY-box.top)/box.height-.5;
  if(Math.hypot(x,y)<.12)return [];
  const sector=(Math.round(Math.atan2(y,x)/(Math.PI/4))+8)%8;
  return [['right'],['right','down'],['down'],['down','left'],['left'],['left','up'],['up'],['up','right']][sector];
}
function steer(pointer,directions) {
  const before=steering.get(pointer) ?? [];
  if(before.join()===directions.join())return;
  up(`pad-${pointer}`);
  if(directions.length) { steering.set(pointer,directions); down(`pad-${pointer}`,directions.flatMap(direction=>controls(padKey[direction]))); }
  else steering.delete(pointer);
  const pressed=new Set([...steering.values()].flat());
  for(const button of dpad.querySelectorAll('button'))button.setAttribute('aria-pressed',String(pressed.has(button.dataset.button)));
}
dpad.onpointerdown=event=>{ if(!running)return; event.preventDefault(); dpad.setPointerCapture(event.pointerId); steer(event.pointerId,directionsAt(event)); };
dpad.onpointermove=event=>{ if(steering.has(event.pointerId) || dpad.hasPointerCapture(event.pointerId))steer(event.pointerId,directionsAt(event)); };
dpad.onpointerup=dpad.onpointercancel=dpad.onlostpointercapture=event=>steer(event.pointerId,[]);
for(const button of root.querySelectorAll('#pad button')) {
  button.setAttribute('aria-pressed','false');
  button.onkeydown=event=>{ if(['Space','Enter'].includes(event.code)) { event.preventDefault(); down(`pad-key-${button.dataset.button}`,controls(padKey[button.dataset.button])); } };
  button.onkeyup=event=>{ if(['Space','Enter'].includes(event.code)) { event.preventDefault(); up(`pad-key-${button.dataset.button}`); } };
  button.onblur=()=>up(`pad-key-${button.dataset.button}`);
  if(button.closest('.dpad'))continue;
  button.onpointerdown=event=>{ if(!running)return; event.preventDefault(); button.setPointerCapture(event.pointerId); down(`pad-${event.pointerId}`,controls(padKey[button.dataset.button])); button.setAttribute('aria-pressed','true'); };
  button.onpointerup=button.onpointercancel=button.onlostpointercapture=event=>{ up(`pad-${event.pointerId}`); button.setAttribute('aria-pressed','false'); };
}
// Which controller the on-screen pad copies. Everything else gets the NES pad's plain layout.
const padShapes={'nintendo-nes':'nes','nintendo-game-boy':'game-boy','sega-mega-drive':'mega-drive-6','snk-neo-geo':'neo-geo','sega-master-system':'sega','sega-game-gear':'sega','sega-sg-1000':'sega','atari-2600':'joystick','atari-5200':'joystick','atari-7800':'joystick','coleco-colecovision':'joystick'};
const commodoreTape='Type LOAD or SAVE. When the screen asks for PLAY, or RECORD & PLAY, choose Play tape. Insert a blank tape under Save & resume before saving.';
function firmwareInput(id,label,optional=false) {
  const wrapper=document.createElement('label'); wrapper.textContent=label;
  const input=document.createElement('input'); input.type='file'; input.id=id; input.accept='.rom,.bin'; input.required=!optional; input.dataset.label=label;
  wrapper.append(input); $('firmware').append(wrapper); return input;
}
$('model').textContent=fleet ? variant.name : system.model; $('help').textContent=fleet && system.family==='sinclair-zx-spectrum' ? 'Click the screen to type. Shift is CAPS SHIFT; Control or Alt is SYMBOL SHIFT. For tapes, type the guest LOAD command, then choose Play tape below.' : system.help;
canvas.setAttribute('aria-label',`${system.name} screen. ${system.help}`);
const sizes = {'game-boy':[160,144],nes:[256,240],spectrum:[352,296],c64:[416,312],amiga:[768,576]};
[canvas.width,canvas.height]=sizes[system.kind] || [640,480];
$('media').accept=fleet ? slot()?.accept || '' : system.media; $('media').required=cartridge;
$('pad').hidden=!cartridge; $('pad').dataset.pad=padShapes[system.family] ?? (system.kind==='game-boy'?'game-boy':'nes'); $('firmware-settings').hidden=bundledFirmware || (fleet ? !variant.firmware.length : cartridge);
$('choose-media').hidden=cartridge || (fleet && !slots.length);
$('begin').textContent=cartridge ? 'Choose a cartridge' : (fleet && !variant.firmware.length) || bundledFirmware ? 'Start' : 'Choose ROM files';
$('choose-media').textContent=cartridge ? 'Change cartridge' : system.kind==='amiga' ? 'Choose disk' : 'Choose program or disk';
$('file-hint').textContent=cartridge ? `${system.media} · stays on your device` : bundledFirmware ? 'The 48K ROM is included with this player.' : 'This computer needs your own ROM files to start.';
// Amstrad's permission asks for this acknowledgement wherever the ROM is used.
if(bundledFirmware) { $('firmware-credit').textContent='This player includes the ZX Spectrum 48K ROM. Amstrad have kindly given their permission for the redistribution of their copyrighted material but retain that copyright.'; $('firmware-credit').hidden=false; }
if(system.externalSource){$('begin').hidden=true;$('file-hint').textContent='Use Assemble & run in the source editor to start or update your program.';}
$('licence').href=asset('LICENSE.txt');
  if(!fleet && system.kind==='spectrum' && !bundledFirmware)firmwareInput('rom','48K ROM (16 KiB)');
  if(!fleet && system.kind==='c64') {
    firmwareInput('kernal','KERNAL ROM'); firmwareInput('basic','BASIC ROM'); firmwareInput('chargen','Character ROM'); firmwareInput('drive','1541 drive ROM (optional, for disks)',true);
    $('firmware-note').append('No C64 ROMs? ');
    const link=document.createElement('a'); link.href='https://github.com/MEGA65/open-roms'; link.target='_blank'; link.rel='noopener'; link.textContent='MEGA65 Open ROMs'; $('firmware-note').append(link,' are a free replacement, written from scratch. They are unfinished: many machine-code programs run, but most BASIC programs need the original ROMs.');
  }
  if(!fleet && system.kind==='amiga') {
    firmwareInput('kickstart','Kickstart ROM, or AROS main ROM'); firmwareInput('extended','AROS extended ROM (only with AROS)',true); $('capture-mouse').hidden=false; $('mouse-hint').hidden=false;
    $('firmware-note').append('No Kickstart? ');
    const link=document.createElement('a'); link.href='https://aros.sourceforge.io/nightly1.html'; link.target='_blank'; link.rel='noopener'; link.textContent='AROS'; $('firmware-note').append(link,' is a free replacement, written from scratch. Choose its main and extended ROM files, both from the same download. Some software needs the original Kickstart.');
  }

// Closing the section goes back to the screen, with its own button to return.
listen($('firmware-settings'),'toggle',()=>{if(asking() && !$('firmware-settings').open){askForRoms(false);status('');}});

if(system.variants?.length>1) {
  $('variant-label').hidden=false;
  for(const entry of system.variants) { const option=document.createElement('option'); option.value=entry.id; option.textContent=entry.name; $('variant').append(option); }
  $('variant').value=variant.id;
  $('variant').onchange=()=>{writePreferences(system.id,{variant:$('variant').value});selectVariant?.($('variant').value);};
}
if(fleet) {
  if(system.family==='nintendo-game-boy')$('help').textContent='Arrow keys move; X is A, Z is B, Enter is Start and right Shift is Select. These models start after the boot-ROM sequence. Super Game Boy models emulate the handheld core; SNES borders and host features are not included.';
  if(['sinclair-zx80','sinclair-zx81'].includes(system.family))$('help').append(' Display generation is currently simplified; some software will differ from real hardware.');
  const tape=slots.find(entry=>entry.kind==='Tape');
  if(tape && ['acorn-bbc-micro','acorn-electron','commodore-c64','commodore-vic-20','dragon','tandy-coco','sinclair-zx-spectrum','sinclair-zx80','sinclair-zx81'].includes(system.family)) {
    $('tape-controls').hidden=false;
    for(const [id,playing] of [['tape-play',true],['tape-stop',false]])$(id).onclick=async()=>{try {await rpc('transport',tape.id,playing);status(playing?'Tape playing.':'Tape stopped.');}catch(error){status(String(error),true);}};
  }
  if(tape && ['commodore-c64','commodore-vic-20'].includes(system.family))$('tape-controls').querySelector('p').textContent=commodoreTape;
  if(!bundledFirmware)for(const firmware of variant.firmware){const input=firmwareInput(firmware.id,firmware.display_name+(firmware.optional && !firmware.display_name.includes('optional')?' (optional)':''),firmware.optional);if(firmware.accept)input.accept=firmware.accept;}
  for(const entry of slots) { const option=document.createElement('option'); option.value=entry.id; option.textContent=entry.display_name; $('slot').append(option); }
  $('slot-label').hidden=slots.length<2;
  $('slot').onchange=()=>{ exampleMedia=undefined; $('media').value=''; $('media').accept=slot()?.accept || ''; persistence?.mediaChanged(); status('Choose media for this slot.'); };
  $('choose-media').textContent=cartridge?'Change cartridge':'Choose media';
  if(mouseMachine) { $('capture-mouse').hidden=false; $('mouse-hint').hidden=false; }
  if(extraButtons[system.family]) {
    // Face buttons read A B C (D) from the left, as on the real pads.
    const actions=root.querySelector('#pad .actions'), faces=['a','b',...Object.keys(extraButtons[system.family])];
    for(const name of faces){const button=actions.querySelector(`[data-button=${name}]`);button.hidden=false;actions.append(button);}
    for(const button of root.querySelectorAll('#pad .system-buttons button'))button.textContent=button.dataset.button==='start'?'Start':system.family==='sega-mega-drive'?'Mode':'Select';
  }
  else if(cartridge && !system.family.startsWith('nintendo-')) {
    // Button 1 is on the left of these pads, where Nintendo puts B.
    const actions=root.querySelector('#pad .actions'); actions.prepend(actions.querySelector('[data-button=a]'));
    for(const button of root.querySelectorAll('#pad .actions button'))button.textContent=button.dataset.button==='a'?'1':'2';
    // The 2600's joystick has one button.
    if(system.family==='atari-2600') { root.querySelector('#pad [data-button=a]').textContent='Fire'; root.querySelector('#pad [data-button=b]').hidden=true; }
    for(const button of root.querySelectorAll('#pad .system-buttons button'))button.textContent=button.dataset.button==='start'?(system.family.startsWith('sega-')?'Start / Pause':'Start / Reset'):'Select / Pause';
  }
}

// Every machine's ROM choosers exist by now.
const machineWord=cartridge ? 'console' : 'computer';
$('firmware-intro').textContent=root.querySelector('#firmware input[required]')
  ? `This ${machineWord} needs ROM files to start. We don’t supply them, so choose your own. They stay on your device.`
  : `This ${machineWord} can use your own ROM files. They stay on your device.`;

if(!fleet && system.kind==='c64') {
  $('tape-controls').hidden=false; $('tape-controls').querySelector('p').textContent=commodoreTape;
  for(const [id,playing] of [['tape-play',true],['tape-stop',false]])$(id).onclick=async()=>{try {await rpc('transport','tape-1',playing);status(playing?'Tape playing.':'Tape stopped.');}catch(error){status(String(error),true);}};
}
// The 48K types LOAD "" itself. Stopping the tape is for changing a loader
// before the rest arrives: MERGE "", stop at 0 OK, add a POKE, RUN, play.
if(!fleet && system.kind==='spectrum') {
  $('tape-controls').hidden=false;
  $('tape-controls').querySelector('p').textContent='The tape loads by itself. To change its program first: stop and rewind the tape, press BREAK, type NEW, then MERGE "" and play the tape.';
  for(const [id,playing] of [['tape-play',true],['tape-stop',false]])$(id).onclick=async()=>{try {await rpc('transport','tape-1',playing);status(playing?'Tape playing.':'Tape stopped.');}catch(error){status(String(error),true);}};
  // Rewind is the 48K's only: the fleet machines have no rewind yet (#1796).
  $('tape-rewind').hidden=false;
  $('tape-rewind').onclick=async()=>{try {await rpc('rewind','tape-1');status('Tape rewound to the start.');}catch(error){status(String(error),true);}};
  // Block search, by the gaps between blocks (#1796).
  for(const [id,direction] of [['tape-previous','previous'],['tape-next','next']]) {
    $(id).hidden=false;
    $(id).onclick=async()=>{try {const {moved,block,blocks}=await rpc('seek','tape-1',direction);status(moved?`Tape at block ${block+1} of ${blocks}.`:direction==='next'?'No block after this one.':'Already at the first block.');}catch(error){status(String(error),true);}};
  }
}

function mediaSlot(media) {
 return media.slot || (['tap','tzx'].includes(media.format)?'tape-1':system.kind==='amiga'?'floppy-0':system.kind==='c64'?(media.format==='prg'?'program':'drive-8'):'cartridge');
}
function rememberMedia(media) {
 const id=mediaSlot(media);
 mounted[id]={slot:id,name:media.name || `disk.${media.format}`,format:media.format};
}
// The chosen media slot goes first, for a machine with two drives.
const savableSlots=kind=>savable.filter(entry=>entry.kind===kind).sort((a,b)=>(b.id===slot()?.id)-(a.id===slot()?.id));
function mediaExport() {
 const entry=savableSlots('Disk').find(entry=>entry.saves.exports.includes(mounted[entry.id]?.format));
 return entry?mounted[entry.id]:null;
}
const saving={
 tape:()=>savableSlots('Tape')[0],
 blankDisk:()=>savableSlots('Disk').find(entry=>entry.saves.blank),
 async insertBlank(entry) {
  const medium=entry.kind.toLowerCase();
  await replaceable(entry.id); await rpc('blank',entry.id,medium);
  mounted[entry.id]={slot:entry.id,name:`blank.${entry.saves.blank}`,format:entry.saves.blank,blank:true}; persistence.mediaChanged();
 },
 exported(){warned=undefined;},
};
// What is in each slot now is where the visitor's own changes start from.
async function keepAll() { for(const entry of savable)await rpc('keep',entry.id); }
// Replacing a tape or disk with unexported work on it takes a second press.
async function replaceable(id) {
 const entry=savable.find(entry=>entry.id===id);
 if(!entry || (entry.kind==='Tape' && !entry.saves.blank))return;
 if(warned===id || !await rpc('unexported',id)) { warned=undefined; return; }
 warned=id;
 throw new Error(`You haven’t exported what is saved on this ${entry.kind.toLowerCase()}. Export it first, or do that again to replace it.`);
}
async function capture() {
 if(!worker || !sessionSeed)throw new Error('Start a machine before saving.');
 pause();const current=generation;
 const state=await rpc('save');
 if(disposed || current!==generation)throw new Error('The machine changed before it could be saved.');
 return {system:system.id,variant:variant?.id || system.model,date:new Date().toISOString(),boot:sessionSeed,state,mounted};
}
async function restore(save) {
 const model=variant?.id || system.model;
 if(save.system!==system.id || save.variant!==model || !Array.isArray(save.boot) || save.boot[0]!==system.kind || (fleet ? save.boot[4]?.family!==system.family || save.boot[4]?.id!==model : Boolean(save.boot[4])))throw new Error('This save is for another system or model.');
 pause();const current=generation;
 const candidate=new Worker(asset('worker.js'),{type:'module'});
 let candidateSerial=0, timer;
 const ask=(command,...args)=>new Promise((resolve,reject)=>{
  const id=++candidateSerial;
  timer=setTimeout(()=>reject(new Error('The saved machine did not respond.')),60000);
  candidate.onmessage=({data})=>{if(data.id!==id)return;clearTimeout(timer);data.error?reject(new Error(data.error)):resolve(data.result);};
  candidate.onerror=event=>{clearTimeout(timer);reject(new Error(event.message || 'Saved machine failed to load.'));};
  candidate.postMessage({id,command,args});
 });
 let installed=false;
 try {
  const bootArgs=[...save.boot];bootArgs[3]=audioContext?.sampleRate || 48000;
  const boot=await ask('boot',...bootArgs);await ask('restore',save.state);
  const frame=await ask('step');
  if(disposed || current!==generation)throw new Error('The selected machine changed while restoring.');
  stop();worker=candidate;installed=true;serial=Math.max(serial,candidateSerial);
  worker.onmessage=({data})=>{const request=pending.get(data.id);if(!request)return;pending.delete(data.id);clearTimeout(request.timer);data.error?request.reject(new Error(data.error)):request.resolve(data.result);};
  const restoredGeneration=generation;
  worker.onerror=event=>{if(restoredGeneration===generation){stop();status(event.message || 'Emulator failed.',true);}};
  sessionSeed=bootArgs;mounted=save.mounted || {};keymap=boot.keymap || {};
  $('pause').hidden=$('start').hidden=false;$('pause').disabled=false;$('standby').hidden=true;$('start').textContent='Restart';
  $('choose-media').hidden=fleet && !slots.length;askForRoms(false);
  await keepAll();
  draw(frame);resume();persistence.started();status('Saved progress restored.');
 }finally{clearTimeout(timer);if(!installed)candidate.terminate();}
}
persistence=sessionControls({root,system,model:variant?.id || system.model,capture,restore,rpc,pause,mediaExport,saving});

async function loadExample(example) {
 const current=generation;
 try {
  const url=new URL(example.url,asset('index.html'));
  if(url.origin!==new URL(asset('index.html')).origin)throw new Error('Examples must come from this site.');
  status('Loading example…');
  const response=await fetch(url);
  if(!response.ok)throw new Error('The example could not be downloaded. Try again or choose a local file.');
  const bytes=new Uint8Array(await response.arrayBuffer());
  if(!bytes.length || bytes.length>32*1024*1024)throw new Error('The example is empty or too large.');
  if(disposed || current!==generation)return;
  await loadMedia({name:decodeURIComponent(url.pathname.split('/').pop()),bytes});
 }catch(error){if(!disposed)status(error.message,true);}
}
// Shared entry point for lesson assemblers and fetched examples. Bytes remain
// on the device; no FileList mutation or knowledge of the player's DOM is needed.
async function loadMedia({name,bytes}) {
 if(disposed)throw new Error('The player was closed.');
 if($('start').disabled)throw new Error('Wait for the current machine to finish starting.');
 if(typeof name!=='string' || !(bytes instanceof Uint8Array) || !bytes.length || bytes.length>32*1024*1024)throw new Error('Supply a named program smaller than 32 MiB.');
 const target=fleet?slots.find(s=>accepts(s.accept,name)):null;
 if(!(fleet?target:accepts(system.media,name)))throw new Error('This program does not match the selected machine.');
 const unpacked=gunzippedName(name);
 if(unpacked) { const current=generation; bytes=await gunzip(bytes); name=unpacked; if(disposed || current!==generation)return false; }
 const format=extension(name);
 if(target)$('slot').value=target.id;
 exampleMedia={name,format,slot:target?(target.id==='snapshot'?format:target.id):undefined,bytes:bytes.slice(),autorun:format==='prg' && system.family==='commodore-c64' && bytes[0]===1 && bytes[1]===8?'run':undefined};
 return Boolean(await startMachine(true));
}
// The Mega Drive's touch pad is the one the console powered up with.
function showPad() {
  if(system.family!=='sega-mega-drive')return;
  const three=extras.threeButton();
  $('pad').dataset.pad=three?'mega-drive':'mega-drive-6';
  for(const name of ['x','y','z','select'])root.querySelector(`#pad [data-button=${name}]`).hidden=three;
}
extras=playerExtras({root,system,model:variant?.id || system.model,asset,pause,release,setDisplay:value=>presenter.setSharp(value!=='smooth'),setScale:value=>presenter.setIntegerScale(value!=='fill'),setVolume:value=>{volume=value;if(gainNode)gainNode.gain.value=value;},loadExample});
showPad();

const destroy = () => {
  disposed=true; extras.destroy(); persistence.destroy(); stop(); mouse.destroy(); presenter.destroy(); listeners.abort(); cancelAnimationFrame(animation);
  audioNode?.disconnect(); audioContext?.close().catch(()=>{});
};
return Object.assign(destroy,{loadMedia,pause:()=>{if(running){pause();status('Paused.');}}});
}
