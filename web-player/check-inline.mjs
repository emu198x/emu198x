// DOM-level host regression, separate from the executable WASM worker check.
// DOM_PACKAGE points to happy-dom's lib/index.js; no browser is launched.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {gzipSync} from 'node:zlib';
import path from 'node:path';
if(!process.env.DOM_PACKAGE || !process.argv[2])throw new Error('Set DOM_PACKAGE to happy-dom/lib/index.js and pass the built player directory.');
const {Window}=await import(pathToFileURL(process.env.DOM_PACKAGE));
const window=new Window({url:'https://example.test/systems/game-boy/'});
Object.assign(globalThis,{window,document:window.document,AbortController:window.AbortController});
let nextFrame=0;const animations=new Set();
globalThis.requestAnimationFrame=()=>{const id=++nextFrame;animations.add(id);return id;};
globalThis.cancelAnimationFrame=id=>animations.delete(id);
const workers=[];
globalThis.Worker=class {
 constructor(url){this.url=url;this.calls=[];workers.push(this);}
 postMessage(message){this.calls.push(message);const replies={boot:{frameMs:16.74},unexported:this.unexported,exportMedia:new Uint8Array(4)};queueMicrotask(()=>this.onmessage?.({data:{id:message.id,result:replies[message.command]}}));}
 terminate(){this.terminated=true;}
};
const dist=path.resolve(process.argv[2]);
const asset=name=>pathToFileURL(path.join(dist,name));
const {mountPlayer}=await import(asset('player.js'));
const catalog=JSON.parse(readFileSync(asset('catalog.json'),'utf8'));
function mount(kind,selectedVariant,joystick=false){
 const host=document.createElement('div');document.body.append(host);const root=host.attachShadow({mode:'open'});
 root.innerHTML=readFileSync(asset('template.html'),'utf8');
 const canvas=root.getElementById('screen');canvas.getContext=()=>({putImageData(){}});
 const cleanup=mountPlayer(root,{...catalog.find(x=>x.kind===kind || x.family===kind),selectedVariant,joystick},asset);
 return {host,root,canvas,cleanup,$:id=>root.getElementById(id)};
}
function file(input,name,bytes=new Uint8Array(64)){Object.defineProperty(input,'files',{configurable:true,value:[new window.File([bytes],name)]});}
const gb=mount('game-boy');
assert.equal(workers.length,0,'Mounting must not download or start emulation');
assert.equal(gb.$('begin').textContent,'Choose a cartridge');assert(gb.$('firmware-settings').hidden);
file(gb.$('media'),'game.gb');await gb.$('media').onchange();
assert.equal(workers.length,1);assert(gb.$('standby').hidden);assert(!gb.$('pause').hidden);
assert.equal(workers[0].calls[0].command,'boot');assert.equal(workers[0].calls[0].args[0],'game-boy');
assert.equal(workers[0].url.href,asset('worker.js').href,'Workers resolve from assets, not the system page');
const nes=mount('nes');assert(!nes.$('standby').hidden,'Instances must have independent controls');
file(gb.$('media'),'next.gb');await gb.$('media').onchange();assert(workers[0].terminated);assert.equal(workers.length,2);
const amiga=mount('amiga');
amiga.$('begin').click();await new Promise(resolve=>setTimeout(resolve,0));assert(amiga.$('firmware-settings').open);assert.equal(workers.length,2,'Missing firmware must not boot');
assert.equal(amiga.root.activeElement.id,'kickstart');
file(amiga.$('kickstart'),'kick.rom');await amiga.$('setup').onsubmit({preventDefault(){}});
// The submit callback schedules boot; wait for its asynchronous file reads.
for(let i=0;i<20 && !amiga.$('standby').hidden;i++)await new Promise(resolve=>setTimeout(resolve,0));
assert(amiga.$('standby').hidden);assert(!amiga.$('firmware-settings').open);
Object.defineProperty(amiga.root,'pointerLockElement',{configurable:true,writable:true,value:null});
Object.defineProperty(document,'pointerLockElement',{configurable:true,writable:true,value:null});
amiga.canvas.requestPointerLock=()=>{amiga.root.pointerLockElement=amiga.canvas;document.pointerLockElement=amiga.host;document.dispatchEvent(new window.Event('pointerlockchange'));};
document.exitPointerLock=()=>{amiga.root.pointerLockElement=null;document.pointerLockElement=null;document.dispatchEvent(new window.Event('pointerlockchange'));};
amiga.$('capture-mouse').click();assert.equal(amiga.$('capture-mouse').getAttribute('aria-pressed'),'true','Shadow-root pointer lock must be recognised');
document.dispatchEvent(new window.KeyboardEvent('keydown',{code:'Escape'}));assert.equal(amiga.root.pointerLockElement,null);
// The worker is sent the disk inside a gzip file, under the disk's own name.
const disk=Uint8Array.from({length:901120},(_,i)=>i>>9), amigaWorker=workers.at(-1);
for(const name of ['Game.adz','Game.adf.gz']) {
 file(amiga.$('media'),name,gzipSync(disk));await amiga.$('media').onchange();
 const load=amigaWorker.calls.findLast(call=>call.command==='load');assert.equal(load.args[0],'adf',name);assert.deepEqual(load.args[1],disk,name);
 amigaWorker.calls.length=0;
}
// A DMS archive goes as it is, for the machine to unpack.
file(amiga.$('media'),'Game.DMS',disk);await amiga.$('media').onchange();
assert.equal(amigaWorker.calls.findLast(call=>call.command==='load').args[0],'dms');
amigaWorker.calls.length=0;
for(const [name,why] of [['Game.adz',/damaged or cut short/],['Game.d64.gz',/Choose one of these formats/]]) {
 file(amiga.$('media'),name);await amiga.$('media').onchange();
 assert.match(amiga.$('status').textContent,why);assert(!amigaWorker.calls.some(call=>call.command==='load'),name);
}
for(const player of [gb,nes,amiga])player.cleanup();
assert(workers.every(worker=>worker.terminated));assert.equal(animations.size,0,'Disconnected players must cancel their animation loops');
// Every declared model must produce its own setup without starting WASM.
for(const system of catalog)for(const variant of system.variants || []) {
 const player=mount(system.family,variant.id);
 assert.equal(player.$('variant').value || variant.id,variant.id);
 assert.equal(player.$('model').textContent,variant.id===system.defaultVariant && system.kind!=='fleet'?system.model:variant.name);
 player.cleanup();player.host.remove();
}
const sms=mount('sega-master-system');
file(sms.$('media'),'game.sms');await sms.$('media').onchange();
const smsWorker=workers.at(-1);
assert.equal(smsWorker.calls[0].args[4].family,'sega-master-system');
sms.canvas.dispatchEvent(new window.KeyboardEvent('keydown',{code:'Enter'}));
assert.deepEqual(smsWorker.calls.at(-1).args[0],[['key','pause',true]]);
sms.cleanup();
// The Mega Drive needs no BIOS (TMSS is not modelled), so a cartridge boots
// at once; its pad is the six-button one, A B C under X Y Z, with Start and Mode.
const md=mount('sega-mega-drive');
assert(md.$('firmware-settings').hidden);assert(!md.root.querySelector('#pad [data-button=c]').hidden);
assert.deepEqual([...md.root.querySelectorAll('#pad .actions button')].filter(button=>!button.hidden).map(button=>button.dataset.button),['a','b','c','x','y','z']);
assert(!md.root.querySelector('#pad [data-button=select]').hidden && !md.$('pad-type-label').hidden);
assert.equal(md.$('media').accept,'.md,.gen,.bin,.smd,.sms');
file(md.$('media'),'game.md');await md.$('media').onchange();
const mdWorker=workers.at(-1);
assert.equal(mdWorker.calls[0].args[4].family,'sega-mega-drive');assert.equal(mdWorker.calls[0].args[4].id,'mega-drive-europe');
for(const [code,button] of [['Enter','start'],['KeyC','c'],['ShiftRight','mode']]) {
 md.canvas.dispatchEvent(new window.KeyboardEvent('keydown',{code}));
 assert.deepEqual(mdWorker.calls.at(-1).args[0],[['button',button,true]]);
}
md.cleanup();
// The Neo Geo takes a ROM set zip whole, then asks for the visitor's BIOS;
// its pad has four face buttons, A B C D.
const neo=mount('snk-neo-geo');
assert.deepEqual([...neo.root.querySelectorAll('#pad .actions button')].filter(button=>!button.hidden).map(button=>button.dataset.button),['a','b','c','d']);
assert.equal(neo.$('media').accept,'.zip,.bin');assert.equal(neo.$('neo-geo-l0').accept,'.lo,.rom,.bin');
const beforeNeo=workers.length;
file(neo.$('media'),'game.zip');await neo.$('media').onchange();
assert(neo.$('firmware-settings').open,'The Neo Geo must request its BIOS after cartridge selection');assert.equal(workers.length,beforeNeo,'Missing BIOS must not boot');
file(neo.$('neo-geo-aes-bios'),'neo-epo.bin');await neo.$('setup').onsubmit({preventDefault(){}});
for(let i=0;i<20 && neo.$('standby').hidden===false;i++)await new Promise(resolve=>setTimeout(resolve,0));
const neoWorker=workers.at(-1);
assert.equal(neoWorker.calls[0].args[4].family,'snk-neo-geo');assert.equal(neoWorker.calls[0].args[2].slot,'cartridge-1');
for(const [code,button] of [['KeyV','d'],['Enter','start'],['ShiftRight','select']]) {
 neo.canvas.dispatchEvent(new window.KeyboardEvent('keydown',{code}));
 assert.deepEqual(neoWorker.calls.at(-1).args[0],[['button',button,true]]);
}
neo.cleanup();
// The arrow keys and Space work a joystick in port 2. The Amiga keeps typing
// with them; the C64 hands them over, and only when the switch is on.
const stick=async(id,variant,joystick)=>{
 const player=mount(id,variant,joystick);const $=player.$;const before=workers.length;
 for(const input of player.root.querySelectorAll('#firmware input'))if(input.required)file(input,'system.rom');
 await $('setup').onsubmit({preventDefault(){}});for(let i=0;i<20 && workers.length===before;i++)await new Promise(resolve=>setTimeout(resolve,0));
 for(let i=0;i<20 && !$('standby').hidden;i++)await new Promise(resolve=>setTimeout(resolve,0));
 const worker=workers.at(-1);
 const press=code=>{const calls=worker.calls.length;player.canvas.dispatchEvent(new window.KeyboardEvent('keydown',{code}));const sent=worker.calls.slice(calls).flatMap(call=>call.command==='input'?call.args[0]:[]);window.dispatchEvent(new window.KeyboardEvent('keyup',{code}));return sent;};
 return {player,$,press,worker};
};
for(const variant of [undefined,'a1200']) {
 const amiga=await stick('commodore-amiga',variant);
 assert(amiga.$('joystick').checked && !amiga.$('joystick-label').hidden && !amiga.$('joystick-hint').hidden);
 assert.deepEqual(amiga.press('Space').filter(([type])=>type==='joystick'),[['joystick','fire',true]]);
 if(!variant)assert.deepEqual(amiga.press('ArrowUp'),[['joystick','up',true],['key','up',true]]);
 amiga.$('joystick').checked=false;amiga.$('joystick').onchange();
 assert(amiga.press('Space').every(([type])=>type==='key'));assert(amiga.$('joystick-hint').hidden);
 amiga.player.cleanup();
}
const c64=await stick('commodore-c64');
assert(!c64.$('joystick').checked && !c64.$('joystick-label').hidden);
assert.deepEqual(c64.press('Space'),[['key','space',true]]);
c64.$('joystick').checked=true;c64.$('joystick').onchange();
assert.deepEqual(c64.press('Space'),[['joystick','fire',true]]);assert.deepEqual(c64.press('KeyA'),[['key','A',true]]);
// A key held across the switch is let go as what it was pressed as.
c64.player.canvas.dispatchEvent(new window.KeyboardEvent('keydown',{code:'ArrowLeft'}));
c64.$('joystick').checked=false;c64.$('joystick').onchange();
assert.deepEqual(c64.worker.calls.at(-1).args[0],[['joystick','left',false]]);
c64.player.cleanup();
const game=await stick('commodore-c64',undefined,true);
assert(game.$('joystick').checked);assert.deepEqual(game.press('ArrowLeft'),[['joystick','left',true]]);game.player.cleanup();
// Each machine offers what it can save to: a blank tape or disk where one is
// needed first, and an export. Work not yet exported is replaced only on a
// second press.
const settle=async done=>{for(let i=0;i<50 && !done();i++)await new Promise(resolve=>setTimeout(resolve,0));assert(done());};
for(const [id,variant,shown] of [
 ['commodore-c64',undefined,['blank-tape','export-tape','blank-disk']],['commodore-vic-20',undefined,['blank-tape','export-tape','blank-disk']],
 ['msx',undefined,['blank-tape','export-tape']],['msx2','sony-hb-f1xd',['blank-tape','export-tape','blank-disk']],
 ['acorn-bbc-micro',undefined,['export-tape']],['acorn-bbc-micro','acorn-bbc-micro-b-plus',['export-tape','blank-disk']],
 ['sinclair-zx-spectrum',undefined,['export-tape']],['commodore-amiga',undefined,[]],
]) {
 const saver=await stick(id,variant);
 const visible=()=>['blank-tape','export-tape','blank-disk','export-media'].filter(button=>!saver.$('saving').hidden && !saver.$(button).hidden);
 assert.deepEqual(visible(),shown,`${id} ${variant || ''}`);
 for(const medium of ['tape','disk'])if(shown.includes(`blank-${medium}`)) {
  const blanks=()=>saver.worker.calls.filter(call=>call.command==='blank' && call.args[1]===medium).length;
  saver.$(`blank-${medium}`).click();await settle(()=>saver.$('save-status').textContent.startsWith(`Blank ${medium} inserted`));assert.equal(blanks(),1);
  saver.worker.unexported=true;
  saver.$(`blank-${medium}`).click();await settle(()=>saver.$('save-status').textContent.includes('haven’t exported'));assert.equal(blanks(),1,'Unexported work must not be replaced at once');
  saver.$(`blank-${medium}`).click();await settle(()=>blanks()===2);await settle(()=>saver.$('save-status').textContent.startsWith(`Blank ${medium} inserted`));
  saver.worker.unexported=false;
 }
 if(shown.includes('blank-disk'))assert(visible().includes('export-media'),`${id}: a blank disk can be exported`);
 saver.player.cleanup();
}
for(const [id,variant,slot,accept] of [['msx',undefined,'tape-1','.cas'],['msx2','sony-hb-f1xd','disk-1','.dsk'],['commodore-vic-20',undefined,'tape-1','.tap'],['commodore-vic-20',undefined,'drive-8','.d64'],['acorn-bbc-micro','acorn-bbc-micro-b-plus','drive-0','.ssd,.dsd']]) {
 const player=mount(id,variant);player.$('slot').value=slot;player.$('slot').onchange();assert.equal(player.$('media').accept,accept,`${id} ${slot}`);player.cleanup();
}
const spectrum=mount('sinclair-zx-spectrum');assert(spectrum.$('joystick-label').hidden);spectrum.cleanup();
const coleco=mount('coleco-colecovision');
file(coleco.$('media'),'game.col');await coleco.$('media').onchange();
assert(coleco.$('firmware-settings').open,'BIOS consoles must request firmware after cartridge selection');coleco.cleanup();
const atom=mount('acorn-atom');
assert(!atom.$('slot-label').hidden);atom.$('slot').value='program-1';atom.$('slot').onchange();assert.equal(atom.$('media').accept,'.atm');atom.cleanup();
// Exercise the actual custom-element loader too: it should fetch only its
// small presentation assets and tear down when an Astro page removes it.
Object.assign(globalThis,{HTMLElement:window.HTMLElement,customElements:window.customElements});
const fetched=[];
globalThis.fetch=async url=>{fetched.push(String(url));return new Response(readFileSync(url));};
await import(asset('embed.js'));
const element=document.createElement('emu198x-player');element.setAttribute('system','nintendo-game-boy');document.body.append(element);
for(let i=0;i<20 && !element.shadowRoot?.getElementById('screen');i++)await new Promise(resolve=>setTimeout(resolve,0));
assert(element.shadowRoot?.getElementById('screen'),'Custom element should mount its inline screen');
assert.equal(fetched.length,4);assert(fetched.every(url=>!url.includes('.wasm')));
const selector=element.shadowRoot.getElementById('variant');selector.value='mgb';selector.onchange();
assert.equal(element.shadowRoot.getElementById('variant').value,'mgb','Changing model remounts the matching setup');
assert.equal(animations.size,1,'Changing model disposes the previous animation loop');
element.remove();assert.equal(animations.size,0);
console.log('Inline host: lazy start, cartridge autostart/replacement, instance isolation, firmware disclosure, shadow-root mouse capture and disposal passed.');
window.happyDOM.abort();
