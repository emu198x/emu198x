# Extended ADF guest

`raw-track.bin` is a boot block I wrote to read a track an ordinary ADF can't
hold: an unusual sync word, `$A245`, that starts part way through a word,
followed by 6,590 words. An AmigaDOS track at normal length has 6,334. The
source is `raw-track.s`, whose header lists the colours it ends on and the
command that assembles it.

`crates/runtime-commodore-amiga/tests/extended_adf.rs` builds the disk around it
and runs it twice: from a small test ROM, which CI can do, and from the original
Kickstart 1.3, which needs the ROM. The program and the disk are synthetic. No
part of either came from a commercial disk.
