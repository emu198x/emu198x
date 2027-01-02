use super::*;

/// A console working a chip's two wires, on Sega's board.
struct Console {
    eeprom: CartridgeEeprom,
    now: u64,
}

impl Console {
    fn new(chip: Chip) -> Self {
        Self {
            eeprom: CartridgeEeprom::new(Board::Sega, chip),
            now: 0,
        }
    }

    fn wires(&mut self, scl: u16, sda: u16) {
        self.now += 300;
        self.eeprom
            .write(0x20_0001, scl << 1 | sda, false, self.now);
    }

    fn sda(&self) -> u16 {
        self.eeprom.read_word(0x20_0001, 0).expect("the chip") & 1
    }

    fn start(&mut self) {
        self.wires(0, 1);
        self.wires(1, 1);
        self.wires(1, 0);
    }

    fn stop(&mut self) {
        self.wires(0, 0);
        self.wires(1, 0);
        self.wires(1, 1);
    }

    /// One clock with the console putting `bit` on SDA, and what was there.
    fn clock(&mut self, bit: u16) -> u16 {
        self.wires(0, self.eeprom.state.sda.into());
        self.wires(0, bit);
        self.wires(1, bit);
        self.sda()
    }

    /// Send a byte. Whether the chip acknowledges it.
    fn send(&mut self, byte: u8) -> bool {
        for bit in (0..8).rev() {
            self.clock(u16::from(byte >> bit & 1));
        }
        self.clock(1) == 0
    }

    fn receive(&mut self, acknowledge: bool) -> u8 {
        let byte = (0..8).fold(0, |byte, _| byte << 1 | self.clock(1) as u8);
        self.clock(u16::from(!acknowledge));
        byte
    }

    /// Start, then send bytes the chip must acknowledge.
    fn command(&mut self, bytes: &[u8]) {
        self.start();
        for byte in bytes {
            assert!(self.send(*byte), "{byte:02X} not acknowledged");
        }
    }

    fn store(&mut self, bytes: &[u8]) {
        self.command(bytes);
        self.stop();
        self.now = self.eeprom.state.busy_until;
    }

    fn receive_all(&mut self, len: usize) -> Vec<u8> {
        let bytes = (0..len).map(|n| self.receive(n + 1 < len)).collect();
        self.stop();
        bytes
    }
}

#[test]
fn an_x24c01_takes_its_address_in_the_first_byte() {
    let mut console = Console::new(Chip::X24C01);
    console.store(&[0x45 << 1, 0xA5]);
    assert_eq!(console.eeprom.bytes()[0x45], 0xA5);
    console.command(&[0x45 << 1 | 1]);
    assert_eq!(console.receive_all(1), [0xA5]);
    // The console ended that read, so the chip has let SDA go.
    assert_eq!(console.sda(), 1);
}

#[test]
fn a_page_write_wraps_within_its_page() {
    for (chip, command, expected) in [
        (Chip::X24C01, &[2 << 1][..], [3, 4, 5, 2, 0xFF, 0xFF]),
        (Chip::X24C02, &[0xA0, 2], [3, 4, 5, 2, 0xFF, 0xFF]),
        (Chip::M24C02, &[0xA0, 6], [3, 4, 5, 0xFF, 0xFF, 0xFF]),
        (Chip::M24C08, &[0xA0, 14], [3, 4, 5, 0xFF, 0xFF, 0xFF]),
    ] {
        let mut console = Console::new(chip);
        console.store(&[command, &[1, 2, 3, 4, 5]].concat());
        assert_eq!(console.eeprom.bytes()[..6], expected, "{chip:?}");
    }
}

#[test]
fn the_address_counter_stays_in_the_page_it_wrote() {
    let mut console = Console::new(Chip::M24C08);
    console.store(&[0xA0, 14, 0x11, 0x22]);
    console.eeprom.state.bytes[0] = 0x33;
    console.command(&[0xA1]);
    assert_eq!(console.receive_all(1), [0x33]);
}

/// The 24C65 data sheet's own example: 64 bytes from byte 2 of a row fill
/// the rest of its cache and then that row's first two bytes.
#[test]
fn a_24c65_stores_eight_rows_from_wherever_it_starts() {
    let mut console = Console::new(Chip::M24C65);
    let data: Vec<u8> = (0..64).collect();
    console.command(&[&[0xA0, 0x12, 0x1A][..], &data].concat());
    console.stop();
    assert_eq!(
        console.eeprom.state.busy_until - console.now,
        8 * 2 * MCLKS_PER_MS
    );
    let stored = &console.eeprom.bytes()[0x1218..0x1258];
    assert_eq!(stored[..4], [62, 63, 0, 1]);
    assert_eq!(stored[63], 61);
    assert_eq!(console.eeprom.bytes()[0x1258], UNWRITTEN);
}

#[test]
fn a_read_goes_on_through_the_chip_and_wraps_at_its_end() {
    for (chip, last, read) in [
        (Chip::X24C01, &[0x7F << 1][..], &[0x7F << 1 | 1][..]),
        (Chip::M24C04, &[0xA2, 0xFF], &[0xA3]),
        (Chip::M24C16, &[0xAE, 0xFF], &[0xAF]),
        (Chip::M24C65, &[0xA0, 0x1F, 0xFF], &[0xA1]),
    ] {
        let mut console = Console::new(chip);
        let size = console.eeprom.bytes().len();
        console.eeprom.state.bytes[size - 1] = 0x11;
        console.eeprom.state.bytes[0] = 0x22;
        console.eeprom.state.bytes[1] = 0x33;
        if chip != Chip::X24C01 {
            console.command(last);
        }
        console.command(read);
        assert_eq!(console.receive_all(3), [0x11, 0x22, 0x33], "{chip:?}");
        assert!(!console.eeprom.dirty(), "{chip:?}");
    }
}

#[test]
fn the_select_bits_reach_every_block_of_the_larger_chips() {
    for (chip, blocks) in [(Chip::M24C04, 2), (Chip::M24C08, 4), (Chip::M24C16, 8)] {
        let mut console = Console::new(chip);
        for block in 0..blocks {
            console.store(&[0xA0 | block << 1, 0x34, block]);
        }
        for block in 0..blocks {
            let address = usize::from(block) << 8 | 0x34;
            assert_eq!(console.eeprom.bytes()[address], block, "{chip:?}");
        }
    }
}

#[test]
fn the_chip_ignores_everything_until_its_write_cycle_ends() {
    for (chip, byte, ms) in [
        (Chip::X24C01, &[0x10, 0x5A][..], 5),
        (Chip::M24C02, &[0xA0, 0x10, 0x5A], 2),
    ] {
        let mut console = Console::new(chip);
        console.command(byte);
        console.stop();
        let end = console.now + ms * MCLKS_PER_MS;
        let mut tries = 0;
        loop {
            console.start();
            let began = console.now;
            if console.send(byte[0]) {
                assert!(began >= end, "{chip:?} answered early");
                break;
            }
            assert!(began < end, "{chip:?} answers once it has finished");
            tries += 1;
        }
        assert!(tries > 10, "{chip:?}");
    }
}

#[test]
fn only_a_stop_after_a_whole_byte_stores_anything() {
    let mut console = Console::new(Chip::M24C02);
    console.command(&[0xA0, 0x10, 0x5A]);
    console.start();
    console.stop();
    assert_eq!(console.eeprom.state.busy_until, 0, "a second start");

    console.command(&[0xA0, 0x10, 0x5A]);
    console.clock(0);
    console.clock(0);
    console.stop();
    assert_eq!(console.eeprom.state.busy_until, 0, "a stop inside a byte");

    console.command(&[0xA0, 0x10]);
    console.stop();
    assert_eq!(console.eeprom.state.busy_until, 0, "no byte");
    assert!(!console.eeprom.dirty());
}

#[test]
fn a_chip_does_not_answer_a_control_byte_for_something_else() {
    let mut console = Console::new(Chip::M24C02);
    console.start();
    assert!(!console.send(0x50));
    assert!(!console.send(0xA0), "until the next start");
    console.command(&[0xA0]);
}

/// A cartridge's header: the first four bytes, the serial number, the
/// checksum and the external RAM field.
fn header(opening: [u8; 4], serial: &[u8; 8], checksum: u16, ram: &[u8; 12]) -> Vec<u8> {
    let mut rom = vec![b' '; 0x200];
    rom[..4].copy_from_slice(&opening);
    rom[SERIAL].copy_from_slice(serial);
    rom[CHECKSUM].copy_from_slice(&checksum.to_be_bytes());
    rom[0x1B0..0x1BC].copy_from_slice(ram);
    rom
}

const NO_FIELD: &[u8; 12] = b"            ";
const EEPROM_FIELD: &[u8; 12] = b"RA\xE8\x40\x00\x20\x00\x01\x00\x20\x00\x01";
const RAM_FIELD: &[u8; 12] = b"RA\xF8\x20\x00\x20\x00\x01\x00\x20\x3F\xFF";

#[test]
fn a_cartridge_is_known_by_its_header() {
    let stack = [0x00, 0xFF, 0xFF, 0xFC];
    let size = |rom: &[u8]| CartridgeEeprom::identify(rom).map(|eeprom| eeprom.bytes().len());
    for (serial, field, expected) in [
        (b"G-4060  ", EEPROM_FIELD, Some(0x80)),
        (b"T-081326", EEPROM_FIELD, Some(0x100)),
        (b"T-120146", NO_FIELD, Some(0x2000)),
        // Rockman Mega World, with an EEPROM and then with battery RAM.
        (b"T-12053 ", EEPROM_FIELD, Some(0x80)),
        (b"T-12053 ", RAM_FIELD, None),
        // Bill Walsh College Football's header is wrong.
        (b"T-50606 ", RAM_FIELD, Some(0x80)),
        // EA Hockey. An NHLPA Hockey 93 prototype has its serial number.
        (b"T-50236 ", NO_FIELD, None),
        // An EEPROM, but wired who knows how.
        (b"T-99999 ", EEPROM_FIELD, None),
    ] {
        let rom = header(stack, serial, 0, field);
        let name = String::from_utf8_lossy(serial);
        assert_eq!(size(&rom), expected, "{name}");
    }
    for (opening, checksum, expected) in [
        (*b"DNLD", 0x168B, Some(0x400)),
        (*b"DNLD", 0x165E, Some(0x800)),
        (*b"DNLD", 0x1234, None),
        // Super Skidmarks has no EEPROM.
        ([0xFF, 0xFF, 0xFF, 0xFC], 0x168B, None),
    ] {
        let rom = header(opening, b"00000000", checksum, NO_FIELD);
        assert_eq!(size(&rom), expected, "{opening:?} {checksum:04X}");
    }
    assert_eq!(size(b""), None);
}

#[test]
fn a_saved_state_must_be_of_the_same_chip() {
    let mut eeprom = CartridgeEeprom::new(Board::Sega, Chip::X24C01);
    let good = eeprom.state().clone();
    for spoil in [
        |state: &mut CartridgeEepromState| state.bytes.push(0),
        |state: &mut CartridgeEepromState| state.page.push(None),
        |state: &mut CartridgeEepromState| state.address = 0x80,
        |state: &mut CartridgeEepromState| state.page_start = 0x80,
        |state: &mut CartridgeEepromState| state.clocks = 10,
    ] {
        let mut bad = good.clone();
        spoil(&mut bad);
        assert!(!eeprom.restore(bad));
    }
    assert!(eeprom.restore(good));
}
