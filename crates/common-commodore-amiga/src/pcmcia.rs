//! The PCMCIA slot of an A600 or A1200, from the board's side.
//!
//! Gayle decodes the slot and holds its status and interrupt registers. This
//! holds the card, and decides when the slot answers the processor.
//!
//! # Who answers
//!
//! Section 17 of Commodore's *GAYLE Specification, Gate array for A300/A500+*
//! (10 July 1991) gives the slot's addresses to the card "if CC present", and
//! to Zorro II otherwise. Section 19 says that disabling the slot, in bit 0 of
//! Card Status, also disables "address decoding for the credit card areas". So
//! with no card in the slot, or with the slot disabled, nothing here answers
//! and the rest of the board sees the access as if the slot weren't there.
//!
//! The specification's map is older than the A600 and A1200. The addresses are
//! the ones WinUAE uses and the *Amiga Guru Book* (1993) prints: common memory
//! at `$600000`, attribute memory at `$A00000`, I/O at `$A20000` and card reset
//! at `$A40000`.
//!
//! Fast RAM configured over common memory answers ahead of the card, as in
//! WinUAE. The other windows are always the card's. Kickstart 3.1 avoids the
//! clash: its `card.resource` leaves the slot disabled if it finds RAM at
//! `$600100`. I know of no measurement on a real board.

use emu198x_commodore_gayle::{
    CompactFlashCard, GAYLE_CS_DIS, Gayle, PCMCIA_COMMON_END, PCMCIA_OPEN_BUS, PCMCIA_RESET_START,
    PcmciaCard, PcmciaCardStatus, PcmciaSpace, PcmciaWindow, decode_pcmcia_window,
};
use emu198x_commodore_paula_8364::{IntSource, Paula8364};

use crate::{BusResponse, BusTransaction, RamCard};

/// Gayle's Interrupt Request register.
const INTERRUPT_REQUEST: u32 = 0x00DA_9000;

/// A card that fits the slot.
pub type SlotCard = Box<dyn PcmciaCard + Send>;

/// The card in the slot.
enum Inserted {
    /// A RAM card, which a save can hold.
    Ram(RamCard),
    /// A CompactFlash card, which a save can hold.
    Flash(Box<CompactFlashCard>),
    /// Any other card, which stays outside the save.
    Other(SlotCard),
}

impl Inserted {
    fn card(&self) -> &dyn PcmciaCard {
        match self {
            Self::Ram(card) => card,
            Self::Flash(card) => &**card,
            Self::Other(card) => &**card,
        }
    }

    fn card_mut(&mut self) -> &mut dyn PcmciaCard {
        match self {
            Self::Ram(card) => card,
            Self::Flash(card) => &mut **card,
            Self::Other(card) => &mut **card,
        }
    }

    fn into_card(self) -> SlotCard {
        match self {
            Self::Ram(card) => Box::new(card),
            Self::Flash(card) => card,
            Self::Other(card) => card,
        }
    }
}

/// The slot, and the card in it.
#[derive(Default)]
pub struct PcmciaSlot {
    card: Option<Inserted>,
    /// The card's lines when Gayle last saw them.
    seen: Option<PcmciaCardStatus>,
}

/// What Gayle holds about the slot beyond its four registers, for a save.
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PcmciaSlotState {
    /// Whether the card was held in reset.
    reset: bool,
    /// The card's lines when Gayle last saw them.
    seen: Option<PcmciaCardStatus>,
}

/// What a save needs about a slot with a card in it. A CompactFlash card goes
/// beside it, through [`PcmciaSlot::compact_flash`] and back through
/// [`PcmciaSlot::insert_compact_flash`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PcmciaSlotSave {
    /// The slot's lines.
    pub state: PcmciaSlotState,
    /// How far software has read Gayle's identification.
    pub id_register: u8,
    /// The RAM card and its contents. `None` for any other card, which stays
    /// in the slot when a save is loaded.
    pub ram_card: Option<RamCard>,
}

/// A card that is only its status lines, to show Gayle saved ones.
struct SavedLines(PcmciaCardStatus);

impl PcmciaCard for SavedLines {
    fn status(&self) -> PcmciaCardStatus {
        self.0
    }
    fn read_byte(&self, _space: PcmciaSpace, _offset: u32) -> u8 {
        PCMCIA_OPEN_BUS
    }
    fn write_byte(&mut self, _space: PcmciaSpace, _offset: u32, _val: u8) {}
}

impl PcmciaSlot {
    /// Whether a card is in the slot.
    #[must_use]
    pub fn has_card(&self) -> bool {
        self.card.is_some()
    }

    /// Put `card` in the slot, returning any card it replaces. Gayle sees the
    /// change at the next [`Self::service`].
    pub fn insert(&mut self, card: SlotCard) -> Option<SlotCard> {
        self.card
            .replace(Inserted::Other(card))
            .map(Inserted::into_card)
    }

    /// Put a RAM card in the slot, returning any card it replaces. A save
    /// then holds the card and its contents.
    pub fn insert_ram(&mut self, card: RamCard) -> Option<SlotCard> {
        self.card
            .replace(Inserted::Ram(card))
            .map(Inserted::into_card)
    }

    /// The RAM card in the slot, if that is what is there.
    #[must_use]
    pub fn ram_card(&self) -> Option<&RamCard> {
        match &self.card {
            Some(Inserted::Ram(card)) => Some(card),
            _ => None,
        }
    }

    /// Put a CompactFlash card in the slot, returning any card it replaces. A
    /// save then holds the card and its contents.
    pub fn insert_compact_flash(&mut self, card: CompactFlashCard) -> Option<SlotCard> {
        self.card
            .replace(Inserted::Flash(Box::new(card)))
            .map(Inserted::into_card)
    }

    /// The CompactFlash card in the slot, if that is what is there.
    #[must_use]
    pub fn compact_flash(&self) -> Option<&CompactFlashCard> {
        match &self.card {
            Some(Inserted::Flash(card)) => Some(card),
            _ => None,
        }
    }

    /// Take the card out. Gayle sees the change at the next [`Self::service`].
    pub fn remove(&mut self) -> Option<SlotCard> {
        self.card.take().map(Inserted::into_card)
    }

    /// Run once per system tick: show Gayle the card's lines, let the card
    /// get on with its work, then drive Gayle's interrupt outputs into Paula.
    ///
    /// Gayle's `_INT2` and `_INT6` pins share the board lines that CIA-A and
    /// CIA-B pull, which are Paula's `PORTS` and `EXTER` inputs (Commodore,
    /// A600 and A1200 schematics, 1992). Both stay active until software
    /// clears the change bit in Gayle, so Paula latches them again if only
    /// `INTREQ` is cleared.
    pub fn service(&mut self, gayle: &mut Gayle, paula: &mut Paula8364) {
        if self.card.is_some() || self.seen.is_some() {
            self.service_card(gayle);
        }
        if gayle.irq_register() != 0 {
            if gayle.int2_pending() {
                paula.raise(IntSource::Ports);
            }
            if gayle.int6_pending() {
                paula.raise(IntSource::Exter);
            }
        }
    }

    /// Kept out of [`Self::service`], which most machines run with an empty slot.
    #[inline(never)]
    fn service_card(&mut self, gayle: &mut Gayle) {
        // Gayle sees what the CPU did to the lines first, however soon the card
        // changes them again.
        self.show_lines(gayle);
        if let Some(card) = &mut self.card {
            card.card_mut().service();
        }
    }

    fn show_lines(&mut self, gayle: &mut Gayle) {
        let lines = self.card.as_ref().map(|card| card.card().status());
        if lines != self.seen {
            self.seen = lines;
            gayle.sync_pcmcia_card(self.card.as_ref().map(Inserted::card));
        }
    }

    /// Whether the slot answers a CPU access to `addr`. `fast_ram` says that
    /// Fast RAM is configured there.
    #[must_use]
    pub fn answers(&self, gayle: &Gayle, addr: u32, fast_ram: bool) -> bool {
        decode_pcmcia_window(addr).is_some()
            && !(fast_ram && addr < PCMCIA_COMMON_END)
            && gayle.card_status() & GAYLE_CS_DIS == 0
            && self
                .card
                .as_ref()
                .is_some_and(|card| card.card().status().card_detected)
    }

    /// Run a CPU cycle that [`Self::answers`] claimed.
    pub fn access(&mut self, gayle: &mut Gayle, tx: &BusTransaction) -> BusResponse {
        let card = self.card.as_mut().map(Inserted::card_mut);
        match (tx.is_read, tx.is_word) {
            (true, true) => BusResponse::Word(gayle.read_pcmcia_word(card, tx.addr)),
            (true, false) => BusResponse::Byte(gayle.read_pcmcia(card, tx.addr)),
            (false, true) => {
                gayle.write_pcmcia_word(card, tx.addr, tx.data);
                BusResponse::WriteAck
            }
            (false, false) => {
                gayle.write_pcmcia(card, tx.addr, tx.data as u8);
                BusResponse::WriteAck
            }
        }
    }

    /// The word a CPU read would get, without releasing card reset.
    #[must_use]
    pub fn peek_word(&self, gayle: &Gayle, addr: u32) -> u16 {
        match (&self.card, decode_pcmcia_window(addr)) {
            (Some(card), Some(PcmciaWindow::Space { space, offset }))
                if !gayle.pcmcia_reset_asserted() =>
            {
                card.card().read_word(space, offset)
            }
            _ => u16::from(PCMCIA_OPEN_BUS) * 0x0101,
        }
    }

    /// Reset Gayle with the card still in the slot.
    ///
    /// "All registers are set to zero at reset time" (section 19), so the
    /// card's lines read as they are, but no change is latched for them.
    /// Gayle also lets go of a card that software was holding in reset.
    pub fn reset_gayle(&mut self, gayle: &mut Gayle) {
        if gayle.pcmcia_reset_asserted()
            && let Some(card) = &mut self.card
        {
            card.card_mut().set_reset(false);
        }
        gayle.reset();
        self.seen = None;
        self.show_lines(gayle);
        gayle.write(INTERRUPT_REQUEST, 0);
    }

    /// Move the card from a board that has been switched off and on again.
    pub fn power_cycle_from(&mut self, previous: &mut Self, gayle: &mut Gayle) {
        if let Some(mut card) = previous.card.take() {
            card.card_mut().set_reset(true);
            card.card_mut().set_reset(false);
            self.card = Some(card);
            self.reset_gayle(gayle);
        }
    }

    /// Move the card from the board that a loaded save replaces, unless the
    /// save held a card itself. If its lines aren't the saved ones, Gayle sees
    /// them change.
    pub fn keep_card_from(&mut self, previous: &mut Self) {
        if self.card.is_none() {
            self.card = previous.card.take();
        }
    }

    /// The state to save beside Gayle's registers, or `None` when those are
    /// enough.
    #[must_use]
    pub fn save(&self, gayle: &Gayle) -> Option<PcmciaSlotSave> {
        let state = PcmciaSlotState {
            reset: gayle.pcmcia_reset_asserted(),
            seen: self.seen,
        };
        (state.reset || self.card.is_some() || self.seen.is_some()).then(|| PcmciaSlotSave {
            state,
            id_register: gayle.id_register(),
            ram_card: self.ram_card().cloned(),
        })
    }

    /// Restore the state onto a Gayle that has just had its registers
    /// restored. `None` is a slot that was empty and not in reset.
    pub fn restore(&mut self, gayle: &mut Gayle, save: Option<PcmciaSlotSave>) {
        let state = save.as_ref().map(|save| save.state);
        if let Some(save) = save {
            gayle.restore_id_register(save.id_register);
            self.card = save.ram_card.map(Inserted::Ram);
        }
        self.seen = state.and_then(|state| state.seen);
        self.correct_ram_card_ready();
        if let Some(lines) = self.seen {
            // The change bits are already in the registers.
            let changes = gayle.irq_register();
            gayle.sync_pcmcia_card(Some(&SavedLines(lines)));
            gayle.write(INTERRUPT_REQUEST, changes);
        }
        if state.is_some_and(|state| state.reset) {
            gayle.write_pcmcia(None, PCMCIA_RESET_START, 0);
        }
    }

    /// Up to release 0.92.0, a RAM card that was ready showed Gayle a busy
    /// line, and a save kept that. Correct it, so that Gayle doesn't see the
    /// line change as the save loads and interrupt the program.
    fn correct_ram_card_ready(&mut self) {
        let Some(ready) = self.ram_card().map(PcmciaCard::status) else {
            return;
        };
        let busy = PcmciaCardStatus {
            irq_pending: true,
            ..ready
        };
        if self.seen == Some(busy) {
            self.seen = Some(ready);
        }
    }
}
