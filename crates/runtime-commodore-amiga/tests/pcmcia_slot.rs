//! The PCMCIA slot of the A600 and A1200, driven by guest code.
//!
//! A small original ROM makes each access on the machine's own processor, and
//! a scripted card records what reached it. No Commodore ROM is needed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use common_commodore_amiga::RamCard;
use emu198x_commodore_gayle::{
    CompactFlashCard, GayleDiagnosticSnapshot, PcmciaCard, PcmciaCardStatus, PcmciaSpace,
};
use emu198x_shell::{MachineCore, ResetKind};
use runtime_commodore_amiga::{AmigaA600PalRuntime, AmigaA1200PalRuntime, AmigaConfig, Model};

const CARD_STATUS: u32 = 0x00DA_8000;
const INTERRUPT_REQUEST: u32 = 0x00DA_9000;
const INTERRUPT_ENABLE: u32 = 0x00DA_A000;
const INTENA: u32 = 0x00DF_F09A;
const INTREQ: u32 = 0x00DF_F09C;

const CCDET: u8 = 0x40;
const BSY: u8 = 0x04;
const BSY_LEVEL_6: u8 = 0x01;
const DISABLE: u8 = 0x01;

const PORTS: u16 = 0x0008;
const EXTER: u16 = 0x2000;

/// Where the guest leaves what it read, and its interrupt counts.
const RESULTS: u32 = 0x0001_0000;
const LEVEL_2_COUNT: u32 = 0x0001_1000;
const LEVEL_6_COUNT: u32 = 0x0001_1002;
const LEVEL_2_HANDLER: u32 = 0x00F8_0400;
const LEVEL_6_HANDLER: u32 = 0x00F8_0500;

// ---------- the scripted card ----------

use PcmciaSpace::{AttributeMemory, CommonMemory, Io};

const fn index(space: PcmciaSpace) -> u8 {
    match space {
        CommonMemory => 0,
        AttributeMemory => 1,
        Io => 2,
    }
}

/// One access as the card saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Read(u8, u32, u8),
    Write(u8, u32, u8),
    Reset(bool),
}

#[derive(Default)]
struct Script {
    status: PcmciaCardStatus,
    bytes: BTreeMap<(u8, u32), u8>,
    log: Vec<Seen>,
}

#[derive(Clone, Default)]
struct ScriptedCard(Arc<Mutex<Script>>);

impl ScriptedCard {
    fn inserted() -> Self {
        let card = Self::default();
        card.script().status.card_detected = true;
        card
    }
    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().expect("one thread uses the card")
    }
    fn set_irq(&self, asserted: bool) {
        self.script().status.irq_pending = asserted;
    }
    fn take_log(&self) -> Vec<Seen> {
        std::mem::take(&mut self.script().log)
    }
}

impl PcmciaCard for ScriptedCard {
    fn status(&self) -> PcmciaCardStatus {
        self.script().status
    }
    fn read_byte(&self, space: PcmciaSpace, offset: u32) -> u8 {
        let mut script = self.script();
        let key = (index(space), offset);
        let value = script.bytes.get(&key).copied().unwrap_or(0);
        script.log.push(Seen::Read(key.0, key.1, value));
        value
    }
    fn write_byte(&mut self, space: PcmciaSpace, offset: u32, val: u8) {
        let mut script = self.script();
        script.bytes.insert((index(space), offset), val);
        script.log.push(Seen::Write(index(space), offset, val));
    }
    fn set_reset(&mut self, asserted: bool) {
        self.script().log.push(Seen::Reset(asserted));
    }
}

// ---------- the guest ----------

/// A ROM built one instruction at a time. It runs on a 68000 and a 68020.
struct Guest(Vec<u16>);

impl Guest {
    /// Leave the reset overlay, so that chip RAM answers at zero.
    fn new() -> Self {
        Self(Vec::new())
            .write_byte(0x00BF_E201, 3)
            .write_byte(0x00BF_E001, 2)
    }
    fn op(mut self, words: &[u16], addresses: &[u32]) -> Self {
        self.0.extend_from_slice(words);
        for address in addresses {
            self.0.extend([(address >> 16) as u16, *address as u16]);
        }
        self
    }
    fn write_byte(self, to: u32, value: u8) -> Self {
        self.op(&[0x13FC, u16::from(value)], &[to])
    }
    fn write_word(self, to: u32, value: u16) -> Self {
        self.op(&[0x33FC, value], &[to])
    }
    fn write_long(self, to: u32, value: u32) -> Self {
        self.op(&[0x23FC], &[value, to])
    }
    fn copy_byte(self, from: u32, to: u32) -> Self {
        self.op(&[0x13F9], &[from, to])
    }
    fn copy_word(self, from: u32, to: u32) -> Self {
        self.op(&[0x33F9], &[from, to])
    }
    fn copy_long(self, from: u32, to: u32) -> Self {
        self.op(&[0x23F9], &[from, to])
    }

    /// Count level 2 and level 6 interrupts. Each handler clears Gayle's
    /// change bits with `acknowledge`, then Paula's request.
    fn with_handlers(self, acknowledge: u8) -> Vec<u8> {
        let handler = |count: u32, request: u16| {
            Self(Vec::new())
                .op(&[0x5279], &[count]) // ADDQ.W #1,count
                .write_byte(INTERRUPT_REQUEST, acknowledge)
                .write_word(INTREQ, request)
                .op(&[0x4E73], &[]) // RTE
                .0
        };
        let main = self
            .write_long(0x68, LEVEL_2_HANDLER)
            .write_long(0x78, LEVEL_6_HANDLER)
            .write_word(INTENA, 0xC000 | PORTS | EXTER)
            .op(&[0x46FC, 0x2000], &[]) // MOVE.W #$2000,SR
            .finish();
        rom(&[
            (0x0008, main),
            (0x0400, handler(LEVEL_2_COUNT, PORTS)),
            (0x0500, handler(LEVEL_6_COUNT, EXTER)),
        ])
    }

    fn finish(mut self) -> Vec<u16> {
        self.0.push(0x60FE); // BRA.S *
        self.0
    }
    fn build(self) -> Vec<u8> {
        rom(&[(0x0008, self.finish())])
    }
}

fn rom(parts: &[(usize, Vec<u16>)]) -> Vec<u8> {
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x0008_0000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008_u32.to_be_bytes());
    for (at, words) in parts {
        for (offset, word) in words.iter().enumerate() {
            rom[at + offset * 2..][..2].copy_from_slice(&word.to_be_bytes());
        }
    }
    rom
}

// ---------- the two boards ----------

trait SlotMachine: MachineCore + Sized {
    const MODEL: Model;
    fn with(config: AmigaConfig, rom: Vec<u8>) -> Self;
    /// What Gayle answers at its identification port.
    const IDENTITY: u8;
    fn insert(&mut self, card: &ScriptedCard);
    fn insert_ram(&mut self, card: RamCard);
    fn ram_card(&self) -> Option<&RamCard>;
    /// What a save holds about the slot, as bytes.
    fn saved_slot(&self) -> Vec<u8>;
    fn insert_flash(&mut self, card: CompactFlashCard);
    fn flash(&self) -> Option<&CompactFlashCard>;
    fn remove(&mut self);
    fn step(&mut self, ticks: u32);
    fn poke_word(&mut self, addr: u32, value: u16);
    fn poke_byte(&mut self, addr: u32, value: u8);
    fn peek_word(&self, addr: u32) -> u16;
    fn intreq(&self) -> u16;
    fn gayle(&self) -> GayleDiagnosticSnapshot;

    fn boot(rom: Vec<u8>) -> Self {
        Self::with(Self::MODEL.config(), rom)
    }
    fn counts(&self) -> (u16, u16) {
        (self.peek_word(LEVEL_2_COUNT), self.peek_word(LEVEL_6_COUNT))
    }
    fn change_bits(&self) -> u8 {
        self.gayle().registers.interrupt_request
    }
}

macro_rules! slot_machine {
    ($runtime:ty, $model:expr, $identity:expr, $insert:expr) => {
        impl SlotMachine for $runtime {
            const MODEL: Model = $model;
            const IDENTITY: u8 = $identity;
            fn with(config: AmigaConfig, rom: Vec<u8>) -> Self {
                Self::with_config(config, rom).expect("build the machine")
            }
            fn insert(&mut self, card: &ScriptedCard) {
                let insert: fn(&mut Self, ScriptedCard) = $insert;
                insert(self, card.clone());
            }
            fn insert_ram(&mut self, card: RamCard) {
                let _ = self.machine_mut().insert_ram_card(card);
                assert!(self.ram_card().is_some());
            }
            fn ram_card(&self) -> Option<&RamCard> {
                self.machine().ram_card()
            }
            fn saved_slot(&self) -> Vec<u8> {
                let slot = self.machine().save_pcmcia_slot().expect("a card");
                postcard::to_allocvec(&slot).expect("encode")
            }
            fn insert_flash(&mut self, card: CompactFlashCard) {
                let _ = self.machine_mut().insert_compact_flash(card);
                assert!(self.flash().is_some());
            }
            fn flash(&self) -> Option<&CompactFlashCard> {
                self.machine().compact_flash()
            }
            fn remove(&mut self) {
                assert!(self.machine_mut().remove_pcmcia_card().is_some());
            }
            fn step(&mut self, ticks: u32) {
                for _ in 0..ticks {
                    self.machine_mut().tick();
                }
            }
            fn poke_word(&mut self, addr: u32, value: u16) {
                self.machine_mut().poke_word(addr, value);
            }
            fn poke_byte(&mut self, addr: u32, value: u8) {
                self.machine_mut().poke_byte(addr, value);
            }
            fn peek_word(&self, addr: u32) -> u16 {
                self.machine().read_word(addr)
            }
            fn intreq(&self) -> u16 {
                self.machine().paula().intreq()
            }
            fn gayle(&self) -> GayleDiagnosticSnapshot {
                Option::from(self.machine().gayle_diagnostic_snapshot()).expect("Gayle is fitted")
            }
        }
    };
}
slot_machine!(
    AmigaA600PalRuntime,
    Model::A600EcsPal,
    0xD0,
    |runtime, card| {
        let slot = runtime.machine_mut().insert_pcmcia_card(Box::new(card));
        assert!(slot.is_ok(), "an A600 has a slot");
    }
);
slot_machine!(
    AmigaA1200PalRuntime,
    Model::A1200AgaPal,
    0xD1,
    |runtime, card| {
        runtime.machine_mut().insert_pcmcia_card(Box::new(card));
    }
);

/// Run each named check on both boards.
macro_rules! on_both_boards {
    ($($name:ident)*) => {
        mod a600 {
            $(#[test] fn $name() { super::$name::<super::AmigaA600PalRuntime>(); })*
        }
        mod a1200 {
            $(#[test] fn $name() { super::$name::<super::AmigaA1200PalRuntime>(); })*
        }
    };
}
on_both_boards! {
    each_window_reaches_its_card_space_in_bytes_words_and_longs
    the_windows_stop_at_their_edges
    the_card_hides_the_cia_mirrors_in_its_windows
    an_empty_or_disabled_slot_leaves_the_bus_alone
    the_reset_window_holds_the_card_until_it_is_read
    fast_ram_answers_ahead_of_common_memory_only
    insertion_and_removal_interrupt_at_level_6
    the_card_interrupt_takes_the_level_software_chose
    a_masked_change_waits_for_its_enable
    a_change_left_set_in_gayle_interrupts_again
    a_cold_reset_keeps_the_card_and_clears_the_registers
    the_reset_instruction_clears_gayle
    the_reset_instruction_releases_a_card_held_in_reset
    a_save_keeps_an_outstanding_card_interrupt
    a_save_keeps_the_slot_in_reset
    loading_over_a_different_slot_is_a_card_change
    the_guest_writes_a_ram_card_unless_it_is_protected
    gayle_identifies_itself_when_a_card_is_in
    a_save_holds_a_ram_card_and_its_contents
    a_ram_card_never_looks_busy
    a_save_from_when_a_ram_card_looked_busy_raises_no_interrupt
    a_save_keeps_the_place_in_the_identification
    a_version_88_save_still_loads
    a_save_with_an_impossible_card_is_refused
    a_cold_reset_keeps_what_a_ram_card_holds
    the_guest_configures_a_compact_flash_card_and_reads_a_sector
    a_finished_compact_flash_command_interrupts
    card_reset_undoes_the_compact_flash_configuration
    the_guest_writes_a_compact_flash_card_unless_it_is_protected
    a_save_holds_a_compact_flash_card_in_the_middle_of_a_read
    a_save_with_an_impossible_compact_flash_card_is_refused
    a_cold_reset_keeps_what_a_compact_flash_card_holds
}

// ---------- the windows ----------

fn each_window_reaches_its_card_space_in_bytes_words_and_longs<M: SlotMachine>() {
    for (base, space) in [
        (0x0060_0000, CommonMemory),
        (0x00A0_0000, AttributeMemory),
        (0x00A2_0000, Io),
    ] {
        let mut machine = M::boot(
            Guest::new()
                .write_word(base + 0x100, 0x1234)
                .write_byte(base + 0x102, 0x56)
                .write_byte(base + 0x103, 0x78)
                .write_long(base + 0x104, 0x9ABC_DEF0)
                .copy_word(base + 0x102, RESULTS)
                .copy_byte(base + 0x100, RESULTS + 2)
                .copy_byte(base + 0x101, RESULTS + 3)
                .copy_long(base + 0x104, RESULTS + 4)
                .build(),
        );
        let card = ScriptedCard::inserted();
        machine.insert(&card);
        machine.step(3_000);

        let space = index(space);
        let write = |offset: u32, value| Seen::Write(space, 0x100 + offset, value);
        let read = |offset: u32, value| Seen::Read(space, 0x100 + offset, value);
        assert_eq!(
            card.take_log(),
            [
                write(0, 0x12),
                write(1, 0x34),
                write(2, 0x56),
                write(3, 0x78),
                write(4, 0x9A),
                write(5, 0xBC),
                write(6, 0xDE),
                write(7, 0xF0),
                read(2, 0x56),
                read(3, 0x78),
                read(0, 0x12),
                read(1, 0x34),
                read(4, 0x9A),
                read(5, 0xBC),
                read(6, 0xDE),
                read(7, 0xF0),
            ],
            "window ${base:06X}"
        );
        assert_eq!(machine.peek_word(RESULTS), 0x5678);
        assert_eq!(machine.peek_word(RESULTS + 2), 0x1234);
        assert_eq!(machine.peek_word(RESULTS + 4), 0x9ABC);
        assert_eq!(machine.peek_word(RESULTS + 6), 0xDEF0);
    }
}

fn the_windows_stop_at_their_edges<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .write_word(0x005F_FFFE, 0xEEEE)
            .write_word(0x0060_0000, 0x0102)
            .write_word(0x009F_FFFE, 0x0304)
            .write_word(0x00A0_0000, 0x0506)
            .write_word(0x00A1_FFFE, 0x0708)
            .write_word(0x00A2_0000, 0x090A)
            .write_word(0x00A3_FFFE, 0x0B0C)
            .write_word(0x00A6_0000, 0xEEEE)
            .build(),
    );
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.step(3_000);
    let write = |space, offset, value| Seen::Write(index(space), offset, value);
    assert_eq!(
        card.take_log(),
        [
            write(CommonMemory, 0x00_0000, 1),
            write(CommonMemory, 0x00_0001, 2),
            write(CommonMemory, 0x3F_FFFE, 3),
            write(CommonMemory, 0x3F_FFFF, 4),
            write(AttributeMemory, 0x0_0000, 5),
            write(AttributeMemory, 0x0_0001, 6),
            write(AttributeMemory, 0x1_FFFE, 7),
            write(AttributeMemory, 0x1_FFFF, 8),
            write(Io, 0x0_0000, 9),
            write(Io, 0x0_0001, 10),
            write(Io, 0x1_FFFE, 11),
            write(Io, 0x1_FFFF, 12),
        ]
    );
}

/// `$A0Dxxx` and `$A0Exxx` are CIA mirrors on a board with no card.
fn the_card_hides_the_cia_mirrors_in_its_windows<M: SlotMachine>() {
    let guest = || {
        Guest::new()
            .write_byte(0x00A0_D300, 0x5A)
            .write_byte(0x00A0_E301, 0xA5)
            .copy_byte(0x00A0_D300, RESULTS)
            .build()
    };
    let mut machine = M::boot(guest());
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.step(3_000);
    assert_eq!(
        card.take_log(),
        [
            Seen::Write(1, 0xD300, 0x5A),
            Seen::Write(1, 0xE301, 0xA5),
            Seen::Read(1, 0xD300, 0x5A),
        ]
    );
    // CIA-B's port B direction register never saw the write. Without a card
    // it does.
    assert_eq!(machine.peek_word(0x00BF_D300) & 0xFF, 0);
    let mut empty = M::boot(guest());
    empty.step(3_000);
    assert_eq!(empty.peek_word(0x00BF_D300) & 0xFF, 0x5A);
}

fn an_empty_or_disabled_slot_leaves_the_bus_alone<M: SlotMachine>() {
    let probes = [0x0060_0000, 0x009F_FFFE, 0x00A0_0000, 0x00A2_0000];
    let mut guest = Guest::new().write_byte(CARD_STATUS, DISABLE);
    for (slot, address) in (0..).zip(probes) {
        guest = guest
            .write_word(address, 0x1234)
            .copy_word(address, RESULTS + slot * 2);
    }
    // With the slot disabled, the CIA mirror in its window is back.
    let rom = guest.write_byte(0x00A0_D300, 0x5A).build();
    let results = |machine: &M| {
        (0..4)
            .map(|slot| machine.peek_word(RESULTS + slot * 2))
            .collect::<Vec<_>>()
    };
    let mut empty = M::boot(rom.clone());
    empty.step(3_000);

    let mut disabled = M::boot(rom);
    let card = ScriptedCard::inserted();
    disabled.insert(&card);
    disabled.step(3_000);
    assert_eq!(card.take_log(), []);
    assert_eq!(results(&disabled), results(&empty));
    for machine in [&empty, &disabled] {
        assert_eq!(machine.peek_word(0x00BF_D300) & 0xFF, 0x5A);
    }
    // Software sees no card either.
    assert_eq!(disabled.gayle().registers.card_status, DISABLE);
}

fn the_reset_window_holds_the_card_until_it_is_read<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .write_byte(0x00A4_0000, 0)
            .write_word(0x0060_0000, 0x1111)
            .copy_byte(0x00A5_FFFF, RESULTS)
            .write_word(0x0060_0000, 0x2222)
            .build(),
    );
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.step(3_000);
    assert_eq!(
        card.take_log(),
        [
            Seen::Reset(true),
            Seen::Reset(false),
            Seen::Write(0, 0, 0x22),
            Seen::Write(0, 1, 0x22),
        ]
    );
}

fn fast_ram_answers_ahead_of_common_memory_only<M: SlotMachine>() {
    let config = M::MODEL
        .config()
        .with_memory(None, None, Some(8192))
        .expect("8 MiB fits");
    let mut machine = M::with(
        config,
        Guest::new()
            // The only address 8 MiB can have: $200000 to $9FFFFF.
            .write_word(0x00E8_004A, 0x0000)
            .write_word(0x00E8_0048, 0x2000)
            .write_long(0x0060_0000, 0x1234_5678)
            .copy_long(0x0060_0000, RESULTS)
            .write_word(0x009F_FFFE, 0x9ABC)
            .copy_word(0x009F_FFFE, RESULTS + 4)
            .write_word(0x00A0_0000, 0xDEF0)
            .build(),
    );
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.step(4_000);
    assert_eq!(machine.peek_word(RESULTS), 0x1234);
    assert_eq!(machine.peek_word(RESULTS + 2), 0x5678);
    assert_eq!(machine.peek_word(RESULTS + 4), 0x9ABC);
    assert_eq!(
        card.take_log(),
        [Seen::Write(1, 0, 0xDE), Seen::Write(1, 1, 0xF0)]
    );
}

// ---------- the interrupts ----------

fn insertion_and_removal_interrupt_at_level_6<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .write_byte(INTERRUPT_ENABLE, CCDET)
            .with_handlers(!CCDET & 0xFC),
    );
    machine.step(3_000);
    assert_eq!(machine.counts(), (0, 0));
    machine.insert(&ScriptedCard::inserted());
    machine.step(3_000);
    assert_eq!(machine.counts(), (0, 1));
    assert_eq!(machine.gayle().registers.card_status, CCDET);
    machine.remove();
    machine.step(3_000);
    assert_eq!(machine.counts(), (0, 2));
    assert_eq!(machine.gayle().registers.card_status, 0);
    assert_eq!(machine.change_bits(), 0);
}

fn the_card_interrupt_takes_the_level_software_chose<M: SlotMachine>() {
    for (level, expected) in [(0, (2, 0)), (BSY_LEVEL_6, (0, 2))] {
        let mut machine = M::boot(
            Guest::new()
                .write_byte(INTERRUPT_ENABLE, BSY | level)
                .with_handlers(!BSY & 0xFC),
        );
        let card = ScriptedCard::inserted();
        machine.insert(&card);
        machine.step(3_000);
        assert_eq!(machine.counts(), (0, 0), "a masked insertion");
        // Gayle latches the line moving in either direction.
        card.set_irq(true);
        machine.step(3_000);
        card.set_irq(false);
        machine.step(3_000);
        assert_eq!(machine.counts(), expected);
    }
}

fn a_masked_change_waits_for_its_enable<M: SlotMachine>() {
    let mut machine = M::boot(Guest::new().with_handlers(0));
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    card.set_irq(true);
    machine.step(3_000);
    assert_eq!(machine.counts(), (0, 0));
    assert_eq!(machine.change_bits(), CCDET | BSY);
    machine.poke_byte(INTERRUPT_ENABLE, BSY);
    machine.step(3_000);
    assert_eq!(machine.counts(), (1, 0));
}

/// Clearing only Paula's request doesn't end the interrupt: Gayle's output
/// "remains active until a '0' is written" to the change bit.
fn a_change_left_set_in_gayle_interrupts_again<M: SlotMachine>() {
    let mut machine = M::boot(Guest::new().build());
    machine.insert(&ScriptedCard::inserted());
    machine.poke_byte(INTERRUPT_ENABLE, CCDET);
    machine.step(2_000);
    assert_eq!(machine.intreq() & (PORTS | EXTER), EXTER);
    machine.poke_word(INTREQ, EXTER);
    machine.step(10);
    assert_eq!(machine.intreq() & EXTER, EXTER);
    machine.poke_byte(INTERRUPT_REQUEST, !CCDET & 0xFC);
    machine.poke_word(INTREQ, EXTER);
    machine.step(10);
    assert_eq!(machine.intreq() & EXTER, 0);
}

// ---------- reset and saves ----------

fn a_cold_reset_keeps_the_card_and_clears_the_registers<M: SlotMachine>() {
    let mut machine = M::boot(Guest::new().build());
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.poke_byte(INTERRUPT_ENABLE, CCDET);
    machine.poke_byte(0x00A4_0000, 0);
    machine.step(2_000);
    assert_eq!(machine.change_bits(), CCDET);
    card.take_log();

    machine.reset(ResetKind::Hard);
    assert_eq!(card.take_log(), [Seen::Reset(true), Seen::Reset(false)]);
    machine.step(2_000);
    let registers = machine.gayle().registers;
    assert_eq!(registers.card_status, CCDET, "the card is still there");
    assert_eq!(registers.interrupt_request, 0, "and nothing moved");
    assert_eq!(registers.interrupt_enable, 0);
    assert_eq!(machine.intreq() & EXTER, 0);
    machine.poke_word(0x0060_0000, 0xCAFE);
    assert_eq!(machine.peek_word(0x0060_0000), 0xCAFE, "out of reset");
}

fn the_reset_instruction_clears_gayle<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .write_byte(INTERRUPT_ENABLE, CCDET)
            .op(&[0x4E70], &[]) // RESET
            .build(),
    );
    machine.insert(&ScriptedCard::inserted());
    machine.step(5_000);
    let registers = machine.gayle().registers;
    assert_eq!(registers.card_status, CCDET);
    assert_eq!(registers.interrupt_request, 0);
    assert_eq!(registers.interrupt_enable, 0);
}

fn the_reset_instruction_releases_a_card_held_in_reset<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .write_byte(0x00A4_0000, 0)
            .op(&[0x4E70], &[]) // RESET
            .write_word(0x0060_0000, 0x1234)
            .build(),
    );
    let card = ScriptedCard::inserted();
    machine.insert(&card);
    machine.step(5_000);
    assert_eq!(
        card.take_log(),
        [
            Seen::Reset(true),
            Seen::Reset(false),
            Seen::Write(0, 0, 0x12),
            Seen::Write(0, 1, 0x34),
        ]
    );
}

fn a_save_keeps_an_outstanding_card_interrupt<M: SlotMachine>() {
    let rom = Guest::new()
        .write_byte(INTERRUPT_ENABLE, BSY | BSY_LEVEL_6)
        // Hold the interrupt off until the save is made.
        .write_word(INTENA, 0x7FFF)
        .with_handlers(!BSY & 0xFC);
    let mut source = M::boot(rom.clone());
    assert_eq!(source.snapshot().expect("save")[0], 92);
    let card = ScriptedCard::inserted();
    card.set_irq(true);
    source.insert(&card);
    source.step(20);
    assert_eq!(source.change_bits(), CCDET | BSY);
    // Software has dealt with the insertion, but not with the card's request.
    source.poke_byte(INTERRUPT_REQUEST, !CCDET & 0xFC);
    source.step(2);
    assert_eq!(source.change_bits(), BSY);
    assert_eq!(source.counts(), (0, 0));
    let saved = source.snapshot().expect("save");
    assert_eq!(saved[0], 92);

    let mut restored = M::boot(rom);
    restored.insert(&card);
    restored.restore(&saved).expect("load");
    assert_eq!(restored.snapshot().expect("save again"), saved);
    for machine in [&mut source, &mut restored] {
        machine.step(3_000);
        assert_eq!(machine.counts(), (0, 1), "one interrupt, once enabled");
        assert_eq!(machine.change_bits(), 0);
    }
    assert_eq!(
        restored.snapshot().expect("save"),
        source.snapshot().expect("save")
    );
}

fn a_save_keeps_the_slot_in_reset<M: SlotMachine>() {
    let rom = Guest::new().build();
    let mut source = M::boot(rom.clone());
    let card = ScriptedCard::inserted();
    source.insert(&card);
    source.poke_byte(0x00A4_0000, 0);
    source.step(2_000);
    let saved = source.snapshot().expect("save");
    let mut restored = M::boot(rom);
    restored.insert(&card);
    restored.restore(&saved).expect("load");
    card.take_log();
    restored.poke_word(0x0060_0000, 0x1234);
    assert_eq!(card.take_log(), []);
    assert_eq!(restored.snapshot().expect("save again"), saved);
}

fn loading_over_a_different_slot_is_a_card_change<M: SlotMachine>() {
    let rom = Guest::new().build();
    let card = ScriptedCard::inserted();
    let mut with_card = M::boot(rom.clone());
    with_card.insert(&card);
    with_card.step(2_000);
    with_card.poke_byte(INTERRUPT_REQUEST, 0);
    let mut empty = M::boot(rom);
    empty.step(2_000);

    let card_save = with_card.snapshot().expect("save");
    let empty_save = empty.snapshot().expect("save");
    with_card.restore(&empty_save).expect("load");
    empty.restore(&card_save).expect("load");
    for machine in [&mut with_card, &mut empty] {
        machine.step(2);
        assert_eq!(machine.change_bits(), CCDET);
    }
    assert_eq!(with_card.gayle().registers.card_status, CCDET);
    assert_eq!(empty.gayle().registers.card_status, 0);
}

// ---------- the RAM card ----------

fn ram_card(writable: bool) -> RamCard {
    let bytes = (0..64 * 1024).map(|at| at as u8 ^ 0x5A).collect();
    RamCard::new(bytes, writable).expect("64 KiB is a card")
}

fn the_guest_writes_a_ram_card_unless_it_is_protected<M: SlotMachine>() {
    for writable in [true, false] {
        let mut machine = M::boot(
            Guest::new()
                .copy_word(0x0060_0010, RESULTS)
                .copy_word(0x00A0_0000, RESULTS + 2)
                .write_word(0x0060_0010, 0x1234)
                .write_byte(0x0060_FFFF, 0x56)
                .copy_word(0x0060_0010, RESULTS + 4)
                .build(),
        );
        machine.insert_ram(ram_card(writable));
        machine.step(3_000);
        assert_eq!(machine.peek_word(RESULTS), 0x4A4B);
        assert_eq!(machine.peek_word(RESULTS + 2), 0x01FF);
        let mut expected = ram_card(writable).bytes().to_vec();
        if writable {
            expected[0x10..0x12].copy_from_slice(&[0x12, 0x34]);
            expected[0xFFFF] = 0x56;
        }
        let word = u16::from_be_bytes([expected[0x10], expected[0x11]]);
        assert_eq!(machine.peek_word(RESULTS + 4), word);
        assert!(machine.ram_card().expect("still there").bytes() == expected);
        // Detected and batteries good, with the switch on bit 3. Bit 2 is
        // clear: the card isn't busy.
        let status = if writable { 0x78 } else { 0x70 };
        assert_eq!(machine.gayle().registers.card_status, status);
    }
}

/// A program that starts the identification and reads `bits` bits of it.
fn identify(bits: u32) -> Guest {
    (0..bits).fold(Guest::new().write_byte(0x00DE_1000, 0), |guest, bit| {
        guest.copy_byte(0x00DE_1000, RESULTS + bit)
    })
}

fn gayle_identifies_itself_when_a_card_is_in<M: SlotMachine>() {
    let mut machine = M::boot(identify(8).build());
    machine.insert_ram(ram_card(true));
    machine.step(4_000);
    let id = (0..8).fold(0, |id, bit| {
        let word = machine.peek_word((RESULTS + bit) & !1);
        id << 1 | (word >> if bit % 2 == 0 { 15 } else { 7 } & 1) as u8
    });
    assert_eq!(id, M::IDENTITY);
}

fn a_save_holds_a_ram_card_and_its_contents<M: SlotMachine>() {
    let rom = Guest::new().write_word(0x0060_0010, 0x1234).build();
    let mut source = M::boot(rom.clone());
    source.insert_ram(ram_card(true));
    source.step(3_000);
    let saved = source.snapshot().expect("save");
    assert_eq!(saved[0], 92);

    let mut empty = M::boot(rom.clone());
    let mut other = M::boot(rom);
    other.insert(&ScriptedCard::inserted());
    for restored in [&mut empty, &mut other] {
        restored.restore(&saved).expect("load");
        assert!(restored.ram_card() == source.ram_card());
        assert!(restored.snapshot().expect("save again") == saved);
        restored.poke_word(0x0060_0020, 0x5678);
        assert_eq!(restored.peek_word(0x0060_0020), 0x5678);
    }
    // The running card was copied, not shared.
    assert_eq!(source.peek_word(0x0060_0020), 0x7A7B);
}

fn a_ram_card_never_looks_busy<M: SlotMachine>() {
    let mut machine = M::boot(Guest::new().build());
    for writable in [true, false] {
        machine.insert_ram(ram_card(writable));
        machine.step(2_000);
        assert_eq!(machine.gayle().registers.card_status & BSY, 0);
        assert_eq!(machine.change_bits() & BSY, 0);
    }
}

/// Up to release 0.92.0 a RAM card that was ready showed a busy line, and the
/// save held it. Loading one corrects the line without Gayle seeing a change.
fn a_save_from_when_a_ram_card_looked_busy_raises_no_interrupt<M: SlotMachine>() {
    let rom = Guest::new()
        .write_byte(INTERRUPT_ENABLE, BSY)
        .with_handlers(0);
    let mut source = M::boot(rom.clone());
    source.insert_ram(ram_card(true));
    source.step(4_000);
    let saved = source.snapshot().expect("save");
    // The save ends with the slot's reset line, the card's five lines and
    // three sizes, the identification, then the card: its length, its bytes
    // and its switch. Three zeros follow.
    let end = saved.len() - 3 - 1 - 64 * 1024 - 4;
    let slot = end - 15;
    let sizes = [1, 0x80, 0x80, 0x04, 1, 12, 0];
    assert_eq!(saved[slot..slot + 7], [0, 1, 1, 1, 1, 1, 0]);
    assert_eq!(saved[slot + 7..slot + 14], sizes);
    let mut old = saved.clone();
    old[slot + 6] = 1;

    let mut restored = M::boot(rom);
    restored.restore(&old).expect("load");
    assert_eq!(restored.gayle().registers.card_status & BSY, 0);
    restored.step(2_000);
    assert_eq!(restored.change_bits() & BSY, 0);
    assert_eq!(restored.counts(), source.counts());
    restored.restore(&old).expect("load");
    assert!(restored.snapshot().expect("save again") == saved);
}

fn a_save_keeps_the_place_in_the_identification<M: SlotMachine>() {
    let mut source = M::boot(identify(3).build());
    source.insert_ram(ram_card(true));
    source.step(4_000);
    let saved = source.snapshot().expect("save");
    let mut restored = M::boot(identify(3).build());
    restored.restore(&saved).expect("load");
    // Three ones and a nought have gone by either way: 1, 1, 0, then 1.
    assert_eq!(source.peek_word(0x00DE_1000), 0x8000);
    assert_eq!(restored.peek_word(0x00DE_1000), 0x8000);
    assert!(restored.snapshot().expect("save again") == saved);
}

/// Version 88 ended with the slot's lines. Version 89 adds the identification,
/// one byte, and a RAM card, one byte when there is none.
fn a_version_88_save_still_loads<M: SlotMachine>() {
    let rom = Guest::new().build();
    let card = ScriptedCard::inserted();
    let mut source = M::boot(rom.clone());
    source.insert(&card);
    source.step(2_000);
    let saved = source.snapshot().expect("save");
    // Version 92 marks that there is no A1000 filter and that there is a slot,
    // then marks no CompactFlash card and no printer, and ends with the
    // blitter's last word, still zero.
    let slot = source.saved_slot();
    let end = [&[0, 1][..], &slot, &[0, 0, 0]].concat();
    let mut old = saved.strip_suffix(&end[..]).expect("the end").to_vec();
    old.extend(&slot[..slot.len() - 2]);
    old[0] = 88;

    let mut restored = M::boot(rom);
    restored.insert(&card);
    restored.restore(&old).expect("load");
    restored.step(2);
    source.step(2);
    assert_eq!(restored.gayle(), source.gayle());
}

fn a_save_with_an_impossible_card_is_refused<M: SlotMachine>() {
    let rom = Guest::new().build();
    let mut source = M::boot(rom.clone());
    source.insert_ram(ram_card(true));
    let saved = source.snapshot().expect("save");
    // The save ends with the card's length, its bytes and its switch, then
    // three zeros. Take one byte out, and correct the length. 65,535 is
    // FF FF 03 in place of 80 80 04.
    let length = saved.len() - 3 - 1 - 64 * 1024 - 3;
    assert_eq!(saved[length..length + 3], [0x80, 0x80, 0x04]);
    let mut short = saved.clone();
    short.splice(length..length + 4, [0xFF, 0xFF, 0x03]);
    let mut machine = M::boot(rom);
    let before = machine.snapshot().expect("save");
    assert!(machine.restore(&short).is_err());
    assert!(machine.snapshot().expect("save") == before);
}

fn a_cold_reset_keeps_what_a_ram_card_holds<M: SlotMachine>() {
    let mut machine = M::boot(Guest::new().build());
    machine.insert_ram(ram_card(true));
    machine.poke_word(0x0060_0010, 0x1234);
    machine.reset(ResetKind::Hard);
    machine.step(2_000);
    assert_eq!(machine.peek_word(0x0060_0010), 0x1234);
}

// ---------- the CompactFlash card ----------

const CF_OPTION: u32 = 0x00A0_0200;
const CF: u32 = 0x00A2_0000;
const CF_DATA: u32 = CF + 8;

/// Eight sectors, no two alike.
fn flash_card(writable: bool) -> CompactFlashCard {
    let bytes = (0..4096_u32).map(|at| ((at * 31) >> 3) as u8).collect();
    CompactFlashCard::new(bytes, writable).expect("eight sectors")
}

impl Guest {
    /// Leave reset, and put the registers at the start of I/O space with an
    /// interrupt that stays until it is served.
    fn configure_flash(self) -> Self {
        self.write_byte(CF_OPTION, 0x41)
    }
    /// Start a command on one sector.
    fn flash_command(self, command: u8, sector: u8) -> Self {
        self.write_word(CF + 2, 0x0100 | u16::from(sector))
            .write_word(CF + 4, 0)
            .write_word(CF + 6, 0xE000 | u16::from(command))
    }
    /// Read `words` words of data to `to`.
    fn read_flash(self, words: u16, to: u32) -> Self {
        self.op(&[0x41F9], &[to]) // LEA to,A0
            .op(&[0x43F9], &[CF_DATA]) // LEA CF_DATA,A1
            .op(&[0x303C, words - 1], &[]) // MOVE.W #words-1,D0
            .op(&[0x30D1, 0x51C8, 0xFFFC], &[]) // MOVE.W (A1),(A0)+; DBRA
    }
}

fn guest_bytes<M: SlotMachine>(machine: &M, from: u32, length: u32) -> Vec<u8> {
    (from..from + length)
        .step_by(2)
        .flat_map(|at| machine.peek_word(at).to_be_bytes())
        .collect()
}

fn the_guest_configures_a_compact_flash_card_and_reads_a_sector<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .copy_byte(0x00A0_0000, RESULTS) // CISTPL_DEVICE
            .copy_byte(CF + 14, RESULTS + 1) // Nothing there yet.
            .configure_flash()
            .flash_command(0x20, 5)
            .copy_byte(CF + 7, RESULTS + 2)
            .read_flash(256, RESULTS + 0x100)
            .copy_byte(CF + 7, RESULTS + 3)
            .build(),
    );
    machine.insert_flash(flash_card(false));
    machine.step(60_000);
    assert_eq!(machine.peek_word(RESULTS), 0x01FF);
    assert_eq!(machine.peek_word(RESULTS + 2), 0x5850);
    assert!(
        guest_bytes(&machine, RESULTS + 0x100, 512) == flash_card(false).image()[5 * 512..6 * 512]
    );
}

fn a_finished_compact_flash_command_interrupts<M: SlotMachine>() {
    for (enable, expected) in [(BSY, (1, 0)), (BSY | BSY_LEVEL_6, (0, 1)), (0, (0, 0))] {
        let mut guest = Guest::new()
            .write_byte(INTERRUPT_REQUEST, 0)
            .write_byte(INTERRUPT_ENABLE, enable)
            .configure_flash();
        // Gayle latches both edges, so leave the interrupt unserved.
        guest = guest
            .write_byte(INTERRUPT_REQUEST, 0)
            .flash_command(0x20, 0);
        let mut machine = M::boot(guest.with_handlers(0));
        machine.insert_flash(flash_card(false));
        machine.step(20_000);
        assert_eq!(machine.counts(), expected);
        let lines = machine.gayle().registers.card_status;
        assert_ne!(lines & BSY, 0, "the line stays until Status is read");
    }
}

fn card_reset_undoes_the_compact_flash_configuration<M: SlotMachine>() {
    let mut machine = M::boot(
        Guest::new()
            .configure_flash()
            .copy_byte(CF + 14, RESULTS)
            .write_byte(0x00A4_0000, 0)
            .copy_byte(0x00A4_0000, RESULTS + 8)
            .copy_byte(CF_OPTION, RESULTS + 1)
            .copy_byte(CF + 14, RESULTS + 2)
            .copy_byte(0x0060_000E, RESULTS + 3)
            .build(),
    );
    machine.insert_flash(flash_card(false));
    machine.step(5_000);
    assert_eq!(machine.peek_word(RESULTS), 0x5000);
    assert_eq!(machine.peek_word(RESULTS + 2), 0xFF50);
}

fn the_guest_writes_a_compact_flash_card_unless_it_is_protected<M: SlotMachine>() {
    for writable in [true, false] {
        let mut machine = M::boot(
            Guest::new()
                .configure_flash()
                .flash_command(0x30, 2)
                .op(&[0x43F9], &[CF_DATA]) // LEA CF_DATA,A1
                .op(&[0x303C, 255], &[]) // MOVE.W #255,D0
                .op(&[0x3280, 0x51C8, 0xFFFC], &[]) // MOVE.W D0,(A1); DBRA
                .copy_byte(CF + 7, RESULTS)
                .copy_byte(CF + 13, RESULTS + 1)
                .build(),
        );
        machine.insert_flash(flash_card(writable));
        machine.step(60_000);
        let mut expected = flash_card(writable).image().to_vec();
        if writable {
            for (at, word) in (0..=255_u16).rev().enumerate() {
                expected[1024 + at * 2..][..2].copy_from_slice(&word.to_be_bytes());
            }
        }
        assert!(machine.flash().expect("still there").image() == expected);
        let result = if writable { 0x5000 } else { 0x5104 };
        assert_eq!(machine.peek_word(RESULTS), result);
        let exported = machine.export_media("pcmcia-0", "hdf").ok();
        assert!(exported == writable.then_some(expected));
    }
}

fn a_save_holds_a_compact_flash_card_in_the_middle_of_a_read<M: SlotMachine>() {
    let guest = || {
        Guest::new()
            .configure_flash()
            .flash_command(0x20, 1)
            .read_flash(3, RESULTS)
            .build()
    };
    let mut source = M::boot(guest());
    source.insert_flash(flash_card(true));
    source.step(5_000);
    let saved = source.snapshot().expect("save");
    assert_eq!(saved[0], 92);

    let mut empty = M::boot(guest());
    let mut other = M::boot(guest());
    other.insert_ram(ram_card(true));
    for restored in [&mut empty, &mut other] {
        restored.restore(&saved).expect("load");
        assert!(restored.snapshot().expect("save again") == saved);
        let image = flash_card(true).image().to_vec();
        assert_eq!(restored.peek_word(CF_DATA).to_be_bytes(), image[518..520]);
        restored.step(1_000);
        source.step(1_000);
        assert!(restored.snapshot().expect("save") == source.snapshot().expect("save"));
        source.restore(&saved).expect("load");
    }
}

fn a_save_with_an_impossible_compact_flash_card_is_refused<M: SlotMachine>() {
    let rom = Guest::new().build();
    let mut source = M::boot(rom.clone());
    source.insert_flash(flash_card(true));
    let saved = source.snapshot().expect("save");
    // The image begins with its length, 4096, as 80 20. Take a byte out of it.
    let image = flash_card(true).image().to_vec();
    let at = saved
        .windows(image.len())
        .position(|window| window == image)
        .expect("the save holds the card");
    assert_eq!(saved[at - 2..at], [0x80, 0x20]);
    let mut short = saved.clone();
    short.splice(at - 2..=at, [0xFF, 0x1F]);
    let mut machine = M::boot(rom);
    let before = machine.snapshot().expect("save");
    let error = machine.restore(&short).expect_err("refused").to_string();
    assert!(error.contains("CompactFlash"), "{error}");
    assert!(machine.snapshot().expect("save") == before);
}

fn a_cold_reset_keeps_what_a_compact_flash_card_holds<M: SlotMachine>() {
    let rom = Guest::new().build();
    let mut machine = M::boot(rom);
    machine.insert_flash(flash_card(true));
    machine.step(2_000);
    machine.poke_byte(CF_OPTION, 1);
    machine.step(10);
    assert_eq!(machine.peek_word(CF_OPTION), 0x01FF);
    machine.reset(ResetKind::Hard);
    machine.step(2_000);
    assert!(machine.flash().expect("still there").image() == flash_card(true).image());
    assert_eq!(machine.peek_word(CF_OPTION), 0x00FF);
}

#[test]
fn only_an_a600_or_a1200_takes_a_compact_flash_card() {
    use runtime_commodore_amiga::AmigaRuntimeKind;
    let insert =
        |model, size| AmigaRuntimeKind::blank(model).insert_compact_flash(vec![0; size], false);
    for model in [
        Model::A600EcsPal,
        Model::A600EcsNtsc,
        Model::A1200AgaPal,
        Model::A1200AgaNtsc,
    ] {
        insert(model, 1024).expect("two sectors");
        for size in [0, 511, 1025] {
            let error = insert(model, size).expect_err("no such card").to_string();
            assert!(error.contains("512-byte sectors"), "{error}");
        }
    }
    let error = insert(Model::A500OcsPal, 512).expect_err("no slot");
    assert!(error.to_string().contains("PCMCIA slot"), "{error}");
}

#[test]
fn only_an_a600_or_a1200_takes_a_memory_card() {
    use runtime_commodore_amiga::AmigaRuntimeKind;
    let insert =
        |model, size| AmigaRuntimeKind::blank(model).insert_memory_card(vec![0; size], true);
    for model in [
        Model::A600EcsPal,
        Model::A600EcsNtsc,
        Model::A1200AgaPal,
        Model::A1200AgaNtsc,
    ] {
        assert!(insert(model, 128 * 1024).is_ok());
        assert!(insert(model, 100_000).is_err());
    }
    assert!(insert(Model::A500OcsPal, 128 * 1024).is_err());
    assert!(insert(Model::A500PlusEcsPal, 128 * 1024).is_err());
}

#[test]
fn a_board_without_a_slot_gives_the_card_back() {
    use runtime_commodore_amiga::AmigaA500PlusPalRuntime;
    let mut runtime = AmigaA500PlusPalRuntime::blank();
    let refused = runtime
        .machine_mut()
        .insert_pcmcia_card(Box::new(ScriptedCard::inserted()));
    assert!(refused.is_err());
}

// ---------- Commodore's own software ----------

const SECOND: u32 = 7_093_790;

fn kickstart<M: SlotMachine>(name: &str, fast_ram: u32) -> M {
    let home = std::env::var("HOME").expect("HOME is set");
    let path = format!("{home}/.emu198x/roms/commodore-amiga/{name}");
    let rom = std::fs::read(&path).unwrap_or_else(|err| panic!("read {path}: {err}"));
    let config = M::MODEL
        .config()
        .with_memory(None, None, Some(fast_ram))
        .expect("a size that fits");
    M::with(config, rom)
}

/// The nodes of an ExecBase list. Exec must have built it: before that the
/// pointers are rubbish, and following them could read the card.
fn exec_list<M: SlotMachine>(machine: &M, offset: u32) -> Vec<u32> {
    let long =
        |addr| u32::from(machine.peek_word(addr)) << 16 | u32::from(machine.peek_word(addr + 2));
    let mut nodes = Vec::new();
    let mut node = long(long(4) + offset);
    while long(node) != 0 {
        nodes.push(node);
        node = long(node);
    }
    nodes
}

fn has_card_resource<M: SlotMachine>(machine: &M) -> bool {
    exec_list(machine, 336).iter().any(|node| {
        let name =
            u32::from(machine.peek_word(node + 10)) << 16 | u32::from(machine.peek_word(node + 12));
        "card.resource\0"
            .bytes()
            .zip(name..)
            .all(|(byte, at)| machine.peek_word(at & !1).to_be_bytes()[(at & 1) as usize] == byte)
    })
}

/// Where the card's RAM starts in the system's memory list.
fn card_memory<M: SlotMachine>(machine: &M) -> Option<u32> {
    exec_list(machine, 322)
        .iter()
        .map(|node| {
            u32::from(machine.peek_word(node + 20)) << 16 | u32::from(machine.peek_word(node + 22))
        })
        .find(|lower| (0x0060_0000..0x00A0_0000).contains(lower))
}

fn a_described_card(tuples: &[u8]) -> ScriptedCard {
    let card = ScriptedCard::inserted();
    let mut script = card.script();
    script.status = ram_card(true).status();
    for (offset, byte) in (0..).step_by(2).zip(tuples) {
        script.bytes.insert((index(AttributeMemory), offset), *byte);
    }
    drop(script);
    card
}

/// `card.resource` on a machine with no drive finds the card and reads its
/// description, as far as the size.
fn kickstart_reads_the_description<M: SlotMachine>(rom: &str) {
    let mut machine = kickstart::<M>(rom, 0);
    let card = a_described_card(&[0x01, 0x03, 0x64, 0x3A, 0xFF, 0xFF]);
    machine.insert(&card);
    machine.step(8 * SECOND);
    assert!(has_card_resource(&machine), "{rom}");
    assert!(card.take_log().contains(&Seen::Read(1, 6, 0x3A)), "{rom}");
}

#[test]
#[ignore = "FIXTURE: boots the A600 Kickstart 2.05 ROM"]
fn kickstart_205_reads_the_description() {
    kickstart_reads_the_description::<AmigaA600PalRuntime>("kick205.rom");
}

#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.0 ROM"]
fn kickstart_30_reads_the_description() {
    kickstart_reads_the_description::<AmigaA1200PalRuntime>("kick30.rom");
}

#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_adds_a_ram_card_to_its_memory() {
    let mut machine = kickstart::<AmigaA1200PalRuntime>("kick31a1200.rom", 0);
    machine.insert_ram(ram_card(true));
    machine.step(10 * SECOND);
    assert!((0x0060_0000..0x0061_0000).contains(&card_memory(&machine).expect("the card's RAM")));
}

/// Kickstart must not write to a protected card, or use it as memory.
#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_leaves_a_protected_card_alone() {
    let mut machine = kickstart::<AmigaA1200PalRuntime>("kick31a1200.rom", 0);
    machine.insert_ram(ram_card(false));
    machine.step(10 * SECOND);
    assert!(has_card_resource(&machine));
    assert_eq!(card_memory(&machine), None);
    assert!(machine.ram_card() == Some(&ram_card(false)));
}

/// A malformed description doesn't stop the machine, and keeps the card out of
/// its memory. With no description at all, the ROM measures the RAM and uses it.
#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_refuses_a_malformed_description() {
    // An end tuple first; a tuple of no length; a device of no type.
    for (tuples, used) in [
        (&[0xFF][..], true),
        (&[0x01, 0x00, 0x01, 0x00], false),
        (&[0x01, 0x03, 0x00, 0x3A, 0xFF, 0xFF], false),
    ] {
        let mut machine = kickstart::<AmigaA1200PalRuntime>("kick31a1200.rom", 0);
        machine.insert(&a_described_card(tuples));
        machine.step(10 * SECOND);
        assert_eq!(card_memory(&machine).is_some(), used, "{tuples:02X?}");
    }
}

/// With RAM at `$600100`, `card.resource` leaves the slot disabled.
#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_disables_the_slot_when_fast_ram_covers_it() {
    let mut machine = kickstart::<AmigaA1200PalRuntime>("kick31a1200.rom", 8192);
    let card = a_described_card(&[0x01, 0x03, 0x64, 0x3A, 0xFF, 0xFF]);
    machine.insert(&card);
    machine.step(10 * SECOND);
    assert!(!has_card_resource(&machine));
    assert_eq!(machine.gayle().registers.card_status & DISABLE, DISABLE);
    let common = |seen: &Seen| matches!(seen, Seen::Read(0, ..) | Seen::Write(0, ..));
    assert!(!card.take_log().iter().any(common));
}
