//! The serial EEPROM some cartridges save to instead of battery RAM.
//!
//! An EEPROM keeps its data without a battery. It hangs off two wires, a
//! clock (SCL) and a data line both ends can pull low (SDA), which a game
//! works by writing and reading single bits of the data bus.
//!
//! # The chips
//!
//! Xicor's *X24C01* and *X24C02* data sheets (1991) and Microchip's
//! *24AA02/24LC02B*, *24AA04/24LC04B*, *24AA16/24LC16B* and
//! *24AA65/24LC65/24C65* ones give the protocol:
//!
//! - SDA falling while SCL is high is a start, and rising is a stop. At any
//!   other time SDA may change only while SCL is low.
//! - Every byte is eight bits, high bit first, and a ninth clock in which
//!   the receiver pulls SDA low to acknowledge it.
//! - The X24C01's first byte is a seven-bit address and a read bit. Later
//!   chips take a control byte first, `1010`, three select bits and the read
//!   bit, then one byte of address, or two from the 24C65 up. The 24C04,
//!   24C08 and 24C16 use the select bits as address bits 8 to 10.
//! - Written bytes wait in a page buffer, whose address wraps within the
//!   page, until a stop starts the write cycle. Another start abandons them,
//!   which is how a game sets an address to read from.
//! - Reading goes on through the whole chip, and wraps at its end, for as
//!   long as the console acknowledges each byte.
//! - During the write cycle the chip's inputs are off. It ignores every
//!   command, and a game can tell that it has finished by the acknowledge.
//!
//! The write cycle here is each data sheet's typical time: 5 ms for Xicor's
//! chips, 3 ms for the 24LC04B and 2 ms for Microchip's others, for each
//! eight-byte row in the 24C65's case. The 24C08, without a data sheet
//! to hand, is taken to match the 24C16. A real chip's time varies, up to
//! 10 ms for Xicor's and 5 ms for Microchip's.
//!
//! # The boards
//!
//! Each maker wired the chip its own way, and no header says how, so
//! [`CartridgeEeprom::identify`] looks the cartridge up by its serial number.
//! One it does not know keeps no saved games.
//!
//! | Board | Address | SCL | SDA in | SDA out |
//! |---|---|---|---|---|
//! | Sega | `$200001` | D1 | D0 | D0 |
//! | Electronic Arts | `$200001` | D6 | D7 | D7 |
//! | Acclaim, 16 Mbit | `$200000` | D1 | D0 | D1 |
//! | Acclaim, 32 Mbit | `$200000` | D0, even bytes | D0, odd bytes | D0 |
//! | Codemasters | `$300000`, read at `$380001` | D1 | D0 | D7 |
//!
//! The wiring is Genesis Plus GX's and MAME's account of it, checked against
//! what each maker's games do. The chip is taken to answer throughout the
//! megabyte or more its board decodes, as Genesis Plus GX has it; the games
//! only use the addresses above.
//!
//! On Acclaim's 32 Mbit boards, whose ROM covers the same addresses, a word
//! written there with D0 clear shows the EEPROM and one with D0 set the ROM.
//! Every game for them does this around each use of the chip. The reset
//! button is taken to bring the ROM back.
//!
//! On Codemasters' boards the other bits read as 1, as the two controller
//! ports most of them carry do with nothing plugged in.
//!
//! # Not modelled
//!
//! The 24C65's write protection and high-endurance block, which no listed
//! game sets: a command for either is acknowledged no further.

use serde::{Deserialize, Serialize};

use crate::CartridgeRam;

/// A chip leaves the factory erased.
const UNWRITTEN: u8 = 0xFF;
/// Master clocks in a millisecond, at the NTSC rate.
const MCLKS_PER_MS: u64 = crate::NTSC_MASTER_HZ / 1000;

/// An EEPROM's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chip {
    X24C01,
    X24C02,
    M24C02,
    M24C04,
    M24C08,
    M24C16,
    M24C65,
}

impl Chip {
    /// Its size in bytes.
    const fn size(self) -> u16 {
        match self {
            Self::X24C01 => 0x80,
            Self::X24C02 | Self::M24C02 => 0x100,
            Self::M24C04 => 0x200,
            Self::M24C08 => 0x400,
            Self::M24C16 => 0x800,
            Self::M24C65 => 0x2000,
        }
    }

    /// The bytes one write cycle stores.
    const fn row(self) -> u16 {
        match self {
            Self::X24C01 | Self::X24C02 => 4,
            Self::M24C02 | Self::M24C65 => 8,
            Self::M24C04 | Self::M24C08 | Self::M24C16 => 16,
        }
    }

    /// The bytes its page buffer holds. The 24C65 takes eight rows at once
    /// and stores them one after another.
    const fn page(self) -> usize {
        match self {
            Self::M24C65 => 64,
            _ => self.row() as usize,
        }
    }

    /// How long a write cycle lasts.
    const fn write_cycle_mclks(self) -> u64 {
        match self {
            Self::X24C01 | Self::X24C02 => 5 * MCLKS_PER_MS,
            Self::M24C04 => 3 * MCLKS_PER_MS,
            _ => 2 * MCLKS_PER_MS,
        }
    }
}

/// What the chip takes the next byte on the bus for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    /// Nothing: it is waiting for a start.
    Standby,
    /// The first byte after a start.
    Control,
    /// The high byte of a two-byte address.
    AddressHigh,
    /// The low byte of an address, or all of it.
    AddressLow,
    /// A byte to store.
    Write,
    /// One it is sending.
    Read,
}

/// The part of a [`CartridgeEeprom`] that changes as it is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartridgeEepromState {
    bytes: Vec<u8>,
    /// The levels the cartridge's latch puts on the two wires.
    scl: bool,
    sda: bool,
    /// Whether the chip is pulling SDA low.
    pulls_low: bool,
    phase: Phase,
    /// How many times SCL has risen in this byte, and the byte.
    clocks: u8,
    shift: u8,
    /// The address counter.
    address: u16,
    /// The page buffer, and the address of its first byte.
    page: Vec<Option<u8>>,
    page_start: u16,
    /// The master clock on which the write cycle ends.
    busy_until: u64,
    /// Whether the EEPROM, and not the ROM, answers reads on a board where
    /// the two share addresses.
    selected: bool,
}

/// How a board wires the chip to the 68000's bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Board {
    /// Sega's 171-5878, 171-6111, 171-6304 and 171-6584.
    Sega,
    /// Electronic Arts' P10003 and P10004.
    ElectronicArts,
    /// Acclaim's 670120.
    Acclaim16M,
    /// Acclaim's 670125 and 670127, whose LZ95A53 also switches the ROM's
    /// third megabyte out of the way.
    Acclaim32M,
    /// Codemasters' SRJCV2-1 and SRJCV2-2.
    Codemasters,
}

/// The serial number, at the header's eight characters from `$183`.
const SERIAL: std::ops::Range<usize> = 0x183..0x18B;
/// The checksum the header gives.
const CHECKSUM: std::ops::Range<usize> = 0x18E..0x190;

/// A cartridge known to have a serial EEPROM.
struct Listing {
    serial: &'static [u8; 8],
    /// The first four bytes and the checksum, for the games Codemasters gave
    /// no serial number. Others without an EEPROM share either one.
    opening: Option<([u8; 4], [u8; 2])>,
    board: Board,
    chip: Chip,
}

const fn listing(serial: &'static [u8; 8], board: Board, chip: Chip) -> Listing {
    Listing {
        serial,
        opening: None,
        board,
        chip,
    }
}

const fn unnumbered(opening: [u8; 4], checksum: [u8; 2], chip: Chip) -> Listing {
    Listing {
        serial: b"00000000",
        opening: Some((opening, checksum)),
        board: Board::Codemasters,
        chip,
    }
}

/// Every cartridge here is in MAME's Mega Drive software list
/// (`megadriv.xml`, CC0) as one with a serial EEPROM, and in Genesis Plus
/// GX's table of them. Each row's comment gives the evidence for its chip:
///
/// - **board**: the chip's markings, read off a cartridge's circuit board
///   in the software list;
/// - **game**: what the game itself does, run here: the kind of address it
///   sends, how far into the chip it goes and how many bytes it writes at
///   once;
/// - **list**: only the two emulators' word for it.
const CARTRIDGES: [Listing; 27] = {
    use Board::{Acclaim16M, Acclaim32M, Codemasters, ElectronicArts, Sega};
    use Chip::{M24C02, M24C04, M24C08, M24C16, M24C65, X24C01, X24C02};
    [
        // Wonder Boy in Monster World, and Turma da Monica na Terra dos
        // Monstros. Board: X24C01P. Game.
        listing(b"G-4060  ", Sega, X24C01),
        // Evander Holyfield's "Real Deal" Boxing. Board: AT24C01 or X24C01P,
        // which work alike. Game.
        listing(b"MK-1215 ", Sega, X24C01),
        // Greatest Heavyweights. Board: X24C01P, or AT24C01. Game.
        listing(b"MK-1228 ", Sega, X24C01),
        // Greatest Heavyweights (Japan). Game.
        listing(b"G-5538  ", Sega, X24C01),
        // Sports Talk Baseball. Board: X24C01P. Game.
        listing(b"00001211", Sega, X24C01),
        // Honoo no Toukyuuji: Dodge Danpei. Game.
        listing(b"00004076", Sega, X24C01),
        // Game Toshokan. Board: X24C01P.
        listing(b"00054503", Sega, X24C01),
        // Ninja Burai Densetsu. Game.
        listing(b"G-4524  ", Sega, X24C01),
        // Mega Man: The Wily Wars. Board: AT24C01P. Game.
        listing(b"T-12046 ", Sega, X24C01),
        // Rockman Mega World. Game.
        listing(b"T-12053 ", Sega, X24C01),
        // Rings of Power. Board: X24C01P. Game.
        listing(b"T-50176 ", ElectronicArts, X24C01),
        // NHLPA Hockey 93. Board: X24C01P. Game.
        listing(b"T-50396 ", ElectronicArts, X24C01),
        // John Madden Football '93. Board: X24C01P. Game.
        listing(b"T-50446 ", ElectronicArts, X24C01),
        // John Madden Football '93: Championship Edition. List.
        listing(b"T-50516 ", ElectronicArts, X24C01),
        // Bill Walsh College Football. Board: X24C01P. Game.
        listing(WRONG_HEADER, ElectronicArts, X24C01),
        // NBA Jam. Board: X24C02P. Game.
        listing(b"T-081326", Acclaim16M, X24C02),
        // NBA Jam (Japan). Game.
        listing(b"T-81033 ", Acclaim16M, X24C02),
        // NFL Quarterback Club. Board: 24LC02B. Game.
        listing(b"T-081276", Acclaim32M, M24C02),
        // NBA Jam Tournament Edition. List.
        listing(b"T-81406 ", Acclaim32M, M24C04),
        // NFL Quarterback Club 96. Game: it goes past 1 KB.
        listing(b"T-081586", Acclaim32M, M24C16),
        // College Slam. Board: 24C65. Game.
        listing(b"T-81576 ", Acclaim32M, M24C65),
        // Frank Thomas Big Hurt Baseball. Game: it fills all 8 KB.
        listing(b"T-81476 ", Acclaim32M, M24C65),
        // Micro Machines 2: Turbo Tournament. Game: it fills 1 KB. Genesis
        // Plus GX gives it a 24C16.
        listing(b"T-120096", Codemasters, M24C08),
        // Brian Lara Cricket. Game: it uses 1 KB, with one-byte addresses,
        // where MAME gives it a 24C65.
        listing(b"T-120106", Codemasters, M24C08),
        // Brian Lara Cricket 96 and Shane Warne Cricket. Game: they fill
        // 8 KB, 64 bytes at once.
        listing(b"T-120146", Codemasters, M24C65),
        // Micro Machines Military. Game: it fills 1 KB.
        unnumbered(*b"DNLD", [0x16, 0x8B], M24C08),
        // Micro Machines Turbo Tournament 96. Game: it fills 2 KB.
        unnumbered(*b"DNLD", [0x16, 0x5E], M24C16),
    ]
};

/// Bill Walsh College Football, whose header describes 8 KB of battery RAM
/// its board does not have.
const WRONG_HEADER: &[u8; 8] = b"T-50606 ";

/// A cartridge's serial EEPROM.
#[derive(Clone, Debug)]
pub struct CartridgeEeprom {
    board: Board,
    chip: Chip,
    state: CartridgeEepromState,
    dirty: bool,
}

impl CartridgeEeprom {
    /// The EEPROM of the cartridge `rom` is from, as it left the factory.
    ///
    /// A header that describes RAM is believed over the table: Rockman Mega
    /// World was sold with either, under one serial number.
    #[must_use]
    pub fn identify(rom: &[u8]) -> Option<Self> {
        let serial = rom.get(SERIAL)?;
        let checksum = rom.get(CHECKSUM)?;
        let found = CARTRIDGES.iter().find(|listed| {
            listed.serial == serial
                && listed
                    .opening
                    .is_none_or(|(first, sum)| rom.starts_with(&first) && checksum == sum)
        })?;
        let has_ram = serial != WRONG_HEADER && CartridgeRam::from_header(rom).is_some();
        (!has_ram).then(|| Self::new(found.board, found.chip))
    }

    fn new(board: Board, chip: Chip) -> Self {
        Self {
            board,
            chip,
            state: CartridgeEepromState {
                bytes: vec![UNWRITTEN; chip.size().into()],
                scl: true,
                sda: true,
                pulls_low: false,
                phase: Phase::Standby,
                clocks: 0,
                shift: 0,
                address: 0,
                page: vec![None; chip.page()],
                page_start: 0,
                busy_until: 0,
                selected: board != Board::Acclaim32M,
            },
            dirty: false,
        }
    }

    /// The word at `address`, or `None` where the chip does not answer.
    pub(crate) fn read_word(&self, address: u32, open_bus: u16) -> Option<u16> {
        let sda = u16::from(self.line());
        let one_bit = |bit: u32| Some(open_bus & !(1 << bit) | sda << bit);
        match (self.board, address) {
            (Board::Sega, 0x20_0000..=0x3F_FFFF) => one_bit(0),
            (Board::ElectronicArts, 0x20_0000..=0x3F_FFFF) => one_bit(7),
            (Board::Acclaim16M, 0x20_0000..=0x3F_FFFF) => one_bit(1),
            (Board::Acclaim32M, 0x20_0000..=0x2F_FFFF) if self.state.selected => one_bit(0),
            (Board::Codemasters, 0x38_0000..=0x3F_FFFF) => Some(0xFF7F | sda << 7),
            _ => None,
        }
    }

    /// A write, on the master clock `now`. A byte is on both halves of
    /// `value`, as the 68000 puts it.
    pub(crate) fn write(&mut self, address: u32, value: u16, is_word: bool, now: u64) {
        let low_byte = is_word || address & 1 == 1;
        let bit = |n: u32| value >> n & 1 != 0;
        let (scl, sda) = match (self.board, address) {
            (Board::Sega, 0x20_0000..=0x3F_FFFF) if low_byte => (bit(1), bit(0)),
            (Board::ElectronicArts, 0x20_0000..=0x3F_FFFF) if low_byte => (bit(6), bit(7)),
            (Board::Acclaim16M, 0x20_0000..=0x3F_FFFF) => (bit(1), bit(0)),
            (Board::Acclaim32M, 0x20_0000..=0x2F_FFFF) => {
                if is_word {
                    self.state.selected = !bit(0);
                    return;
                }
                if low_byte {
                    (self.state.scl, bit(0))
                } else {
                    (bit(0), self.state.sda)
                }
            }
            (Board::Codemasters, 0x30_0000..=0x37_FFFF) => (bit(1), bit(0)),
            _ => return,
        };
        self.drive(scl, sda, now);
    }

    /// The level on SDA: low if either end pulls it there.
    fn line(&self) -> bool {
        self.state.sda && !self.state.pulls_low
    }

    /// Put new levels on the wires.
    fn drive(&mut self, scl: bool, sda: bool, now: u64) {
        let (old_scl, old_line) = (self.state.scl, self.line());
        self.state.scl = scl;
        self.state.sda = sda;
        if now < self.state.busy_until {
            return;
        }
        let line = self.line();
        match (old_scl, scl) {
            (true, true) if old_line && !line => self.start(),
            (true, true) if !old_line && line => self.stop(now),
            (false, true) => self.clock_rises(line),
            (true, false) => self.clock_falls(),
            _ => {}
        }
    }

    fn start(&mut self) {
        self.state.page.fill(None);
        self.state.phase = Phase::Control;
        self.state.clocks = 0;
        self.state.pulls_low = false;
    }

    fn stop(&mut self, now: u64) {
        // SCL has risen once since the last acknowledge, for the stop
        // itself. A stop inside a byte abandons the write.
        if self.state.phase == Phase::Write && self.state.clocks <= 1 {
            self.store_page(now);
        }
        self.state.page.fill(None);
        self.state.phase = Phase::Standby;
        self.state.pulls_low = false;
    }

    /// Start the write cycle, if there is anything to write.
    fn store_page(&mut self, now: u64) {
        let mut rows = 0;
        let row = usize::from(self.chip.row());
        for (n, waiting) in self.state.page.chunks(row).enumerate() {
            rows += u64::from(waiting.iter().any(Option::is_some));
            let start = usize::from(self.state.page_start) + n * row;
            for (i, value) in waiting.iter().enumerate() {
                if let Some(value) = *value {
                    let address = (start + i) % self.state.bytes.len();
                    self.dirty |= self.state.bytes[address] != value;
                    self.state.bytes[address] = value;
                }
            }
        }
        if rows > 0 {
            self.state.busy_until = now + rows * self.chip.write_cycle_mclks();
        }
    }

    /// The receiver samples SDA.
    fn clock_rises(&mut self, line: bool) {
        self.state.clocks += 1;
        if self.state.phase == Phase::Read {
            if self.state.clocks == 9 && line {
                // The console did not acknowledge: it wants no more.
                self.state.phase = Phase::Standby;
            }
        } else if self.state.clocks <= 8 {
            self.state.shift = self.state.shift << 1 | u8::from(line);
        }
    }

    /// The sender puts the next bit on SDA.
    fn clock_falls(&mut self) {
        if self.state.phase == Phase::Standby {
            self.state.clocks = 0;
            self.state.pulls_low = false;
            return;
        }
        if self.state.clocks == 9 {
            self.state.clocks = 0;
            if self.state.phase == Phase::Read {
                self.state.shift = self.state.bytes[usize::from(self.state.address)];
                self.state.address = (self.state.address + 1) % self.chip.size();
            }
        }
        let sending = self.state.phase == Phase::Read;
        self.state.pulls_low = match self.state.clocks {
            8 if !sending => self.take_byte(),
            bit @ 0..=7 if sending => self.state.shift & 0x80 >> bit == 0,
            _ => false,
        };
    }

    /// Act on a byte from the console. Whether to acknowledge it.
    fn take_byte(&mut self) -> bool {
        let byte = self.state.shift;
        let size = self.chip.size();
        let read = byte & 1 != 0;
        match self.state.phase {
            Phase::Control if self.chip == Chip::X24C01 => {
                self.state.address = u16::from(byte >> 1);
                self.state.phase = if read { Phase::Read } else { Phase::Write };
                self.open_page();
            }
            Phase::Control if byte >> 4 == 0b1010 => {
                if self.chip != Chip::M24C65 {
                    let block = u16::from(byte >> 1 & 0b111) << 8;
                    self.state.address = (block | self.state.address & 0xFF) % size;
                }
                self.state.phase = match (read, self.chip) {
                    (true, _) => Phase::Read,
                    (false, Chip::M24C65) => Phase::AddressHigh,
                    (false, _) => Phase::AddressLow,
                };
            }
            Phase::AddressHigh if byte & 0x80 == 0 => {
                self.state.address = (u16::from(byte) << 8) % size;
                self.state.phase = Phase::AddressLow;
            }
            Phase::AddressLow => {
                self.state.address = self.state.address & 0xFF00 | u16::from(byte);
                self.state.phase = Phase::Write;
                self.open_page();
            }
            Phase::Write => {
                let page = self.state.page.len() as u16;
                let offset = (self.state.address.wrapping_sub(self.state.page_start) % size) % page;
                self.state.page[usize::from(offset)] = Some(byte);
                self.state.address = (self.state.page_start + (offset + 1) % page) % size;
            }
            _ => {
                self.state.phase = Phase::Standby;
                return false;
            }
        }
        true
    }

    /// Point the page buffer at the row the address is in.
    fn open_page(&mut self) {
        self.state.page_start = self.state.address & !(self.chip.row() - 1);
    }

    /// The console's reset line. It does not reach the chip.
    pub fn reset(&mut self) {
        self.state.selected = self.board != Board::Acclaim32M;
    }

    /// Switch the cartridge off and on. Only the contents stay.
    pub fn power_cycle(&mut self) {
        let bytes = std::mem::take(&mut self.state.bytes);
        self.state = CartridgeEepromState {
            bytes,
            ..Self::new(self.board, self.chip).state
        };
    }

    /// The chip's contents.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.state.bytes
    }

    /// Whether the contents have changed since they were last loaded.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Load the contents. False, with nothing done, if `bytes` is not the
    /// size of the chip.
    pub fn load(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() != self.state.bytes.len() {
            return false;
        }
        self.state.bytes.copy_from_slice(bytes);
        self.dirty = false;
        true
    }

    /// What a save state holds.
    #[must_use]
    pub fn state(&self) -> &CartridgeEepromState {
        &self.state
    }

    /// Go back to a saved `state`. False, with nothing done, if it is not a
    /// state of this chip.
    pub fn restore(&mut self, state: CartridgeEepromState) -> bool {
        let size = self.chip.size();
        if state.bytes.len() != usize::from(size)
            || state.page.len() != self.chip.page()
            || state.address >= size
            || state.page_start >= size
            || state.clocks > 9
        {
            return false;
        }
        self.dirty |= state.bytes != self.state.bytes;
        self.state = state;
        true
    }
}

#[cfg(test)]
#[path = "cartridge_eeprom_tests.rs"]
mod tests;
