// The runtime owns variants, firmware and slots. Browser-only presentation and
// file extensions live here; no ROM files or local source paths are published.
import {demoFor} from './stage-demos.mjs';
import {readFileSync} from 'node:fs';
const read=name=>JSON.parse(readFileSync(new URL(name,import.meta.url)));
const legacy=read('./src/catalog.json');
const families=read('./families.json');
const defaults={'commodore-amiga':'a500-a501','commodore-c64':'pal','nintendo-game-boy':'dmg','nintendo-nes':'nintendo-nes-ntsc','sega-mega-drive':'mega-drive-europe','sinclair-zx-spectrum':'spectrum_issue3_48k'};
const formats={
 'acorn-atom':{Tape:'.uef',Program:'.atm'},'acorn-bbc-micro':{Tape:'.uef',Disk:'.ssd,.dsd'},'acorn-electron':{Tape:'.uef',Disk:'.adf,.adl'},
 'amstrad-cpc':{Tape:'.cdt,.tzx'},'atari-2600':{Cartridge:'.a26,.bin'},'atari-5200':{Cartridge:'.a52,.bin'},'atari-7800':{Cartridge:'.a78,.bin'},
 'atari-800xl':{Cartridge:'.car,.rom,.bin',Program:'.xex',Disk:'.atr'},'coleco-colecovision':{Cartridge:'.col,.rom,.bin'},
 'commodore-amiga':{Disk:'.adf,.adz,.gz,.dms'},'commodore-c64':{Tape:'.tap',Disk:'.d64,.g64,.d71,.d81',Cartridge:'.crt'},
 'commodore-pet':{Program:'.prg'},'commodore-vic-20':{Tape:'.tap',Disk:'.d64',Program:'.prg',Cartridge:'.prg,.rom,.bin'},
 dragon:{Tape:'.cas',Cartridge:'.pak,.rom',Disk:'.vdk',Snapshot:'.sna',Program:'.bin'},'jupiter-ace':{Snapshot:'.ace'},
 msx:{Cartridge:'.rom,.bin',Tape:'.cas'},msx2:{Cartridge:'.rom,.bin',Tape:'.cas',Disk:'.dsk'},
 'nintendo-game-boy':{Cartridge:'.gb'},'nintendo-nes':{Cartridge:'.nes'},'oric-atmos':{Tape:'.tap'},
 'sega-game-gear':{Cartridge:'.gg'},'sega-master-system':{Cartridge:'.sms'},'sega-mega-drive':{Cartridge:'.md,.gen,.bin,.smd,.sms'},'sega-sg-1000':{Cartridge:'.sg,.bin'},
 'sinclair-zx-spectrum':{Tape:'.tap,.tzx',Disk:'.dsk'},'sinclair-zx80':{Tape:'.o'},'sinclair-zx81':{Tape:'.p,.81'},
 'snk-neo-geo':{Cartridge:'.zip,.bin'},'spectravideo-svi-328':{Tape:'.cas'},'tandy-coco':{Tape:'.cas',Cartridge:'.pak,.rom'},'tatung-einstein':{Disk:'.dsk'},
};
// What each machine can save to: the formats a slot exports, and the format of a
// blank tape or disk the player can put in it. A machine without `blank` for its
// tape records a SAVE whatever tape is in, and keeps it when the tape changes.
const saving={
 'acorn-bbc-micro':{Tape:{exports:['uef']},Disk:{exports:['ssd','dsd'],blank:'ssd'}},
 'commodore-amiga':{Disk:{exports:['adf'],slots:['floppy-0']}},
 'commodore-c64':{Tape:{exports:['tap'],blank:'tap'},'drive-8':{exports:['d64'],blank:'d64'},'drive-9':{exports:['d81']}},
 'commodore-vic-20':{Tape:{exports:['tap'],blank:'tap'},Disk:{exports:['d64'],blank:'d64'}},
 dragon:{Disk:{exports:['vdk']}},
 msx:{Tape:{exports:['cas'],blank:'cas'}},msx2:{Tape:{exports:['cas'],blank:'cas'},Disk:{exports:['dsk'],blank:'dsk'}},
 'sinclair-zx-spectrum':{Tape:{exports:['tap']}},
};
function savingFor(family,slot) {
 const rule=saving[family]?.[slot.id] || saving[family]?.[slot.kind];
 return rule && (!rule.slots || rule.slots.includes(slot.id)) ? {saves:{exports:rule.exports,blank:rule.blank}} : {};
}
// Families whose controls differ from the generic console wording.
const help={
 // The runtime reads the cartridge header, so a Master System image goes
 // through the Power Base Converter. TMSS is not modelled: no BIOS is asked for.
 'sega-mega-drive':'Arrow keys move; X, Z and C are A, B and C. Enter is Start and right Shift is Mode. Master System cartridges run through the Power Base Converter.',
 // A ROM set reaches the runtime as the whole zip, which it unpacks itself.
 'snk-neo-geo':'Arrow keys move; X, Z, C and V are A, B, C and D. Enter is Start and right Shift is Select. Choose a game’s ROM set as a zip, or a homebrew program ROM, then your own AES BIOS.',
};
// `bundledSpectrum48k` is set only when the build embedded the verified 48K ROM
// in the Spectrum modules' wasm. It marks these models' firmware as bundled:
// Sinclair's 48K boards, which all shipped with that ROM. Every other model keeps
// its bring-your-own firmware, the 16K boards included. Adding one needs an entry
// in decisions/test-rom-policy.md.
export const BUNDLED_48K_MODELS=['spectrum_48k_issue1','spectrum_48k_issue2','spectrum_issue3_48k','spectrum_issue3b_48k','spectrum_issue4a_48k','spectrum_issue4b_48k','spectrum_issue5_6c001e6_48k','spectrum_issue5_6c001e7_48k','spectrum_issue6a_48k'];
export function makeCatalogue(profiles,{bundledSpectrum48k=false}={}) {
 return families.map(({family,alias})=>{
  const old=legacy.find(entry=>entry.id===family);
  const models=profiles.filter(p=>p.family===family);
  const variants=models.map(p=>({id:p.id,name:p.name,firmware:p.firmware,slots:p.slots.map(slot=>({...slot,accept:formats[family]?.[slot.kind] || '.rom,.bin',...savingFor(family,slot)}))}));
  if(family==='commodore-c64')for(const variant of variants) {
    variant.slots.unshift({id:'prg',kind:'Program',display_name:'PRG program',accept:'.prg',required:false});
    variant.firmware=variant.firmware.filter(f=>f.id!=='commodore-1571-dos-rom');
    for(const slot of variant.slots)if(slot.kind==='Disk')slot.accept=slot.id==='drive-9'?'.d81':'.d64,.g64';
  }
  if(family==='sinclair-zx-spectrum')for(const variant of variants)variant.slots.push({id:'snapshot',kind:'Snapshot',display_name:'Snapshot',accept:'.sna,.z80',required:false});
  if(family==='sinclair-zx-spectrum' && bundledSpectrum48k)for(const variant of variants)if(BUNDLED_48K_MODELS.includes(variant.id))variant.firmware=variant.firmware.map(firmware=>({...firmware,bundled:true}));
  // The optional L0 ROM keeps its MAME name, 000-lo.lo.
  if(family==='snk-neo-geo')for(const variant of variants)variant.firmware=variant.firmware.map(firmware=>firmware.id==='neo-geo-l0'?{...firmware,accept:'.lo,.rom,.bin'}:firmware);
  const defaultVariant=defaults[family] || variants[0].id;
  const consoleFamily=['atari-2600','atari-5200','atari-7800','coleco-colecovision','nintendo-game-boy','nintendo-nes','sega-game-gear','sega-master-system','sega-mega-drive','sega-sg-1000','snk-neo-geo'].includes(family);
  const variantAliases=family==='sinclair-zx-spectrum'?{'pentagon-128':'pentagon_128','scorpion-zs256':'scorpion_zs256','timex-tc2048':'timex_tc2048','timex-ts2068':'timex_ts2068'}:{};
  const name=old?.name || models[0].name.replace(/ \(.*/, '');
  return {...old,demo:demoFor(family),id:family,variantAliases,aliases:[...new Set([alias,...Object.keys(variantAliases),...models.map(p=>p.machineId),...(old?.aliases || [])])],siteId:models[0].machineId,name,kind:old?.kind || 'fleet',family,defaultVariant,variants,console:consoleFamily,
   model:old?.model || variants[0].name,media:old?.media || variants[0].slots.map(s=>s.accept).join(','),
   help:old?.help || help[family] || (consoleFamily ? 'Arrow keys move; X and Z are the action buttons. Enter starts or resets; right Shift selects or pauses. Number keys use the controller keypad where available.' : 'Click the screen to type. Select the media drive or slot before choosing a file. Use the machine’s own loading commands for tapes and disks.'),
  };
 });
}
