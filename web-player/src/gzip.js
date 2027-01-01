// Opens a file packed with gzip. An ADZ is an ADF packed that way.
const LIMIT=32*1024*1024;
// The name of the file inside: `Game.adf` for `Game.adz` and `Game.adf.gz`.
// Null when the name is not a gzip file's.
export function gunzippedName(name) {
  const [,stem,extension]=/^(.*[^/\\])\.(adz|gz)$/is.exec(name) || [];
  return stem ? extension.toLowerCase()==='adz' ? `${stem}.adf` : stem : null;
}
// The browser checks the checksum and size that the file carries.
export async function gunzip(bytes) {
  if(typeof DecompressionStream==='undefined')throw new Error('This browser cannot open gzip files. Unpack the file first.');
  const chunks=[];let size=0;
  const reader=new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')).getReader();
  for(;;) {
    const {done,value}=await reader.read().catch(()=>{throw new Error('This gzip file is damaged or cut short.');});
    if(done)break;
    size+=value.length;
    if(size>LIMIT) { await reader.cancel().catch(()=>{}); throw new Error('This gzip file unpacks to more than 32 MiB.'); }
    chunks.push(value);
  }
  const unpacked=new Uint8Array(size);let at=0;
  for(const chunk of chunks) { unpacked.set(chunk,at); at+=chunk.length; }
  return unpacked;
}
