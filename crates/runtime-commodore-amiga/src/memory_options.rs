//! The memory each Amiga could be fitted with.
//!
//! [`Model::memory_choices`] lists the sizes of each kind of RAM that a model's
//! own hardware could take, and [`AmigaConfig::with_memory`] fits them.
//!
//! # Sources
//!
//! - **The expansion area holds 8 MiB on every model.** It runs from `$200000`
//!   to `$9FFFFF`, and one Autoconfig board offers 64 KiB to 8 MiB in powers of
//!   two (Commodore, *A500/A2000 Technical Reference Manual*, 1987). The *A1000
//!   Service Manual* calls that machine "configurable to 8M".
//! - **`$C00000` memory runs to `$D7FFFF`**, which is 1.5 MiB. The A501 fits
//!   512 KiB of it in an A500, and larger boards had room for the rest.
//! - **An A500 Plus has none.** It maps the A501 as chip RAM (*A500 Plus
//!   Service Manual*, October 1991). The A600's trapdoor adds chip RAM too.
//! - **An A2000 rev 6 has 1 MiB on its board.** Jumper J101 gives Agnus address
//!   line A19, which makes it all chip RAM, or A23, which puts 512 KiB of it at
//!   `$C00000` (*A500/A2000 Technical Reference Manual*, section 7.4).
//! - **An A600 has the same 8 MiB** when no memory card is fitted: 2 MiB of
//!   expansion space, and the card's 6 MiB (Commodore, *Gayle Specification*,
//!   10 July 1991, section 17).
//! - **An A1200 takes 1 or 2 MiB of chip RAM and up to 8 MiB of fast RAM**
//!   (*A1200 User's Guide*, 1992). An accelerator could hold more, outside the
//!   68EC020's 24-bit address space.
//! - **An A2000 has five Zorro II slots** on one configuration chain, so its
//!   8 MiB can be spread over up to five boards (*A500/A2000 Technical Reference
//!   Manual*, 1987). Every other model here takes one board.
//! - **A GVP A530 holds its own fast RAM:** 1, 2, 4 or 8 MiB (*A530 Turbo User's
//!   Guide*, 1992).
//!
//! Fast RAM is a 16-bit Zorro II board, except on two models. The A530 has its
//! own 32-bit RAM. An A1200's goes in its CPU slot, which is also 32 bits wide.
//! Commodore gave that slot 4 MiB, and 4 MiB of 16-bit RAM to the PCMCIA slot;
//! here the CPU slot takes all 8 MiB.

use gvp_a530::{A530Config, A530RamSize};

use crate::amiga_model::{Accelerator, AmigaConfig, ZORRO_II_SLOTS};
use crate::profiles::Model;

/// Every size of Autoconfig memory board, and no board, in KiB.
const AUTOCONFIG: &[u32] = &[0, 64, 128, 256, 512, 1024, 2048, 4096, 8192];

/// The expansion area from `$200000` to `$9FFFFF`, in KiB.
const EXPANSION_KB: u32 = 8192;

/// The sizes of each kind of RAM that a model can be fitted with, in KiB.
///
/// A size of zero means that the model can go without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryChoices {
    /// Chip RAM, which the custom chips and the processor share.
    pub chip_kb: &'static [u32],
    /// "Slow" RAM at `$C00000`.
    pub slow_kb: &'static [u32],
    /// Fast RAM, which only the processor uses.
    pub fast_kb: &'static [u32],
}

impl Model {
    /// The memory this model could be fitted with.
    #[must_use]
    pub const fn memory_choices(self) -> MemoryChoices {
        const TRAPDOOR: &[u32] = &[0, 512, 1024, 1536];
        let (chip_kb, slow_kb, fast_kb): (&[u32], &[u32], &[u32]) = match self {
            Self::A1000OcsPal | Self::A1000OcsNtsc => (&[256, 512], &[0], AUTOCONFIG),
            Self::A500OcsPal | Self::A500OcsNtsc | Self::A500OcsPalA501 | Self::A500OcsNtscA501 => {
                (&[512], TRAPDOOR, AUTOCONFIG)
            }
            Self::A500OcsPalMaxed | Self::A500OcsNtscMaxed => (&[512, 1024], TRAPDOOR, AUTOCONFIG),
            Self::A500OcsPalGvpA530 | Self::A500OcsNtscGvpA530 => {
                (&[512], TRAPDOOR, &[1024, 2048, 4096, 8192])
            }
            Self::A2000OcsPal | Self::A2000OcsNtsc => (&[512, 1024], &[0, 512], AUTOCONFIG),
            Self::A500PlusEcsPal
            | Self::A500PlusEcsNtsc
            | Self::A600EcsPal
            | Self::A600EcsNtsc
            | Self::A1200AgaPal
            | Self::A1200AgaNtsc => (&[1024, 2048], &[0], AUTOCONFIG),
        };
        MemoryChoices {
            chip_kb,
            slow_kb,
            fast_kb,
        }
    }
}

impl AmigaConfig {
    /// This configuration with other sizes of RAM, in KiB. `None` keeps the
    /// size it has.
    ///
    /// On an A500 with a GVP A530, `fast_kb` sets the accelerator's own RAM.
    ///
    /// # Errors
    ///
    /// Says which sizes the model takes when it could not hold the one asked
    /// for.
    pub fn with_memory(
        self,
        chip_kb: Option<u32>,
        slow_kb: Option<u32>,
        fast_kb: Option<u32>,
    ) -> Result<Self, String> {
        let model = self.model();
        let choices = model.memory_choices();
        let check = |kind: &str, asked: Option<u32>, sizes: &[u32]| match asked {
            Some(size) if !sizes.contains(&size) => Err(refusal(model, kind, size, sizes)),
            _ => Ok(()),
        };
        check("chip", chip_kb, choices.chip_kb)?;
        check("slow", slow_kb, choices.slow_kb)?;
        check("fast", fast_kb, choices.fast_kb)?;

        let mut ram = self.ram();
        ram.chip_kb = chip_kb.unwrap_or(ram.chip_kb);
        ram.slow_kb = slow_kb.unwrap_or(ram.slow_kb);
        if matches!(model, Model::A2000OcsPal | Model::A2000OcsNtsc)
            && ram.chip_kb + ram.slow_kb > 1024
        {
            return Err(format!(
                "the {} has 1M on its board: slow RAM of 512K leaves 512K of chip RAM",
                model.display_name()
            ));
        }

        let Some(fast_kb) = fast_kb else {
            let mut config = self.with_ram(ram);
            config.fast_boards_kb = self.fast_boards_kb;
            return Ok(config);
        };
        if let Some(Accelerator::GvpA530(board)) = self.accelerator() {
            let size = u8::try_from(fast_kb / 1024)
                .ok()
                .and_then(A530RamSize::from_mib)
                .ok_or_else(|| refusal(model, "fast", fast_kb, choices.fast_kb))?;
            let board = with_a530_ram(board, size);
            return Ok(Self::new(
                model,
                ram,
                self.cpu(),
                Some(Accelerator::GvpA530(board)),
            ));
        }
        ram.fast_kb = fast_kb;
        Ok(self.with_ram(ram))
    }

    /// This configuration with its fast RAM on several Zorro II boards, one
    /// for each size in KiB, fitted in that order.
    ///
    /// A single size means the same as it does to
    /// [`with_memory`](Self::with_memory), on every model.
    ///
    /// # Errors
    ///
    /// Says why when the model takes only one board, there are more boards
    /// than slots, no board comes in one of the sizes, or the sizes come to
    /// more than the 8 MiB that the expansion area holds.
    pub fn with_fast_boards(self, sizes_kb: &[u32]) -> Result<Self, String> {
        if let &[size] = sizes_kb {
            return self.with_memory(None, None, Some(size));
        }
        let model = self.model();
        let name = model.display_name();
        if !matches!(model, Model::A2000OcsPal | Model::A2000OcsNtsc) {
            return Err(format!(
                "the {name} takes one fast RAM size, not {}: only the A2000 has \
                 slots for several boards",
                sizes_kb.len()
            ));
        }
        if sizes_kb.len() > ZORRO_II_SLOTS {
            return Err(format!(
                "the {name} has {ZORRO_II_SLOTS} Zorro II slots, not enough for {} boards",
                sizes_kb.len()
            ));
        }
        let boards = &AUTOCONFIG[1..];
        if let Some(&size) = sizes_kb.iter().find(|size| !boards.contains(size)) {
            return Err(refusal(model, "fast", size, boards));
        }
        let total: u32 = sizes_kb.iter().sum();
        if total > EXPANSION_KB {
            return Err(format!(
                "the {name} has room for {} of expansion memory, not {}",
                size_text(EXPANSION_KB),
                size_text(total)
            ));
        }
        let mut ram = self.ram();
        ram.fast_kb = total;
        let mut config = self.with_ram(ram);
        config.fast_boards_kb[..sizes_kb.len()].copy_from_slice(sizes_kb);
        Ok(config)
    }

    /// The size in KiB of each generic Zorro II RAM board, in the order they
    /// are fitted. Empty when there is none; an A530's own RAM isn't one.
    #[must_use]
    pub fn fast_boards_kb(self) -> Vec<u32> {
        if self.has_several_fast_boards() {
            return self
                .fast_boards_kb
                .into_iter()
                .filter(|&size| size != 0)
                .collect();
        }
        // The board is the largest that the asked-for size can fill.
        AUTOCONFIG
            .iter()
            .rev()
            .copied()
            .find(|&size| size != 0 && self.ram().fast_kb >= size)
            .into_iter()
            .collect()
    }

    pub(crate) const fn has_several_fast_boards(&self) -> bool {
        self.fast_boards_kb[0] != 0
    }
}

/// The same A530 board with another size of RAM on it.
pub(crate) const fn with_a530_ram(board: A530Config, size: A530RamSize) -> A530Config {
    A530Config::new(size, board.serial())
        .with_cache_enabled(board.cache_enabled())
        .with_autoboot_enabled(board.autoboot_enabled())
}

/// Why a size was refused, and what the model takes instead.
fn refusal(model: Model, kind: &str, asked: u32, sizes: &[u32]) -> String {
    let name = model.display_name();
    let asked = size_text(asked);
    if sizes == [0] {
        return format!("the {name} takes no {kind} RAM, so not {asked}");
    }
    let sizes: Vec<String> = sizes.iter().map(|&size| size_text(size)).collect();
    format!(
        "the {name} takes {kind} RAM of {}, not {asked}",
        sizes.join(", ")
    )
}

/// A size as the command line writes it: `512K`, `2M` or `0`.
fn size_text(kib: u32) -> String {
    if kib == 0 {
        "0".to_owned()
    } else if kib.is_multiple_of(1024) {
        format!("{}M", kib / 1024)
    } else {
        format!("{kib}K")
    }
}
