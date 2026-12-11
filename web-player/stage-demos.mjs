import {cpSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
export const demos=JSON.parse(readFileSync(new URL('./demos.json',import.meta.url)));
export function demoFor(family) {
 const demo=demos.find(item=>item.family===family);
 return demo?{url:`demos/${path.basename(demo.file)}`,title:demo.title,description:demo.description,source:'https://github.com/emu198x/emu198x/tree/main/web-player#bundled-demos'}:undefined;
}
// The images and their sources are pinned copies from the family repositories;
// the pins live in test-data/family-images.toml, which the script prints as JSON.
function pins() {
 const manifest=JSON.parse(execFileSync('python3',[path.join(root,'scripts/family-images.py'),'--json'],{encoding:'utf8'}));
 return new Map(manifest.file.map(entry=>[entry.path,entry]));
}
export function stageDemos(destination) {
 const output=path.join(destination,'demos');mkdirSync(output,{recursive:true});
 const manifest=pins(), provenance=[], sourced=new Set();
 for(const demo of demos) {
  const image=`test-data/${demo.file}`, pin=manifest.get(image);
  if(!pin)throw new Error(`${image} is not pinned in test-data/family-images.toml`);
  cpSync(path.join(root,image),path.join(output,path.basename(demo.file)));
  if(!sourced.has(pin.repo)) {
   sourced.add(pin.repo);
   const prefix=`${path.posix.dirname(image)}/source/${pin.repo}/`;
   for(const entry of manifest.values())if(entry.path.startsWith(prefix))cpSync(path.join(root,entry.path),path.join(output,'source',pin.repo,path.posix.basename(entry.path)));
  }
  provenance.push({...demo,repository:`https://github.com/emu198x/${pin.repo}`,commit:pin.commit,path:pin.source,sha256:pin.sha256,source:`https://github.com/emu198x/${pin.repo}/tree/${pin.commit}/${path.posix.dirname(pin.source)}`,licence:'GPL-2.0-or-later'});
 }
 cpSync(path.join(root,'LICENSE'),path.join(output,'LICENSE.txt'));
 writeFileSync(path.join(output,'provenance.json'),JSON.stringify(provenance,null,2)+'\n');
}
