//! The Zorro II boards behind the Autoconfig probe window, in slot order.
//!
//! Every unconfigured board would answer at `$E80000`, so each waits for the
//! one before it. A board passes CONFIG-OUT to the next once it has a base
//! address or has been told to shut up (*Amiga Hardware Reference Manual*,
//! 1989, appendix G). On the A2000 the chain runs from slot 1 to slot 5
//! (*A500/A2000 Technical Reference Manual*, Commodore, 1987).

use emu198x_commodore_amiga_autoconfig::AutoconfigBoard;
use serde::{Deserialize, Serialize};

/// Autoconfig boards in the order the chain reaches them.
///
/// Saves used to hold `Option<AutoconfigBoard>` here. In postcard, a list of
/// no boards or one board has the same bytes, so those saves still load.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct AutoconfigChain(Vec<AutoconfigBoard>);

impl AutoconfigChain {
    pub(crate) fn boards(&self) -> &[AutoconfigBoard] {
        &self.0
    }

    /// Fit a board in the next slot.
    pub(crate) fn push(&mut self, board: AutoconfigBoard) {
        self.0.push(board);
    }

    /// Read the probe window. Only the first unconfigured board sees it.
    pub(crate) fn read_probe_word(&self, offset: u16) -> u16 {
        self.0
            .iter()
            .find(|board| board.visible_in_probe_window())
            .map_or(0xFFFF, |board| board.read_word(offset))
    }

    /// Write the probe window. Only the first unconfigured board sees it.
    pub(crate) fn write_probe_word(&mut self, offset: u16, value: u16) {
        if let Some(board) = self
            .0
            .iter_mut()
            .find(|board| board.visible_in_probe_window())
        {
            board.write_word(offset, value);
        }
    }

    /// Read a byte of mapped board memory, or `None` where no board answers.
    pub(crate) fn read_ram_byte(&self, addr: u32) -> Option<u8> {
        self.0.iter().find_map(|board| board.read_ram_byte(addr))
    }

    /// Write a byte of mapped board memory. `false` where no board answers.
    pub(crate) fn write_ram_byte(&mut self, addr: u32, value: u8) -> bool {
        let Some(board) = self
            .0
            .iter_mut()
            .find(|board| board.contains_ram_address(addr))
        else {
            return false;
        };
        board.write_ram_byte(addr, value);
        true
    }

    /// Unconfigure every board, which keeps its memory.
    pub(crate) fn reset(&mut self) {
        for board in &mut self.0 {
            board.reset();
        }
    }
}

impl From<Option<AutoconfigBoard>> for AutoconfigChain {
    fn from(board: Option<AutoconfigBoard>) -> Self {
        Self(board.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_with_no_board_or_one_keeps_its_bytes() {
        let mut configured = AutoconfigBoard::fast_ram(64);
        configured.write_word(0x4A, 0x0000);
        configured.write_word(0x48, 0x2000);
        configured.write_ram_byte(0x0020_0042, 0xA5);
        for old in [None, Some(configured)] {
            let saved = postcard::to_allocvec(&old).expect("save");
            let chain: AutoconfigChain = postcard::from_bytes(&saved).expect("load");
            assert_eq!(chain.boards().len(), usize::from(old.is_some()));
            assert_eq!(postcard::to_allocvec(&chain).expect("save"), saved);
        }
    }
}
