# Amiga genlock detection without external sync

[Emu198x #2438](https://github.com/emu198x/emu198x/issues/2438)

1. Reproduce the false flag with the stock ROMs. Confirm in the Kickstart
   1.3 probe that BPLCON0.ERSY is set and successive VHPOSR reads disagree.
2. Qualify the published Agnus chip fix through the OCS, ECS and AGA
   adapters in `crates/common-commodore-amiga-{ocs,ecs,aga}/src/lib.rs`
   and `crates/runtime-commodore-amiga/src/variants.rs`.
3. Append the latch in `crates/runtime-commodore-amiga/src/snapshot.rs`.
   Test v71 with the latch held while the internal beam advances, and v70
   migration from the saved beam. Run the existing v66–70 compatibility
   and runtime tests.
4. Boot stock PAL and NTSC ROMs with the published Agnus version. Read
   graphics.library DisplayFlags and compare with the pre-fix boots.
