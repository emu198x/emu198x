//! One fixed Europe Mega Drive board of 1991 or later, with the TMSS licence
//! check, over shared wiring.
//!
//! This is the Model 1 board called VA6: the earlier boards' 68000, Z80, VDP,
//! YM2612 and PSG, with a 315-5433 for the I/O chip, which adds the check.
pub use common_sega_mega_drive::{Buttons, Device, Region};
use common_sega_mega_drive::{MegaDriveBoard, MegaDriveCore};
/// Fixed physical wiring.
pub struct Board;
impl MegaDriveBoard for Board {
    const REGION: Region = Region::Europe;
    const MACHINE_ID: &'static str = "sega-mega-drive-europe-tmss";
    const TMSS: bool = true;
}
/// This physical board.
pub type MegaDrive = MegaDriveCore<Board>;

#[cfg(test)]
mod tests {
    use super::*;
    use common_sega_mega_drive::{MegaDriveState, Tmss};

    /// Paints the backdrop red, and copies the version register to $FF0010.
    fn game() -> Vec<u8> {
        include_bytes!("../../../test-data/sega-mega-drive/board-split-v2/native.bin").to_vec()
    }

    /// The same, after what Sega asked of every later game: if the version
    /// register's low nibble is not zero, write "SEGA" to $A14000.
    fn licensed_game() -> Vec<u8> {
        let mut rom = game();
        let check: [u16; 14] = [
            0x1039, 0x00A1, 0x0001, // MOVE.B $A10001,D0
            0x0200, 0x000F, // ANDI.B #$F,D0
            0x670A, // BEQ.S past the write
            0x23FC, 0x5345, 0x4741, 0x00A1, 0x4000, // MOVE.L #"SEGA",$A14000
            0x4EF9, 0x0000, 0x0200, // JMP $200
        ];
        for (i, word) in check.iter().enumerate() {
            rom[0x800 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
        }
        rom[4..8].copy_from_slice(&0x800u32.to_be_bytes());
        rom
    }

    #[test]
    fn a_game_that_writes_the_key_runs_and_sees_a_later_console() {
        let mut m = MegaDrive::new(licensed_game());
        for _ in 0..3 {
            m.run_frame();
        }
        assert_eq!(m.board_id(), "sega-mega-drive-europe-tmss");
        assert_eq!(m.region(), Region::Europe);
        assert_eq!(m.peek(0xff0010), 0xe1);
        assert!(m.framebuffer().contains(&0xffff0000), "guest painted red");
        assert!(!m.tmss().expect("chip").tripped());
    }

    #[test]
    fn a_game_that_does_not_is_stopped_at_the_vdp() {
        let mut m = MegaDrive::new(game());
        for _ in 0..3 {
            m.run_frame();
        }
        assert!(m.tmss().expect("chip").tripped());
        assert!(!m.framebuffer().contains(&0xffff0000), "nothing painted");
        let pc = m.cpu().regs.pc;
        m.reset();
        m.run_frame();
        assert!(
            m.tmss().expect("chip").tripped(),
            "the button is no way out"
        );
        assert_ne!(pc, 0x200);
        assert_eq!(m.peek(0xff0010), 0, "the game never got that far");
    }

    #[test]
    fn a_master_system_cartridge_has_no_licence_to_check() {
        let rom =
            include_bytes!("../../../test-data/sega-mega-drive/board-split-v2/power-base.sms");
        let mut m = MegaDrive::new_power_base(rom.to_vec());
        for _ in 0..3 {
            m.run_frame();
        }
        assert!(m.z80_ram()[0] >= 2, "guest counted VBlank");
    }

    #[test]
    fn state_binding_needs_the_chip_and_the_market() {
        let chip = Tmss::without_boot_rom;
        let state = |region, fitted: bool| {
            let mut state = MegaDriveState::new(game(), region);
            state.tmss = fitted.then(chip);
            MegaDrive::from_state(state)
        };
        for region in [Region::Japan, Region::Americas, Region::Europe] {
            assert_eq!(state(region, true).is_ok(), region == Region::Europe);
            assert!(state(region, false).is_err(), "the earlier board");
        }
    }
}
