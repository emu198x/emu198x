// Real browser pixels, not a mocked canvas. CHROME_BIN can select a local Chrome.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile,mkdtemp,rm} from 'node:fs/promises';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
const exec=promisify(execFile), root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
// The integer-scale arithmetic, with the desktop host's cases from
// emu198x-native-video's viewport_for tests.
const {frameViewport}=await import('./src/presentation.js');
assert.deepEqual(frameViewport(800,600,160,144,1,true),{x:80,y:12,width:640,height:576},'Integer scale centres a whole step');
assert.deepEqual(frameViewport(800,600,160,192,1.6,true),{x:16,y:12,width:768,height:576},'Integer scale follows the pixel aspect');
assert.deepEqual(frameViewport(80,80,160,144,1,true),{x:0,y:4,width:80,height:72},'Below 1x, integer scale falls back to a fractional fit');
for(const [sourceWidth,sourceHeight,par,scale,width] of [[352,296,1.0549451,4,1485],[416,312,0.93689805,3,1169],[256,240,1.1428604,4,1170]]) {
 const height=sourceHeight*scale;
 assert.deepEqual(frameViewport(width,height,sourceWidth,sourceHeight,par,true),{x:0,y:0,width,height},`A rounded ${width}-pixel width keeps ${scale}x`);
 assert.equal(frameViewport(width-2,height,sourceWidth,sourceHeight,par,true).height,sourceHeight*(scale-1),`A narrower ${width-2}-pixel width drops to ${scale-1}x`);
}
// A Spectrum at about 2.6x: integer scale drops to 2x, fractional fills.
assert.deepEqual(frameViewport(977,770,352,296,1.0549451,true),{x:117,y:89,width:743,height:592},'2.6x Spectrum integer');
assert.deepEqual(frameViewport(977,770,352,296,1.0549451,false),{x:5,y:0,width:966,height:770},'2.6x Spectrum fractional');
const chrome=process.env.CHROME_BIN || (process.platform==='darwin'?'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome':'google-chrome');
const server=createServer(async(request,response)=>{
 try {
  const filename=path.resolve(root,'.'+decodeURIComponent(new URL(request.url,'http://localhost').pathname));
  if(!filename.startsWith(root+path.sep))throw new Error('Outside fixture root');
  const content=await readFile(filename);
  response.writeHead(200,{'Content-Type':({'.js':'text/javascript','.html':'text/html','.css':'text/css'})[path.extname(filename)] || 'application/octet-stream'});response.end(content);
 } catch {response.writeHead(404);response.end();}
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const temporary=await mkdtemp(path.join(tmpdir(),'emu198x-presentation-'));
try {
 const receipts=[];
 for(const [dpr,negative] of [[1,false],[2,false],[1,true]]) {
  const {stdout,stderr}=await exec(chrome,[
   '--headless=new',`--user-data-dir=${temporary}/profile-${dpr}-${negative}`,
   `--force-device-scale-factor=${dpr}`,'--window-size=800,700',
   '--virtual-time-budget=5000','--dump-dom',
   ...(process.platform==='linux'?['--enable-unsafe-swiftshader','--use-angle=swiftshader']:[]),
   `http://127.0.0.1:${server.address().port}/web-player/check-presentation.html${negative?'?negative=1':''}`,
  ],{timeout:30000,maxBuffer:1024*1024});
  const output=stdout.match(/<pre id="result">([\s\S]*?)<\/pre>/)?.[1];
  assert(output,`Browser produced no result: ${stderr}`);
  if(negative)assert.match(output,/FAIL: Error: .*source frame changed/,'Corrupt source control must fail');
  else {
   const receipt=JSON.parse(output);assert.equal(receipt.status,'PASS');assert.equal(receipt.dpr,dpr);
   receipts.push(receipt);
  }
 }
 console.log(JSON.stringify({receipts,negativeControl:'rejected source mutation'},null,2));
} finally {
 await new Promise(resolve=>server.close(resolve));
 await rm(temporary,{recursive:true,force:true});
}
