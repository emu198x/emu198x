import {cpSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
export const demos=JSON.parse(readFileSync(new URL('./demos.json',import.meta.url)));
export function demoFor(family) {
 const demo=demos.find(item=>item.family===family);
 return demo?{url:`demos/${path.basename(demo.file)}`,title:demo.title,description:demo.description,source:'https://github.com/emu198x/emu198x/tree/main/web-player#bundled-demos'}:undefined;
}
// Most images and their sources are pinned copies from the family repositories;
// the pins live in test-data/family-images.toml, which the script prints as JSON.
function pins() {
 const manifest=JSON.parse(execFileSync('python3',[path.join(root,'scripts/family-images.py'),'--json'],{encoding:'utf8'}));
 return new Map(manifest.file.map(entry=>[entry.path,entry]));
}
// The test cards are built here, from the sources beside them.
const CARDS='test-data/test-cards';
const git=(...args)=>execFileSync('git',args,{cwd:root,encoding:'utf8'}).trim();
function testCard(image) {
 const commit=git('log','-1','--format=%H','--',image) || git('rev-parse','HEAD');
 const sha256=createHash('sha256').update(readFileSync(path.join(root,image))).digest('hex');
 return {repo:'emu198x',commit,source:image,sha256,sources:git('ls-files',CARDS).split('\n').filter(file=>/\.(py|asm|s|cfg|txt|md)$/.test(file))};
}
export function stageDemos(destination) {
 const output=path.join(destination,'demos');mkdirSync(output,{recursive:true});
 const manifest=pins(), provenance=[], sourced=new Set();
 for(const demo of demos) {
  const image=`test-data/${demo.file}`, card=image.startsWith(`${CARDS}/`), pin=card?testCard(image):manifest.get(image);
  if(!pin)throw new Error(`${image} is not pinned in test-data/family-images.toml`);
  cpSync(path.join(root,image),path.join(output,path.basename(demo.file)));
  if(!sourced.has(pin.repo)) {
   sourced.add(pin.repo);
   const prefix=`${path.posix.dirname(image)}/source/${pin.repo}/`;
   const sources=card?pin.sources:[...manifest.keys()].filter(file=>file.startsWith(prefix));
   for(const file of sources)cpSync(path.join(root,file),path.join(output,'source',pin.repo,path.posix.basename(file)));
  }
  provenance.push({...demo,repository:`https://github.com/emu198x/${pin.repo}`,commit:pin.commit,path:pin.source,sha256:pin.sha256,source:`https://github.com/emu198x/${pin.repo}/tree/${pin.commit}/${path.posix.dirname(pin.source)}`,licence:'GPL-2.0-or-later'});
 }
 cpSync(path.join(root,'LICENSE'),path.join(output,'LICENSE.txt'));
 writeFileSync(path.join(output,'provenance.json'),JSON.stringify(provenance,null,2)+'\n');
}
