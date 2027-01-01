//! The PCMCIA slot of the A600 and A1200, driven by guest code.
//!
//! A small original ROM makes each access on the machine's own processor, and
//! a scripted card records what reached it. No Commodore ROM is needed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use emu198x_commodore_gayle::{GayleDiagnosticSnapshot, PcmciaCard, PcmciaCardStatus, PcmciaSpace};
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
    fn insert(&mut self, card: &ScriptedCard);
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
    ($runtime:ty, $model:expr, $insert:expr) => {
        impl SlotMachine for $runtime {
            const MODEL: Model = $model;
            fn with(config: AmigaConfig, rom: Vec<u8>) -> Self {
                Self::with_config(config, rom).expect("build the machine")
            }
            fn insert(&mut self, card: &ScriptedCard) {
                let insert: fn(&mut Self, ScriptedCard) = $insert;
                insert(self, card.clone());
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
slot_machine!(AmigaA600PalRuntime, Model::A600EcsPal, |runtime, card| {
    let slot = runtime.machine_mut().insert_pcmcia_card(Box::new(card));
    assert!(slot.is_ok(), "an A600 has a slot");
});
slot_machine!(AmigaA1200PalRuntime, Model::A1200AgaPal, |runtime, card| {
    runtime.machine_mut().insert_pcmcia_card(Box::new(card));
});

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
    assert_eq!(source.snapshot().expect("save")[0], 86, "an empty slot");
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
    assert_eq!(saved[0], 88);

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

/// Boot an A1200's Kickstart 3.1 with a 64 KiB RAM card. Returns the card, the
/// machine, and the address of the card's region in the system memory list.
///
/// `card.resource` starts only if Gayle's identification port answers, which
/// it does here only with an IDE drive fitted. So the machine has a blank one.
fn boot_kickstart_31(fast_ram: u32) -> (ScriptedCard, AmigaA1200PalRuntime, Option<u32>) {
    use emu198x_commodore_gayle::IdeGeometry;
    let home = std::env::var("HOME").expect("HOME is set");
    let path = format!("{home}/.emu198x/roms/commodore-amiga/kick31a1200.rom");
    let rom = std::fs::read(&path).unwrap_or_else(|err| panic!("read {path}: {err}"));
    let config = Model::A1200AgaPal
        .config()
        .with_memory(None, None, Some(fast_ram))
        .expect("a size that fits");
    let mut machine = AmigaA1200PalRuntime::with_config(config, rom).expect("build the machine");
    let geometry = IdeGeometry {
        cylinders: 128,
        heads: 1,
        sectors: 32,
    };
    machine
        .machine_mut()
        .attach_read_only_ide(vec![0; 2 * 1024 * 1024], geometry)
        .expect("a 2 MiB drive");

    let card = ScriptedCard::inserted();
    {
        let mut script = card.script();
        script.status.writable = true;
        script.status.battery_voltage_detect_1 = true;
        script.status.battery_voltage_detect_2 = true;
        // On a memory card this pin is READY.
        script.status.irq_pending = true;
        // A device tuple: 100 ns static RAM, eight units of 8 KiB. Attribute
        // memory has only even bytes.
        for (offset, byte) in (0..).step_by(2).zip([0x01, 0x03, 0x64, 0x3A, 0xFF, 0xFF]) {
            script.bytes.insert((index(AttributeMemory), offset), byte);
        }
    }
    machine.insert(&card);

    let long = |machine: &AmigaA1200PalRuntime, addr| {
        u32::from(machine.peek_word(addr)) << 16 | u32::from(machine.peek_word(addr + 2))
    };
    // Exec builds the list in the first seconds. Before that the pointers are
    // rubbish, and following them would read the card.
    machine.step(3 * 7_093_790);
    for _ in 0..30 {
        machine.step(7_093_790 / 4);
        // ExecBase's MemList, and each MemHeader's lower bound.
        let mut node = long(&machine, long(&machine, 4) + 322);
        while node != 0 && long(&machine, node) != 0 {
            let lower = long(&machine, node + 20);
            if (0x0060_0000..0x0061_0000).contains(&lower) {
                return (card, machine, Some(lower));
            }
            node = long(&machine, node);
        }
    }
    (card, machine, None)
}

#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_adds_a_ram_card_to_its_memory() {
    let (card, machine, region) = boot_kickstart_31(0);
    assert!(region.is_some(), "the card's RAM is in the memory list");
    let log = card.take_log();
    assert!(log.contains(&Seen::Read(index(AttributeMemory), 0, 0x01)));
    assert!(
        log.iter()
            .any(|seen| matches!(seen, Seen::Write(0, _, value) if *value != 0))
    );
    assert_eq!(
        machine.gayle().registers.card_status & (CCDET | DISABLE),
        CCDET
    );
}

/// With RAM at `$600100`, `card.resource` leaves the slot disabled.
#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 ROM"]
fn kickstart_31_disables_the_slot_when_fast_ram_covers_it() {
    let (card, machine, region) = boot_kickstart_31(8192);
    assert_eq!(region, None);
    assert_eq!(machine.gayle().registers.card_status & DISABLE, DISABLE);
    let common = |seen: &Seen| matches!(seen, Seen::Read(0, ..) | Seen::Write(0, ..));
    assert!(!card.take_log().iter().any(common));
}
