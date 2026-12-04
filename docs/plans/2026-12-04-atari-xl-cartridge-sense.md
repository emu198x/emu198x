# Restore the Atari XL/XE cartridge-sense signal

M.U.L.E. #1838 finishes reading sector 720 and enters the XL OS reset
routine. Atari800 returns to the game's warm-start vector at $1009. Emu198x
takes the cold path at $C2C8 and clears the loaded program. The OS tests
the cartridge interlock and, when TRIG3 is high, checks the cartridge
window for changes. The XL/XE board currently leaves GTIA's fourth
trigger at its joystick default.

1. Add a red regression in `crates/common-atari-800xl/src/lib.rs` for
   the empty connector, internal BASIC, fixed cartridge, address-switched
   OSS, data-switched MegaCart, and GTIA latching. Use the CPU's normal
   register and cartridge-control accesses.
2. Drive TRIG3 from the cartridge's $A000 window on construction and
   after cartridge-control accesses. Use the existing active-low GTIA
   trigger pin and retain hardware latching. Recompute the pin when
   binding a decoded state in `crates/common-atari-800xl/src/board.rs`,
   leaving the version-22 payload layout intact.
3. Verify all XL/XE boards and the runtime. Repeat the exact released-input
   M.U.L.E. demo with the original OS and ATR. Check for the landing and
   colony status screens already observed in the Atari800 reference.

Atari 800XL Field Service Manual, FD100740 Rev 01, section 5, shows the
board's cartridge connector, MMU and GTIA connections:
https://markfixesstuff.com/wp-content/uploads/2026/11/Atari-800XL-Field-Service-Manual-Rev-01-1984.pdf#page=36 The Altirra
Hardware Reference Manual, section 2.8, identifies RD5 as the active-high
TRIG3 input and describes the BASIC exclusion and GTIA latch:
https://www.atari800xl.eu/docs/reference/altirra-hardware-reference-manual.pdf#page=38

## Results

The three cartridge-sense tests originally read 1 where RD5 should be
low. All 145 common, board, runtime and headless CLI tests pass, with
19 existing ignored checks. Strict Clippy passes for all common targets.

The released v0.50.1 native runner read the last disk sector at frame
3408, cleared zero-page boot state at frame 3409, and wiped the loaded
program at $1000 by frame 3415. Atari800 6.1.0 at
`bf95633713699bb2e243311bbcfe2cec49e32f02` with unpatched SIO retained
the program, landed and displayed the colony status. Both used the NTSC
800XL, Atari OS Rev 2, BASIC off, the same unmodified 92,176-byte ATR
(SHA-256 `012ab95323e6385d21945432f13941878e23168eef532d25408ac73c39d5736c`)
and the published zero-player JSON schedule.

The fixed native runner also lands at frame 3840 and displays colony
status at frame 5040 without further input. The respective PNG hashes are
`51650dd06df4934b38637bd27fa658334df77f827a576cd3d3fd72c8afd03337` and
`344975df4761101accff0097c6152c2945893b736bd033e4290910179099a8eb`.
Saving at the COMPUTER DEMO menu at frame 2020 and restoring in a fresh
process reproduces all ten captures byte for byte. A version-22 snapshot
made by the released executable also loads with identical CPU registers
and sampled guest RAM, and steps forward successfully.
