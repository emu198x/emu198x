# PZX tape replay

`marker.pzx` is an original tape that writes $C7 to $9000. Assemble
`marker.asm` with `asm198x --dialect pasmonext --tapbas`, then convert
the resulting TAP with Patrik Rak's `tap2pzx` from
[pzxtools](https://github.com/kounch/pzxtools/tree/b04a0bbc32f5db1370dae4a1c09740c0719f950e).
The PZX SHA-256 is `4353a6e15707db58157c8b52e9d1334fab68a4781352eaec105a609acf96501a`.
The test requires separately supplied stock Spectrum firmware.
