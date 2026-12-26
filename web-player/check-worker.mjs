// Executes the shipped worker and WASM under Node. Only the Web Worker transport
// and file:// fetch are adapted; boot, media, input and frames use shipped code.
import {Worker} from 'node:worker_threads';
import {readFileSync} from 'node:fs';
import {pathToFileURL,fileURLToPath} from 'node:url';
import path from 'node:path';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {BUNDLED_48K_MODELS} from './catalogue.mjs';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const dist=path.resolve(process.argv[2] || '/private/tmp/198x/browser-player');
const read=file=>new Uint8Array(readFileSync(file));
const fixture=name=>read(path.join(root,'test-data/synthetic-cartridges',name));
const bootstrap=`
const {parentPort,workerData}=require('node:worker_threads');
const {readFile}=require('node:fs/promises');
global.self=global;
global.postMessage=(data,transfer)=>parentPort.postMessage(data,transfer);
const fetchOriginal=global.fetch;
global.fetch=async(input,...args)=>{
 const url=new URL(input);
 return url.protocol==='file:' ? new Response(await readFile(url),{headers:{'Content-Type':'application/wasm'}}) : fetchOriginal(input,...args);
};
import(workerData).then(()=>parentPort.on('message',data=>self.onmessage({data})));
`;
// A self-starting Spectrum tape holding `10 PRINT 7`: header block, then data.
function printSevenTape() {
 const block=(flag,payload)=>{const bytes=[payload.length+2&255,payload.length+2>>8,flag,...payload];bytes.push(payload.reduce((sum,byte)=>sum^byte,flag));return bytes;};
 const program=[0x00,0x0a,0x09,0x00,0xf5,0x37,0x0e,0x00,0x00,0x07,0x00,0x00,0x0d];
 const header=[0x00,...[...'probe     '].map(c=>c.charCodeAt(0)),program.length,0,10,0,program.length,0];
 return new Uint8Array([...block(0x00,header),...block(0xff,program)]);
}
// What a Spectrum shows once its ROM has started: how much of the screen is ink.
// With no firmware sent, only an included ROM can put the copyright line there.
async function startupInk(variant) {
 const worker=new Worker(bootstrap,{eval:true,workerData:pathToFileURL(path.join(dist,'worker.js')).href});
 let waiting; worker.on('error',error=>waiting?.reject(error));
 worker.on('message',({result,error})=>error?waiting.reject(new Error(error)):waiting.resolve(result));
 const rpc=(command,...args)=>new Promise((resolve,reject)=>{waiting={resolve,reject};worker.postMessage({id:1,command,args});});
 try {
  await rpc('boot','spectrum',{},null,48000,variant);
  let frame;for(let i=0;i<200;i++)frame=await rpc('step');
  let ink=0;for(let i=0;i<frame.pixels.length;i+=4)if(frame.pixels[i]+frame.pixels[i+1]+frame.pixels[i+2]<96)ink++;
  return ink;
 } finally {await worker.terminate();}
}
async function check(kind,roms,media) {
 const worker=new Worker(bootstrap,{eval:true,workerData:pathToFileURL(path.join(dist,'worker.js')).href});
 let serial=0; const pending=new Map();
 worker.on('message',({id,result,error})=>{const task=pending.get(id);if(!task)return;pending.delete(id);clearTimeout(task.timer);error?task.reject(new Error(error)):task.resolve(result);});
 const rpc=(command,...args)=>new Promise((resolve,reject)=>{const id=++serial;const timer=setTimeout(()=>reject(new Error(`${kind} ${command} timed out`)),30000);pending.set(id,{resolve,reject,timer});worker.postMessage({id,command,args});});
 try {
  const boot=await rpc('boot',kind,roms,media,48000);assert(boot.frameMs>10 && boot.frameMs<30);
  let frame;
  for(let i=0;i<60;i++)frame=await rpc('step');
  assert.equal(frame.pixels.length,frame.width*frame.height*4);assert(frame.width>0);assert(frame.audio.length>0);assert.equal(frame.audio.length%2,0);
  assert([...frame.audio].every(Number.isFinite));
  assert(Number.isFinite(frame.pixelAspectRatio) && frame.pixelAspectRatio>0, `${kind} runtime pixel aspect`);
  const event=kind==='spectrum'?['code','KeyA']:['nes','game-boy'].includes(kind)?['button','a']:['key','A'];
  await rpc('input',[[...event,true]]);await rpc('step');await rpc('input',[[...event,false]]);
  const saved=await rpc('save');assert(saved.length>0);
  // Spectrum snapshots omit transient ULA border latches, as in check-fleet:
  // compare after their documented one-cell reseed has rendered a full frame.
  let future=await rpc('step');if(kind==='spectrum')future=await rpc('step');
  await rpc('restore',saved);let replay=await rpc('step');if(kind==='spectrum')replay=await rpc('step');
  assert.deepEqual(replay.pixels,future.pixels,`${kind} save/restore`);
  await assert.rejects(rpc('unknown'),/Unknown player command/);
  // Choosing a tape on a machine that has been used must still load it (#1569):
  // typing a line clears the copyright banner the autoload used to wait for.
  if(kind==='spectrum') {
   for(let i=0;i<200;i++)await rpc('step');
   for(const code of ['Enter']){await rpc('input',[['code',code,true]]);for(let i=0;i<3;i++)await rpc('step');await rpc('input',[['code',code,false]]);for(let i=0;i<20;i++)await rpc('step');}
   for(const code of ['KeyP','Digit1','Enter']){await rpc('input',[['code',code,true]]);for(let i=0;i<3;i++)await rpc('step');await rpc('input',[['code',code,false]]);for(let i=0;i<3;i++)await rpc('step');}
   for(let i=0;i<20;i++)await rpc('step');
   await rpc('load','tap',printSevenTape());
   for(let i=0;i<10;i++)await rpc('step');
   // STOP and PLAY reach the 48K's deck (#1794); another slot is refused.
   await rpc('transport','tape-1',false);for(let i=0;i<5;i++)await rpc('step');
   await rpc('transport','tape-1',true);await rpc('step');
   await assert.rejects(rpc('transport','drive-1',true),/drive-1/);
   // REWIND reaches the 48K too (#1796).
   await rpc('rewind','tape-1');await rpc('step');
   await assert.rejects(rpc('rewind','drive-1'),/drive-1/);
   // Block search on the two-block tape: on to the second and no further.
   assert.deepEqual(await rpc('seek','tape-1','next'),{moved:true,block:1,blocks:2});
   assert.deepEqual(await rpc('seek','tape-1','next'),{moved:false,block:1,blocks:2});
   assert.deepEqual(await rpc('seek','tape-1','previous'),{moved:true,block:0,blocks:2});
   await assert.rejects(rpc('seek','drive-1','next'),/drive-1/);
  }
  if(kind==='amiga' || kind==='c64') { await rpc('input',[['joystick','up',true],['joystick','fire',true]]);await rpc('step');await rpc('input',[['joystick','up',false],['joystick','fire',false]]);await assert.rejects(rpc('input',[['joystick','sideways',true]]),/joystick/); }
  if(kind==='amiga') { await rpc('input',[['move',13,-7],['mouse','left',true],['mouse','left',false]]); await assert.rejects(rpc('load','adf',new Uint8Array(5))); }
  console.log(`${kind}: boot, frames, stereo audio, input and error handling passed (${frame.width}×${frame.height})`);
 } finally {for(const task of pending.values())clearTimeout(task.timer);await worker.terminate();}
}
await check('game-boy',{}, {format:'gb',bytes:fixture('nintendo-game-boy-logo.gb')});
// What the player keeps of a visitor's work: a blank tape and disk go in, come
// back out, and count as unexported only once something has been saved on them.
// Blank ROMs save nothing, so here nothing ever is.
for(const [kind,firmware,options,disk,length] of [
 ['c64',{kernal:new Uint8Array(8192),basic:new Uint8Array(8192),chargen:new Uint8Array(4096),drive:new Uint8Array(16384)},undefined,'drive-8',174848],
 ['fleet',{'msx1-bios':new Uint8Array(0x8000).fill(0x76),'msx2-sub-rom':new Uint8Array(0x4000),'msx-disk-rom':new Uint8Array(0x4000)},{family:'msx2',id:'sony-hb-f1xd'},'disk-1',737280],
]) {
 const worker=new Worker(bootstrap,{eval:true,workerData:pathToFileURL(path.join(dist,'worker.js')).href});let serial=0;const pending=new Map();
 worker.on('message',({id,result,error})=>{const task=pending.get(id);pending.delete(id);error?task.reject(new Error(error)):task.resolve(result);});
 worker.on('error',error=>{for(const task of pending.values())task.reject(error);});
 const rpc=(command,...args)=>new Promise((resolve,reject)=>{const id=++serial;pending.set(id,{resolve,reject});worker.postMessage({id,command,args});});
 try {
  await rpc('boot',kind,firmware,null,48000,options);await rpc('step');
  await rpc('keep','tape-1');assert.equal(await rpc('unexported','tape-1'),false);
  await rpc('blank','tape-1','tape');assert.equal(await rpc('unexported','tape-1'),false);
  await assert.rejects(rpc('exportMedia','tape-1'));
  await rpc('transport','tape-1',true);await rpc('transport','tape-1',false);
  await rpc('blank',disk,'disk');await rpc('step');assert.equal(await rpc('unexported',disk),false);
  assert.equal((await rpc('exportMedia',disk)).length,length);
  await assert.rejects(rpc('blank','tape-1','disk'));await assert.rejects(rpc('blank',disk,'tape'));
  console.log(`${options?.family || kind}: blank tape and disk checked`);
 } finally {await worker.terminate();}
}
await check('nes',{}, {format:'nes',bytes:fixture('nintendo-nes-logo.nes')});
if(process.env.SPECTRUM_ROM)await check('spectrum',{rom:read(process.env.SPECTRUM_ROM)},null);
// A build with the 48K ROM embedded must start every 48K board with no firmware
// sent, and must still refuse a model that is not marked.
const spectrum=JSON.parse(readFileSync(path.join(dist,'catalog.json'))).find(entry=>entry.id==='sinclair-zx-spectrum');
if(spectrum.variants.find(variant=>variant.id==='spectrum_issue3_48k').firmware.some(firmware=>firmware.bundled)) {
 await check('spectrum',{},null);
 const marked=spectrum.variants.filter(variant=>variant.firmware.some(firmware=>firmware.bundled)).map(variant=>variant.id);
 assert.deepEqual(marked.toSorted(),BUNDLED_48K_MODELS.toSorted(),'a 48K model is missing from the catalogue');
 const family=spectrum.family;
 const banner=await startupInk(null);
 assert(banner>0,'the 48K shows no copyright line');
 for(const id of marked)assert.equal(await startupInk({family,id,bundled:true}),banner,`${id} does not reach the copyright line`);
 await assert.rejects(startupInk({family,id:'spectrum_issue3_16k'}),/firmware|rom/i);
 console.log(`spectrum: ${marked.length} 48K models start with the included ROM; the 16K asks for its own`);
}
if(process.env.AMIGA_ROM)await check('amiga',{kickstart:read(process.env.AMIGA_ROM)},null);
if(process.env.C64_ROM_DIR)await check('c64',Object.fromEntries(['kernal','basic','chargen'].map((name,i)=>[name,read(path.join(process.env.C64_ROM_DIR,['kernal_generic.rom','basic_generic.rom','chargen_openroms.rom'][i]))]).concat([['drive',new Uint8Array()]])),null);
// Independently produced native checkpoints, same input schedule on WASM.
const native=execFileSync('cargo',['run','--quiet','--release','-p','emu198x-game-boy-web','--example','game_boy_web_parity','--',path.join(root,'test-data/synthetic-cartridges/nintendo-game-boy-logo.gb')],{cwd:root,encoding:'utf8'}).trim().split('\n').map(line=>line.split(' ').map(Number));
const {default:init,GameBoy}=await import(pathToFileURL(path.join(dist,'modules/game-boy/emu198x_game_boy_web.js')));
await init({module_or_path:read(path.join(dist,'modules/game-boy/emu198x_game_boy_web_bg.wasm'))});
for(let repeat=0;repeat<2;repeat++) {
 const machine=new GameBoy('dmg',fixture('nintendo-game-boy-logo.gb'));machine.configure_audio(48000);
 let index=0;
 for(const pressed of [false,true,false]) {
  machine.button('a',pressed);let count=0,energy=0;
  for(let i=0;i<20;i++){machine.step();const audio=machine.audio();count+=audio.length;for(const sample of audio)energy+=Math.abs(sample);}
  const hash=machine.pixels().reduce((h,b)=>Math.imul(h^b,16777619)>>>0,2166136261);
  const expected=native[index++];assert.equal(hash,expected[0]);assert.equal(count,expected[1]);assert(Math.abs(energy-expected[2])<Math.max(.001,expected[2]*.001));
 }
 machine.free();
}
assert.throws(()=>new GameBoy('dmg',new Uint8Array(4)));assert.throws(()=>new GameBoy('unknown-model',fixture('nintendo-game-boy-logo.gb')));
console.log('Game Boy native/WASM frame hashes, sample counts and audio energy match twice; malformed inputs rejected.');
