//! Memory subsystem.
//!
//! Built incrementally per the restart milestones in
//! `decisions/amiga-restart-plan.md`.
//!
//! Current state — M1:
//! - 256K Kickstart ROM at its anchor `$F8_0000-$FF_FFFF` (256K
//!   image mirrored to fill the 512K window).
//! - 512 KiB chip RAM at `$00_0000-$07_FFFF`.
//! - OVL=1 (default) maps ROM into `$00_0000-$3F_FFFF` for **reads**
//!   only. Writes always land in chip RAM, matching real Amiga
//!   behaviour where OVL gates reads alone.
//! - Custom registers (`$DF_0000-$DF_FFFF`) and CIA address space
//!   (`$BF_0000-$BF_FFFF`) silently absorb writes and read as
//!   floating bus. No behaviour wired yet.
//! - Everything else: floating-bus reads (`$FF`), writes drop.
//!
//! Chip-RAM aliasing (`$80000` wraps to `$0` on a 512K-only machine)
//! is **not** modelled yet — it lands in M3/M4 when the chip-RAM probe
//! demands it.

use serde::{Deserialize, Serialize};

const OVL_BASE: u32 = 0x00_0000;
const OVL_TOP: u32 = 0x40_0000;

/// Gary decodes chip-RAM-style accesses for the entire `$0-$1FFFFF`
/// range on the A500/A2000 (the full Agnus address space). The actual
/// installed chip RAM is smaller; addresses above the installed top
/// alias back via the chip-RAM mask.
const CHIP_RAM_DECODE_BASE: u32 = 0x00_0000;
const CHIP_RAM_DECODE_TOP: u32 = 0x20_0000;

const CIA_BASE: u32 = 0x00BF_0000;
const CIA_TOP: u32 = 0x00C0_0000;

const SLOW_RAM_BASE: u32 = 0x00C0_0000;

const CUSTOM_BASE: u32 = 0x00DF_0000;
const CUSTOM_TOP: u32 = 0x00E0_0000;

const ROM_BASE: u32 = 0x00F8_0000;
const A1000_BOOT_ROM_TOP: u32 = 0x00FC_0000;
const ROM_TOP: u32 = 0x0100_0000;
const A1000_WOM_SIZE: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
enum RomRegion {
    Standard {
        rom: Vec<u8>,
        rom_mask: u32,
    },
    A1000 {
        boot_rom: Vec<u8>,
        boot_rom_mask: u32,
        wom: Vec<u8>,
        wom_mask: u32,
        boot_rom_visible: bool,
        wom_locked: bool,
    },
}

/// A second ROM in its own window — see `ChipSelect::ExtendedRom`.
///
/// The CD32 and CDTV carry more operating system than fits at `$F80000`, and
/// AROS m68k reuses the CD32's window for the half of itself that does not
/// fit in 512 KiB. The base comes from the machine rather than being decided
/// here, because which window a model uses is Gary's business.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExtendedRom {
    rom: Vec<u8>,
    /// Address-line mask, so a short image mirrors through the window the
    /// way the Kickstart does rather than reading open bus past its end.
    mask: u32,
    base: u32,
}

/// Size and address-line mask for one mirrored memory region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRegionDiagnosticSnapshot {
    /// Number of bytes physically backed by the region.
    pub size_bytes: usize,
    /// Mask applied to a decoded address before indexing the region.
    pub address_mask: u32,
}

/// Installed Amiga ROM implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRomKind {
    /// A conventional Kickstart ROM mirrored through its decode window.
    Standard,
    /// The A1000 bootstrap-ROM and writable-control-store arrangement.
    A1000,
}

/// Side-effect-free description of an A1000 ROM arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct A1000RomDiagnosticSnapshot {
    /// Physical bootstrap-ROM topology.
    pub boot_rom: MemoryRegionDiagnosticSnapshot,
    /// Physical writable-control-store topology.
    pub wom: MemoryRegionDiagnosticSnapshot,
    /// Whether the bootstrap ROM currently supplies its decoded reads.
    pub boot_rom_visible: bool,
    /// Whether writes to the WOM are currently inhibited.
    pub wom_locked: bool,
}

/// Side-effect-free description of the installed ROM implementation.
///
/// `standard` is populated only for [`MemoryRomKind::Standard`], while
/// `a1000` is populated only for [`MemoryRomKind::A1000`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRomDiagnosticSnapshot {
    /// Installed ROM implementation.
    pub kind: MemoryRomKind,
    /// Physical topology of a conventional Kickstart ROM.
    pub standard: Option<MemoryRegionDiagnosticSnapshot>,
    /// Physical topology and state of an A1000 ROM arrangement.
    pub a1000: Option<A1000RomDiagnosticSnapshot>,
}

/// Side-effect-free snapshot of the Amiga memory map's topology and state.
///
/// Memory payload bytes are intentionally excluded. Inspecting the snapshot
/// cannot drive or otherwise mutate the emulated bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDiagnosticSnapshot {
    /// Installed chip-RAM topology.
    pub chip_ram: MemoryRegionDiagnosticSnapshot,
    /// Installed slow-RAM size in bytes, or zero when no bank is present.
    pub slow_ram_size_bytes: usize,
    /// Installed ROM implementation and its physical topology.
    pub rom: MemoryRomDiagnosticSnapshot,
    /// Whether ROM reads are currently overlaid onto low memory.
    pub overlay: bool,
    /// Most recent 16-bit value driven onto the tracked chip bus.
    pub floating_bus_word: u16,
}

/// Default chip-RAM size used by `Memory::new` and the A500 bare
/// factory — 512 KiB, the stock A500 config.
pub const DEFAULT_CHIP_RAM_SIZE: usize = 512 * 1024;

/// Back-compat alias. Prefer `DEFAULT_CHIP_RAM_SIZE` at call sites —
/// this will be deprecated once downstream crates migrate.
pub const CHIP_RAM_SIZE: usize = DEFAULT_CHIP_RAM_SIZE;

/// Chip-RAM sizes Agnus can decode with different address-bus widths.
/// The three-chip family:
///   - 8361  — 19-bit bus, 256K/512K only (A1000 / original A500)
///   - 8370  — same, introduced in 8372A revisions (A500 pre-ECS)
///   - 8372A — 20-bit bus, up to 1M (A500Plus / A2000 rev 6)
///   - 8372B — 21-bit bus, up to 2M (ECS, A3000)
#[must_use]
pub fn is_valid_chip_ram_size(bytes: usize) -> bool {
    matches!(bytes, 0x4_0000 | 0x8_0000 | 0x10_0000 | 0x20_0000)
}

/// Slow-RAM sizes the A501 trapdoor and its clones supported. 1.5M is
/// the pre-ECS "fast" A501S trapdoor (split 512K + 1M); ECS A500Plus
/// remapped the trapdoor slot as chip RAM.
#[must_use]
pub fn is_valid_slow_ram_size(bytes: usize) -> bool {
    matches!(bytes, 0 | 0x4_0000 | 0x8_0000 | 0x10_0000 | 0x18_0000)
}

/// Memory subsystem for the Amiga (OCS).
#[derive(Clone, Serialize, Deserialize)]
pub struct Memory {
    chip_ram: Vec<u8>,
    chip_ram_mask: u32,
    slow_ram: Vec<u8>,
    rom: RomRegion,
    /// Absent on every stock Amiga, so old snapshots deserialise unchanged.
    #[serde(default)]
    extended_rom: Option<ExtendedRom>,
    overlay: bool,
    /// Floating-bus state: the last 16-bit value driven on the chip
    /// bus. When the CPU reads an unmapped address, real Amiga
    /// hardware returns whatever residual charge is on the data lines
    /// from the most recent transaction (instruction prefetch, DMA
    /// cycle, previous write, etc.) rather than a constant.
    ///
    /// Interior-mutable via `Cell` so read paths can update it
    /// without requiring `&mut self` on the public read API.
    last_bus_value: std::cell::Cell<u16>,
}

impl Memory {
    /// Construct memory with the given Kickstart image, stock 512K
    /// chip RAM, no slow RAM.
    #[must_use]
    pub fn new(kickstart: Vec<u8>) -> Self {
        Self::new_with_ram(kickstart, DEFAULT_CHIP_RAM_SIZE, 0)
    }

    /// Construct memory with stock 512K chip RAM + a trapdoor slow-RAM
    /// bank of `slow_ram_bytes` at `$C00000`. Pass 0 for no slow RAM.
    #[must_use]
    pub fn new_with_slow_ram(kickstart: Vec<u8>, slow_ram_bytes: usize) -> Self {
        Self::new_with_ram(kickstart, DEFAULT_CHIP_RAM_SIZE, slow_ram_bytes)
    }

    /// Construct memory with fully explicit chip + slow-RAM sizes.
    ///
    /// `chip_bytes` must be one of {256K, 512K, 1M, 2M} (see
    /// `is_valid_chip_ram_size`). `slow_bytes` must be one of
    /// {0, 256K, 512K, 1M, 1.5M} (see `is_valid_slow_ram_size`).
    ///
    /// Fast RAM (Zorro-II autoconfig) lives on a separate chip in a
    /// later milestone — the machine wires it up; `Memory` only owns
    /// chip + slow.
    #[must_use]
    pub fn new_with_ram(kickstart: Vec<u8>, chip_bytes: usize, slow_bytes: usize) -> Self {
        assert!(
            kickstart.len().is_power_of_two(),
            "Kickstart ROM size must be a power of two; got {} bytes",
            kickstart.len()
        );
        assert!(
            is_valid_chip_ram_size(chip_bytes),
            "chip-RAM size must be 256K / 512K / 1M / 2M; got {} bytes",
            chip_bytes
        );
        assert!(
            is_valid_slow_ram_size(slow_bytes),
            "slow-RAM size must be 0 / 256K / 512K / 1M / 1.5M; got {} bytes",
            slow_bytes
        );
        Self {
            chip_ram: vec![0; chip_bytes],
            chip_ram_mask: (chip_bytes as u32).wrapping_sub(1),
            slow_ram: vec![0; slow_bytes],
            rom: RomRegion::Standard {
                rom_mask: (kickstart.len() as u32).wrapping_sub(1),
                rom: kickstart,
            },
            extended_rom: None,
            overlay: true,
            last_bus_value: std::cell::Cell::new(0x0000),
        }
    }

    /// Construct an A1000 memory map: writable 256K WOM in the
    /// normal Kickstart window, plus the small bootstrap ROM visible
    /// at `$F80000-$FBFFFF` until the first write into that range.
    ///
    /// While the bootstrap ROM is visible, the underlying WOM is
    /// still writable through `$FC0000-$FFFFFF`. A later write into
    /// the lower mirror switches the bootstrap ROM out and locks the
    /// WOM, matching the classic A1000 power-on path.
    #[must_use]
    pub fn new_a1000_bootstrap_with_ram(
        boot_rom: Vec<u8>,
        chip_bytes: usize,
        slow_bytes: usize,
    ) -> Self {
        assert!(
            boot_rom.len().is_power_of_two(),
            "A1000 bootstrap ROM size must be a power of two; got {} bytes",
            boot_rom.len()
        );
        assert!(
            is_valid_chip_ram_size(chip_bytes),
            "chip-RAM size must be 256K / 512K / 1M / 2M; got {} bytes",
            chip_bytes
        );
        assert!(
            is_valid_slow_ram_size(slow_bytes),
            "slow-RAM size must be 0 / 256K / 512K / 1M / 1.5M; got {} bytes",
            slow_bytes
        );
        Self {
            chip_ram: vec![0; chip_bytes],
            chip_ram_mask: (chip_bytes as u32).wrapping_sub(1),
            slow_ram: vec![0; slow_bytes],
            rom: RomRegion::A1000 {
                boot_rom_mask: (boot_rom.len() as u32).wrapping_sub(1),
                boot_rom,
                wom: vec![0; A1000_WOM_SIZE],
                wom_mask: (A1000_WOM_SIZE as u32).wrapping_sub(1),
                boot_rom_visible: true,
                wom_locked: false,
            },
            extended_rom: None,
            overlay: true,
            last_bus_value: std::cell::Cell::new(0x0000),
        }
    }

    /// Currently-installed chip-RAM size in bytes.
    #[must_use]
    pub fn chip_ram_size(&self) -> usize {
        self.chip_ram.len()
    }

    /// Currently-installed slow-RAM size in bytes. Returns 0 when no
    /// trapdoor expansion is present.
    #[must_use]
    pub fn slow_ram_size(&self) -> usize {
        self.slow_ram.len()
    }

    /// `true` when this memory map is using the A1000 bootstrap/WOM
    /// path and the small boot ROM is still visible at `$F80000`.
    #[must_use]
    pub fn a1000_boot_rom_visible(&self) -> bool {
        match &self.rom {
            RomRegion::A1000 {
                boot_rom_visible, ..
            } => *boot_rom_visible,
            RomRegion::Standard { .. } => false,
        }
    }

    /// `true` once the A1000 WOM has been locked and is behaving like
    /// the machine's final Kickstart ROM image.
    #[must_use]
    pub fn a1000_wom_locked(&self) -> bool {
        match &self.rom {
            RomRegion::A1000 { wom_locked, .. } => *wom_locked,
            RomRegion::Standard { .. } => false,
        }
    }

    /// Whether the reset overlay is currently mapping ROM into low
    /// memory.
    #[must_use]
    pub fn overlay(&self) -> bool {
        self.overlay
    }

    /// Set the overlay state. Driven by CIA-A PRA bit 0 (gated by
    /// DDRA bit 0). True = ROM mapped at `$0`; false = chip RAM at `$0`.
    pub fn set_overlay(&mut self, overlay: bool) {
        self.overlay = overlay;
    }

    /// The word last moved on the chip bus, by the CPU or by DMA. A custom
    /// register takes it when the CPU reads a register that cannot answer.
    #[must_use]
    pub fn last_bus_value(&self) -> u16 {
        self.last_bus_value.get()
    }

    /// Directly overwrite the floating-bus state. For callers that
    /// drive the chip bus outside Memory's read/write path — e.g.
    /// the machine layer routing custom-register accesses, which don't go
    /// through Memory but still leave residue on the bus.
    pub fn set_last_bus_value(&self, val: u16) {
        self.last_bus_value.set(val);
    }

    /// Capture the memory map's topology and current control state.
    ///
    /// Backing payload bytes are deliberately omitted.
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> MemoryDiagnosticSnapshot {
        let rom = match &self.rom {
            RomRegion::Standard { rom, rom_mask } => MemoryRomDiagnosticSnapshot {
                kind: MemoryRomKind::Standard,
                standard: Some(MemoryRegionDiagnosticSnapshot {
                    size_bytes: rom.len(),
                    address_mask: *rom_mask,
                }),
                a1000: None,
            },
            RomRegion::A1000 {
                boot_rom,
                boot_rom_mask,
                wom,
                wom_mask,
                boot_rom_visible,
                wom_locked,
            } => MemoryRomDiagnosticSnapshot {
                kind: MemoryRomKind::A1000,
                standard: None,
                a1000: Some(A1000RomDiagnosticSnapshot {
                    boot_rom: MemoryRegionDiagnosticSnapshot {
                        size_bytes: boot_rom.len(),
                        address_mask: *boot_rom_mask,
                    },
                    wom: MemoryRegionDiagnosticSnapshot {
                        size_bytes: wom.len(),
                        address_mask: *wom_mask,
                    },
                    boot_rom_visible: *boot_rom_visible,
                    wom_locked: *wom_locked,
                }),
            },
        };

        MemoryDiagnosticSnapshot {
            chip_ram: MemoryRegionDiagnosticSnapshot {
                size_bytes: self.chip_ram.len(),
                address_mask: self.chip_ram_mask,
            },
            slow_ram_size_bytes: self.slow_ram.len(),
            rom,
            overlay: self.overlay,
            floating_bus_word: self.last_bus_value.get(),
        }
    }

    /// Update the floating bus with the byte-slot corresponding to a
    /// single-byte transaction. The chip bus is 16 bits wide; at even
    /// address the high byte is "live", at odd address the low byte.
    fn update_bus_from_byte(&self, addr: u32, byte: u8) {
        let mut bus = self.last_bus_value.get();
        if addr & 1 == 0 {
            bus = (bus & 0x00FF) | (u16::from(byte) << 8);
        } else {
            bus = (bus & 0xFF00) | u16::from(byte);
        }
        self.last_bus_value.set(bus);
    }

    /// Direct chip-RAM byte read — bypasses OVL and does NOT update
    /// the floating bus. For test backdoor inspections and for DMA
    /// code paths that compose bytes manually; genuine DMA
    /// transactions should use `read_chip_ram_word` so the bus
    /// records the access.
    #[must_use]
    pub fn read_chip_ram_byte(&self, addr: u32) -> u8 {
        let addr = addr & 0xFF_FFFF;
        if (CHIP_RAM_DECODE_BASE..CHIP_RAM_DECODE_TOP).contains(&addr) {
            self.chip_ram[(addr & self.chip_ram_mask) as usize]
        } else {
            0
        }
    }

    /// Chip-RAM word read driven by Agnus DMA (Denise, Copper, …).
    /// Bypasses OVL and updates the floating bus — real DMA cycles
    /// drive the chip bus the same way a CPU read does.
    #[must_use]
    pub fn read_chip_ram_word(&self, addr: u32) -> u16 {
        // Agnus drives the chip-RAM bus, independently of CPU address decode.
        // Match the DMA write adapters and registered chipmem_agnus_wget.
        let addr = addr & 0x001F_FFFF;
        let hi = self.read_chip_ram_byte(addr);
        let lo = self.read_chip_ram_byte(addr.wrapping_add(1));
        let word = (u16::from(hi) << 8) | u16::from(lo);
        self.last_bus_value.set(word);
        word
    }

    /// Inspect one byte through the active memory map without driving the bus.
    #[must_use]
    pub fn peek_byte(&self, addr: u32) -> u8 {
        self.peek_byte_inner(addr).0
    }

    /// Inspect one big-endian word through the active memory map without
    /// driving the bus.
    #[must_use]
    pub fn peek_word(&self, addr: u32) -> u16 {
        let hi = self.peek_byte(addr);
        let lo = self.peek_byte(addr.wrapping_add(1));
        (u16::from(hi) << 8) | u16::from(lo)
    }

    /// Inspect one big-endian longword through the active memory map without
    /// driving the bus.
    #[must_use]
    pub fn peek_long(&self, addr: u32) -> u32 {
        let hi = self.peek_word(addr);
        let lo = self.peek_word(addr.wrapping_add(2));
        (u32::from(hi) << 16) | u32::from(lo)
    }

    /// Read one byte from the active memory map.
    #[must_use]
    pub fn read_byte(&self, addr: u32) -> u8 {
        let (byte, drives_bus) = self.peek_byte_inner(addr);
        if drives_bus {
            self.update_bus_from_byte(addr, byte);
        }
        byte
    }

    /// Whether chip or slow RAM answers a read of `addr`.
    #[must_use]
    pub fn reads_ram(&self, addr: u32) -> bool {
        self.peek_byte_inner(addr).1
    }

    /// The byte at `addr`, and whether reading it drives the chip bus. ROM is
    /// on the processor's side of the bus buffers, so it does not.
    fn peek_byte_inner(&self, addr: u32) -> (u8, bool) {
        let addr = addr & 0xFF_FFFF;

        // OVL routes low-memory READS to ROM when active.
        if self.overlay && (OVL_BASE..OVL_TOP).contains(&addr) {
            return (self.overlay_rom_byte(addr), false);
        }

        // Chip RAM, with incomplete address decode (Agnus 19-bit
        // address bus → addresses above 512K alias back).
        if (CHIP_RAM_DECODE_BASE..CHIP_RAM_DECODE_TOP).contains(&addr) {
            return (self.chip_ram[(addr & self.chip_ram_mask) as usize], true);
        }

        // Slow RAM (trapdoor) at $C00000, up to installed size.
        if addr >= SLOW_RAM_BASE && !self.slow_ram.is_empty() {
            let off = (addr - SLOW_RAM_BASE) as usize;
            if off < self.slow_ram.len() {
                return (self.slow_ram[off], true);
            }
        }

        // ROM at its anchor.
        if (ROM_BASE..ROM_TOP).contains(&addr) {
            return (self.rom_window_byte(addr), false);
        }

        // Extended ROM, where one is fitted. Below the Kickstart arm because
        // the two windows never overlap; above the open-bus fallback because
        // a fitted second ROM must answer rather than float.
        if let Some(ext) = &self.extended_rom
            && addr >= ext.base
            && addr < ext.base + 0x0008_0000
        {
            let off = ((addr - ext.base) & ext.mask) as usize;
            return (ext.rom[off], false);
        }

        // Unmapped read: no device responds, so the bus floats high.
        // Archive parity and the current autoconfig probe expect
        // absent devices to read back as open bus ($FF bytes / $FFFF
        // words), not as residue from the previous transfer. The A500's
        // empty expansion memory differs; the board handles that before it
        // gets here.
        (0xFF, false)
    }

    /// Fit a second ROM in the extended-ROM window at `base`.
    ///
    /// `base` comes from the machine, which knows its model — `$E00000` on
    /// the CD32 and for AROS m68k, `$F00000` on the CDTV. Gary must also be
    /// told to decode the window; fitting the image here alone leaves it
    /// unreachable, which is deliberate: the aperture and the chip that
    /// selects it are separate facts about the machine.
    ///
    /// Writes are ignored, as for any ROM.
    ///
    /// # Panics
    ///
    /// If the image is empty, not a power of two, or larger than the 512 KiB
    /// window — the same contract the Kickstart image is held to.
    pub fn install_extended_rom(&mut self, base: u32, image: Vec<u8>) {
        assert!(
            !image.is_empty() && image.len().is_power_of_two(),
            "extended ROM size must be a non-zero power of two; got {} bytes",
            image.len()
        );
        assert!(
            image.len() <= 0x0008_0000,
            "extended ROM must fit the 512 KiB window; got {} bytes",
            image.len()
        );
        let mask = (image.len() - 1) as u32;
        self.extended_rom = Some(ExtendedRom {
            rom: image,
            mask,
            base,
        });
    }

    /// Bytes of extended ROM fitted, or zero if the machine has none.
    #[must_use]
    pub fn extended_rom_size(&self) -> usize {
        self.extended_rom.as_ref().map_or(0, |ext| ext.rom.len())
    }

    /// Read one word (big-endian) from the active memory map.
    #[must_use]
    pub fn read_word(&self, addr: u32) -> u16 {
        let hi = self.read_byte(addr);
        let lo = self.read_byte(addr.wrapping_add(1));
        (u16::from(hi) << 8) | u16::from(lo)
    }

    /// Read one longword (big-endian) from the active memory map.
    #[must_use]
    pub fn read_long(&self, addr: u32) -> u32 {
        let hi = self.read_word(addr);
        let lo = self.read_word(addr.wrapping_add(2));
        (u32::from(hi) << 16) | u32::from(lo)
    }

    fn write_byte_inner(&mut self, addr: u32, val: u8) -> bool {
        let addr = addr & 0xFF_FFFF;

        // Chip-RAM writes always land — OVL only affects reads. The
        // 19-bit address mask aliases anything in the chip-RAM
        // decode range into the installed pool.
        if (CHIP_RAM_DECODE_BASE..CHIP_RAM_DECODE_TOP).contains(&addr) {
            self.update_bus_from_byte(addr, val);
            self.chip_ram[(addr & self.chip_ram_mask) as usize] = val;
            return true;
        }

        // Slow RAM at $C00000, up to installed size.
        if addr >= SLOW_RAM_BASE && !self.slow_ram.is_empty() {
            let off = (addr - SLOW_RAM_BASE) as usize;
            if off < self.slow_ram.len() {
                self.update_bus_from_byte(addr, val);
                self.slow_ram[off] = val;
                return true;
            }
        }

        if self.try_write_a1000_rom_window(addr, val) {
            return true;
        }

        // CIA / custom register / ROM / unmapped: silently drop.
        let _ = (CIA_BASE, CIA_TOP, CUSTOM_BASE, CUSTOM_TOP, val);
        false
    }

    /// Write one byte through the active memory map.
    pub fn write_byte(&mut self, addr: u32, val: u8) {
        let _ = self.write_byte_inner(addr, val);
    }

    /// Write one word (big-endian) through the active memory map.
    pub fn write_word(&mut self, addr: u32, val: u16) {
        if self.try_write_a1000_rom_window_word(addr & 0xFF_FFFF, val) {
            return;
        }
        let hi_mapped = self.write_byte_inner(addr, (val >> 8) as u8);
        let lo_mapped = self.write_byte_inner(addr.wrapping_add(1), val as u8);
        if hi_mapped || lo_mapped {
            // Full word is what the bus saw at cycle end.
            self.last_bus_value.set(val);
        }
    }

    fn overlay_rom_byte(&self, addr: u32) -> u8 {
        match &self.rom {
            RomRegion::Standard { rom, rom_mask } => rom[(addr & rom_mask) as usize],
            RomRegion::A1000 {
                boot_rom,
                boot_rom_mask,
                wom,
                wom_mask,
                boot_rom_visible,
                ..
            } => {
                if *boot_rom_visible {
                    boot_rom[(addr & boot_rom_mask) as usize]
                } else {
                    wom[(addr & wom_mask) as usize]
                }
            }
        }
    }

    fn rom_window_byte(&self, addr: u32) -> u8 {
        match &self.rom {
            RomRegion::Standard { rom, rom_mask } => rom[(addr & rom_mask) as usize],
            RomRegion::A1000 {
                boot_rom,
                boot_rom_mask,
                wom,
                wom_mask,
                boot_rom_visible,
                ..
            } => {
                if *boot_rom_visible && addr < A1000_BOOT_ROM_TOP {
                    boot_rom[(addr & boot_rom_mask) as usize]
                } else {
                    wom[(addr & wom_mask) as usize]
                }
            }
        }
    }

    fn try_write_a1000_rom_window(&mut self, addr: u32, val: u8) -> bool {
        let RomRegion::A1000 {
            wom,
            wom_mask,
            boot_rom_visible,
            wom_locked,
            ..
        } = &mut self.rom
        else {
            return false;
        };

        if !(ROM_BASE..ROM_TOP).contains(&addr) {
            return false;
        }

        if *wom_locked {
            return true;
        }

        if *boot_rom_visible && addr < A1000_BOOT_ROM_TOP {
            *boot_rom_visible = false;
            *wom_locked = true;
            return true;
        }

        let wom_index = (addr & *wom_mask) as usize;
        wom[wom_index] = val;

        true
    }

    fn try_write_a1000_rom_window_word(&mut self, addr: u32, val: u16) -> bool {
        let RomRegion::A1000 {
            wom,
            wom_mask,
            boot_rom_visible,
            wom_locked,
            ..
        } = &mut self.rom
        else {
            return false;
        };

        if !(ROM_BASE..ROM_TOP).contains(&addr)
            || !(ROM_BASE..ROM_TOP).contains(&addr.wrapping_add(1))
        {
            return false;
        }

        if *wom_locked {
            return true;
        }

        if *boot_rom_visible && addr < A1000_BOOT_ROM_TOP {
            *boot_rom_visible = false;
            *wom_locked = true;
            return true;
        }

        let hi_index = (addr & *wom_mask) as usize;
        let lo_index = (addr.wrapping_add(1) & *wom_mask) as usize;
        wom[hi_index] = (val >> 8) as u8;
        wom[lo_index] = val as u8;

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 256 * 1024];
        rom[0] = 0xDE;
        rom[1] = 0xAD;
        rom[2] = 0xBE;
        rom[3] = 0xEF;
        rom[4] = 0xCA;
        rom[5] = 0xFE;
        rom[6] = 0xBA;
        rom[7] = 0xBE;
        rom
    }

    #[test]
    fn ovl_maps_rom_at_zero_for_reads() {
        let mem = Memory::new(test_rom());
        assert!(mem.overlay());
        assert_eq!(mem.read_long(0x000000), 0xDEAD_BEEF);
        assert_eq!(mem.read_long(0x000004), 0xCAFE_BABE);
    }

    #[test]
    fn writes_to_low_memory_land_in_chip_ram_even_when_ovl_is_on() {
        let mut mem = Memory::new(test_rom());
        assert!(mem.overlay());
        mem.write_word(0x100, 0x1234);
        // Public read goes through OVL → returns ROM (not the value
        // we just wrote).
        assert_eq!(mem.read_word(0x100), 0x0000);
        // Direct chip-RAM read confirms the write landed.
        assert_eq!(mem.read_chip_ram_byte(0x100), 0x12);
        assert_eq!(mem.read_chip_ram_byte(0x101), 0x34);
    }

    #[test]
    fn odd_chip_ram_word_read_starts_at_the_requested_byte() {
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_byte(0x100, 0xA5);
        mem.write_byte(0x101, 0x12);
        mem.write_byte(0x102, 0x34);
        mem.write_byte(0x103, 0x5A);

        assert_eq!(mem.read_word(0x101), 0x1234);
        assert_eq!(mem.read_chip_ram_byte(0x100), 0xA5);
        assert_eq!(mem.read_chip_ram_byte(0x103), 0x5A);
    }

    #[test]
    fn odd_chip_ram_long_read_starts_at_the_requested_byte() {
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_byte(0x100, 0xA5);
        mem.write_byte(0x101, 0x12);
        mem.write_byte(0x102, 0x34);
        mem.write_byte(0x103, 0x56);
        mem.write_byte(0x104, 0x78);
        mem.write_byte(0x105, 0x5A);

        assert_eq!(mem.read_long(0x101), 0x1234_5678);
        assert_eq!(mem.read_chip_ram_byte(0x100), 0xA5);
        assert_eq!(mem.read_chip_ram_byte(0x105), 0x5A);
    }

    #[test]
    fn odd_chip_ram_word_write_preserves_surrounding_bytes() {
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_byte(0x100, 0xA5);
        mem.write_byte(0x101, 0);
        mem.write_byte(0x102, 0);
        mem.write_byte(0x103, 0x5A);

        mem.write_word(0x101, 0x1234);

        assert_eq!(mem.read_chip_ram_byte(0x100), 0xA5);
        assert_eq!(mem.read_chip_ram_byte(0x101), 0x12);
        assert_eq!(mem.read_chip_ram_byte(0x102), 0x34);
        assert_eq!(mem.read_chip_ram_byte(0x103), 0x5A);
    }

    #[test]
    fn rom_anchored_at_high_address() {
        let mem = Memory::new(test_rom());
        assert_eq!(mem.read_long(0xFC_0000), 0xDEAD_BEEF);
    }

    #[test]
    fn rom_mirrors_to_fill_512k_window() {
        let mem = Memory::new(test_rom());
        assert_eq!(mem.read_long(0xF8_0000), 0xDEAD_BEEF);
    }

    #[test]
    fn unmapped_reads_return_open_bus_ff() {
        let mut mem = Memory::new(test_rom());
        assert_eq!(mem.read_word(0xC0_0000), 0xFFFF);
        mem.write_word(0x0000_0100, 0xBEEF);
        assert_eq!(mem.last_bus_value(), 0xBEEF);
        // A ROM read stays on the processor's side of the bus buffers.
        assert_eq!(mem.read_long(0x00FC_0000), 0xDEAD_BEEF);
        assert_eq!(mem.read_word(0x00FC_0000), 0xDEAD);
        assert_eq!(mem.last_bus_value(), 0xBEEF);
        // Unmapped reads stay at open bus.
        assert_eq!(mem.read_word(0xA0_0000), 0xFFFF);
        // Dropped writes do not change that.
        mem.write_word(0x00E0_0000, 0x1234);
        assert_eq!(mem.read_word(0xE0_0000), 0xFFFF);
    }

    #[test]
    fn cia_and_custom_writes_via_memory_are_silent() {
        // Memory writes to CIA / custom address ranges don't mutate
        // any backing store — they just drop. (Real CIA and custom
        // writes go through the machine layer's service_cpu_bus,
        // which dispatches to the actual chipset. Direct Memory
        // writes are only hit by test backdoors and test that the
        // drop path works.)
        let mut mem = Memory::new(test_rom());
        mem.write_word(0x00_0100, 0x1234);
        mem.write_word(0x00BFE001, 0x0203);
        mem.write_word(0x00DFF09A, 0x7FFF);
        // The dropped writes must not disturb the prior mapped value.
        assert_eq!(mem.last_bus_value(), 0x1234);
        assert_eq!(mem.read_word(0x00BFE000), 0xFFFF);
    }

    #[test]
    fn dropped_write_cannot_fake_extra_slow_ram() {
        let mut mem = Memory::new_with_slow_ram(test_rom(), 512 * 1024);
        mem.set_overlay(false);
        mem.write_word(0x0000_0100, 0x55AA);
        assert_eq!(mem.last_bus_value(), 0x55AA);

        // A501-style 512K trapdoor ends at $C7FFFF. The next 256K
        // probe block ($C80000+) must not read back a just-written
        // test pattern from floating-bus residue.
        mem.write_word(0x00C8_F09A, 0x3FFF);
        assert_eq!(mem.read_word(0x00C8_F09A), 0xFFFF);
    }

    #[test]
    fn dma_word_read_updates_floating_bus() {
        // read_chip_ram_word represents Agnus DMA fetches (Denise /
        // Copper). It bypasses OVL and leaves the fetched word in the
        // tracked last-bus state, but absent devices still read back
        // as open bus ($FFFF) rather than residual data.
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_word(0x0000_0200, 0xCAFE);
        let word = mem.read_chip_ram_word(0x0000_0200);
        assert_eq!(word, 0xCAFE);
        assert_eq!(mem.last_bus_value(), 0xCAFE);
        assert_eq!(mem.read_word(0x00A0_0000), 0xFFFF);
    }

    #[test]
    fn dma_reads_agree_with_dma_writes_after_address_wrap() {
        use crate::board::ChipRamBus;
        use emu198x_commodore_agnus_ocs::BlitterBus;

        for chip_bytes in [256 * 1024, 512 * 1024, 1024 * 1024, 2048 * 1024] {
            let mut mem = Memory::new_with_ram(test_rom(), chip_bytes, 0);
            mem.set_overlay(false);
            for address in [0x0020_0100, 0x0040_0100, 0x00C0_0100, 0x00DF_F100] {
                let mut dma = ChipRamBus(&mut mem);
                dma.write_word(address, 0xCAFE);
                assert_eq!(
                    dma.read_word(address),
                    0xCAFE,
                    "DMA read and write must see the same chip address at {address:#x}"
                );
                assert_eq!(mem.read_word(address & 0x001f_fffe), 0xCAFE);
                assert_eq!(mem.read_word(address), 0xFFFF, "CPU decode stays separate");
                assert_eq!(mem.read_chip_ram_word(address), 0xCAFE);
                assert_eq!(mem.last_bus_value(), 0xCAFE);
            }
        }
    }

    #[test]
    fn chip_ram_sizes_cover_all_agnus_variants() {
        assert!(is_valid_chip_ram_size(256 * 1024));
        assert!(is_valid_chip_ram_size(512 * 1024));
        assert!(is_valid_chip_ram_size(1024 * 1024));
        assert!(is_valid_chip_ram_size(2048 * 1024));
        assert!(!is_valid_chip_ram_size(128 * 1024));
        assert!(!is_valid_chip_ram_size(3 * 512 * 1024));
        assert!(!is_valid_chip_ram_size(4096 * 1024));
    }

    #[test]
    fn slow_ram_sizes_match_a501_family() {
        assert!(is_valid_slow_ram_size(0));
        assert!(is_valid_slow_ram_size(256 * 1024));
        assert!(is_valid_slow_ram_size(512 * 1024));
        assert!(is_valid_slow_ram_size(1024 * 1024));
        assert!(is_valid_slow_ram_size(1536 * 1024));
        assert!(!is_valid_slow_ram_size(2048 * 1024));
    }

    #[test]
    fn new_with_ram_installs_requested_chip_size() {
        let mem = Memory::new_with_ram(test_rom(), 1024 * 1024, 0);
        assert_eq!(mem.chip_ram_size(), 1024 * 1024);
        assert_eq!(mem.slow_ram_size(), 0);
    }

    #[test]
    fn standard_memory_peeks_follow_active_mappings_without_driving_bus() {
        let mut mem = Memory::new_with_ram(test_rom(), 512 * 1024, 512 * 1024);
        mem.write_word(0x0000_0100, 0x1234);
        mem.write_word(0x00C0_0000, 0x5678);
        mem.set_last_bus_value(0xA55A);

        assert_eq!(mem.peek_byte(0x0000_0000), 0xDE);
        assert_eq!(mem.peek_word(0x0000_0002), 0xBEEF);
        assert_eq!(mem.peek_long(0x0000_0004), 0xCAFE_BABE);
        assert_eq!(mem.peek_long(0x00F8_0000), 0xDEAD_BEEF);
        assert_eq!(mem.last_bus_value(), 0xA55A);

        mem.set_overlay(false);
        assert_eq!(mem.peek_word(0x0000_0100), 0x1234);
        assert_eq!(mem.peek_word(0x00C0_0000), 0x5678);
        assert_eq!(mem.peek_word(0x00A0_0000), 0xFFFF);
        assert_eq!(mem.last_bus_value(), 0xA55A);
    }

    #[test]
    fn chip_ram_reads_drive_the_bus_and_peeks_do_not() {
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_word(0x0000_0000, 0xDEAD);
        mem.write_word(0x0000_0002, 0xBEEF);
        mem.set_last_bus_value(0x1357);

        assert_eq!(mem.peek_long(0x0000_0000), 0xDEAD_BEEF);
        assert_eq!(mem.last_bus_value(), 0x1357);

        assert_eq!(mem.read_byte(0x0000_0000), 0xDE);
        assert_eq!(mem.last_bus_value(), 0xDE57);
        assert_eq!(mem.read_word(0x0000_0000), 0xDEAD);
        assert_eq!(mem.last_bus_value(), 0xDEAD);
        assert_eq!(mem.read_long(0x0000_0000), 0xDEAD_BEEF);
        assert_eq!(mem.last_bus_value(), 0xBEEF);
    }

    #[test]
    fn no_extended_rom_is_fitted_by_default() {
        let mem = Memory::new(vec![0xAA; 256 * 1024]);
        assert_eq!(mem.extended_rom_size(), 0);
        // Open bus, not zeroes: nothing answers at the window.
        assert_eq!(mem.read_byte(0x00E0_0000), 0xFF);
    }

    #[test]
    fn an_extended_rom_answers_in_its_window_and_mirrors() {
        let mut mem = Memory::new(vec![0xAA; 256 * 1024]);
        let mut image = vec![0x00u8; 64 * 1024];
        image[0] = 0x11;
        image[0xFFFF] = 0x22;
        mem.install_extended_rom(0x00E0_0000, image);

        assert_eq!(mem.extended_rom_size(), 64 * 1024);
        assert_eq!(mem.read_byte(0x00E0_0000), 0x11);
        assert_eq!(mem.read_byte(0x00E0_FFFF), 0x22);
        // A short image mirrors through the 512 KiB window, as the
        // Kickstart does, rather than reading open bus past its end.
        assert_eq!(mem.read_byte(0x00E1_0000), 0x11);
        assert_eq!(mem.read_byte(0x00E7_FFFF), 0x22);
        // And it claims nothing outside the window.
        assert_eq!(mem.read_byte(0x00E8_0000), 0xFF);
    }

    #[test]
    fn writes_to_an_extended_rom_are_ignored() {
        let mut mem = Memory::new(vec![0xAA; 256 * 1024]);
        mem.install_extended_rom(0x00E0_0000, vec![0x5A; 64 * 1024]);
        mem.write_word(0x00E0_0000, 0xCAFE);
        assert_eq!(mem.read_byte(0x00E0_0000), 0x5A, "ROM writes are ignored");
    }

    #[test]
    fn an_extended_rom_survives_a_snapshot_round_trip() {
        let mut mem = Memory::new(vec![0xAA; 256 * 1024]);
        let mut image = vec![0x00u8; 64 * 1024];
        image[0x1234] = 0x99;
        mem.install_extended_rom(0x00E0_0000, image);

        let encoded = postcard::to_allocvec(&mem).expect("serialize memory");
        let restored: Memory = postcard::from_bytes(&encoded).expect("deserialize memory");

        assert_eq!(restored.extended_rom_size(), 64 * 1024);
        assert_eq!(restored.read_byte(0x00E0_1234), 0x99);
    }

    #[test]
    fn standard_memory_diagnostic_snapshot_exposes_topology_without_payload() {
        let mem = Memory::new_with_ram(test_rom(), 1024 * 1024, 512 * 1024);
        mem.set_last_bus_value(0xCAFE);

        let snapshot = mem.diagnostic_snapshot();
        let expected = MemoryDiagnosticSnapshot {
            chip_ram: MemoryRegionDiagnosticSnapshot {
                size_bytes: 1024 * 1024,
                address_mask: 0x0F_FFFF,
            },
            slow_ram_size_bytes: 512 * 1024,
            rom: MemoryRomDiagnosticSnapshot {
                kind: MemoryRomKind::Standard,
                standard: Some(MemoryRegionDiagnosticSnapshot {
                    size_bytes: 256 * 1024,
                    address_mask: 0x03_FFFF,
                }),
                a1000: None,
            },
            overlay: true,
            floating_bus_word: 0xCAFE,
        };
        assert_eq!(snapshot, expected);

        let encoded = postcard::to_allocvec(&snapshot).expect("serialize memory diagnostics");
        let restored: MemoryDiagnosticSnapshot =
            postcard::from_bytes(&encoded).expect("deserialize memory diagnostics");
        assert_eq!(restored, snapshot);
    }

    #[test]
    fn chip_ram_1m_decodes_full_range_without_aliasing() {
        // With 1 MiB of chip RAM installed, writes at $0000 and
        // $80000 must land in distinct bytes (no 19-bit aliasing).
        let mut mem = Memory::new_with_ram(test_rom(), 1024 * 1024, 0);
        mem.set_overlay(false);
        mem.write_byte(0x0000_0000, 0x11);
        mem.write_byte(0x0008_0000, 0x22);
        assert_eq!(mem.read_chip_ram_byte(0x0000_0000), 0x11);
        assert_eq!(mem.read_chip_ram_byte(0x0008_0000), 0x22);
    }

    #[test]
    fn chip_ram_512k_still_aliases_at_eighty_k_boundary() {
        // Stock 512 KiB config: $80000 wraps back to $0.
        let mut mem = Memory::new_with_ram(test_rom(), 512 * 1024, 0);
        mem.set_overlay(false);
        mem.write_byte(0x0000_0000, 0x33);
        assert_eq!(mem.read_chip_ram_byte(0x0008_0000), 0x33);
    }

    #[test]
    #[should_panic(expected = "chip-RAM size must be")]
    fn invalid_chip_ram_size_panics() {
        let _ = Memory::new_with_ram(test_rom(), 128 * 1024, 0);
    }

    #[test]
    #[should_panic(expected = "slow-RAM size must be")]
    fn invalid_slow_ram_size_panics() {
        let _ = Memory::new_with_ram(test_rom(), 512 * 1024, 768 * 1024);
    }

    #[test]
    fn read_chip_ram_byte_is_silent_backdoor() {
        // read_chip_ram_byte is a test-/internal-only peek that does
        // NOT drive the bus. Verifies we don't accidentally corrupt
        // the floating bus state when inspecting chip-RAM contents.
        let mut mem = Memory::new(test_rom());
        mem.set_overlay(false);
        mem.write_word(0x0000_0400, 0x1111);
        // Note the bus now holds $1111.
        assert_eq!(mem.last_bus_value(), 0x1111);
        // Backdoor read — bus stays unchanged.
        let _ = mem.read_chip_ram_byte(0x0000_0400);
        assert_eq!(mem.last_bus_value(), 0x1111);
    }

    fn test_boot_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 64 * 1024];
        rom[0] = 0xAA;
        rom[1] = 0x55;
        rom[2] = 0x12;
        rom[3] = 0x34;
        rom
    }

    #[test]
    fn a1000_bootstrap_reads_boot_rom_before_switch() {
        let mem = Memory::new_a1000_bootstrap_with_ram(test_boot_rom(), 256 * 1024, 0);
        assert!(mem.a1000_boot_rom_visible());
        assert!(!mem.a1000_wom_locked());
        assert_eq!(mem.read_word(0x00F8_0000), 0xAA55);
        assert_eq!(mem.read_word(0x00FC_0000), 0x0000);
        assert_eq!(mem.read_word(0x0000_0000), 0xAA55);
    }

    #[test]
    fn a1000_wom_is_writable_before_switch() {
        let mut mem = Memory::new_a1000_bootstrap_with_ram(test_boot_rom(), 256 * 1024, 0);
        mem.write_word(0x00FC_0000, 0xCAFE);
        assert!(mem.a1000_boot_rom_visible());
        assert!(!mem.a1000_wom_locked());
        assert_eq!(mem.read_word(0x00FC_0000), 0xCAFE);
        assert_eq!(mem.read_word(0x00F8_0000), 0xAA55);
    }

    #[test]
    fn a1000_peeks_follow_boot_rom_and_wom_without_driving_bus() {
        let mut mem = Memory::new_a1000_bootstrap_with_ram(test_boot_rom(), 256 * 1024, 0);
        mem.write_word(0x00FC_0000, 0xCAFE);
        mem.set_last_bus_value(0x5AA5);

        assert_eq!(mem.peek_long(0x0000_0000), 0xAA55_1234);
        assert_eq!(mem.peek_word(0x00F8_0000), 0xAA55);
        assert_eq!(mem.peek_word(0x00FC_0000), 0xCAFE);
        assert_eq!(mem.last_bus_value(), 0x5AA5);

        mem.write_word(0x00F8_0000, 0xBEEF);
        assert!(!mem.a1000_boot_rom_visible());
        assert!(mem.a1000_wom_locked());
        mem.set_last_bus_value(0xA55A);

        assert_eq!(mem.peek_word(0x0000_0000), 0xCAFE);
        assert_eq!(mem.peek_word(0x00F8_0000), 0xCAFE);
        assert_eq!(mem.peek_word(0x00FC_0000), 0xCAFE);
        assert_eq!(mem.last_bus_value(), 0xA55A);
    }

    #[test]
    fn a1000_memory_diagnostic_snapshot_exposes_both_rom_regions() {
        let mut mem = Memory::new_a1000_bootstrap_with_ram(test_boot_rom(), 256 * 1024, 0);
        mem.write_word(0x00F8_0000, 0xBEEF);
        mem.set_overlay(false);
        mem.set_last_bus_value(0x1234);

        let snapshot = mem.diagnostic_snapshot();
        let expected = MemoryDiagnosticSnapshot {
            chip_ram: MemoryRegionDiagnosticSnapshot {
                size_bytes: 256 * 1024,
                address_mask: 0x03_FFFF,
            },
            slow_ram_size_bytes: 0,
            rom: MemoryRomDiagnosticSnapshot {
                kind: MemoryRomKind::A1000,
                standard: None,
                a1000: Some(A1000RomDiagnosticSnapshot {
                    boot_rom: MemoryRegionDiagnosticSnapshot {
                        size_bytes: 64 * 1024,
                        address_mask: 0x00_FFFF,
                    },
                    wom: MemoryRegionDiagnosticSnapshot {
                        size_bytes: 256 * 1024,
                        address_mask: 0x03_FFFF,
                    },
                    boot_rom_visible: false,
                    wom_locked: true,
                }),
            },
            overlay: false,
            floating_bus_word: 0x1234,
        };
        assert_eq!(snapshot, expected);

        let encoded = postcard::to_allocvec(&snapshot).expect("serialize memory diagnostics");
        let restored: MemoryDiagnosticSnapshot =
            postcard::from_bytes(&encoded).expect("deserialize memory diagnostics");
        assert_eq!(restored, snapshot);
    }

    #[test]
    fn a1000_write_to_boot_rom_range_switches_to_locked_wom() {
        let mut mem = Memory::new_a1000_bootstrap_with_ram(test_boot_rom(), 256 * 1024, 0);
        mem.write_word(0x00FC_0002, 0xCAFE);
        mem.write_word(0x00F8_0000, 0xBEEF);
        assert!(!mem.a1000_boot_rom_visible());
        assert!(mem.a1000_wom_locked());
        assert_eq!(mem.read_word(0x00F8_0000), 0x0000);
        assert_eq!(mem.read_word(0x00FC_0000), 0x0000);
        assert_eq!(mem.read_word(0x00FC_0002), 0xCAFE);
        assert_eq!(mem.read_word(0x0000_0000), 0x0000);

        mem.write_word(0x00FC_0000, 0x1234);
        assert_eq!(mem.read_word(0x00FC_0000), 0x0000);
    }
}
