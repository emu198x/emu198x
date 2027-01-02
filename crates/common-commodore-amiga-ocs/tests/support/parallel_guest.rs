//! A ROM that talks to the parallel port through the CIA registers alone. It
//! sends [`SENT`], a byte for each FLAG interrupt, then turns the port round
//! and stores a byte from it at [`RECEIVED_AT`] for each interrupt after that.

pub const SENT: &[u8] = b"\x00\xFF\x55PAR:";
pub const RECEIVED_AT: u32 = 0x2000;
/// Where the program keeps every interrupt flag it has read from CIA-A.
#[allow(dead_code)] // Only the board's test reads it.
pub const FLAGS_AT: u32 = 0x1000;

const ROM_BASE: u32 = 0x00FC_0000;
const START: usize = 0x100;
const INTERRUPT: usize = 0x200;
const DATA: usize = 0x300;

#[rustfmt::skip]
pub fn rom() -> Vec<u8> {
    let address = |offset: usize| {
        let at = ROM_BASE + offset as u32;
        [(at >> 16) as u16, at as u16]
    };
    let [data_high, data_low] = address(DATA);
    let [interrupt_high, interrupt_low] = address(INTERRUPT);
    let start = [
        0x13FC, 0x0003, 0x00BF, 0xE201, // move.b #3,$BFE201: OVL and LED out
        0x13FC, 0x0002, 0x00BF, 0xE001, // move.b #2,$BFE001: RAM at 0
        0x21FC, interrupt_high, interrupt_low, 0x0068, // move.l #interrupt,$68
        0x13FC, 0x0000, 0x0000, 0x1000, // move.b #0,FLAGS_AT
        0x13FC, 0x00FF, 0x00BF, 0xE301, // move.b #$FF,$BFE301: port B out
        0x13FC, 0x0090, 0x00BF, 0xED01, // move.b #$90,$BFED01: FLAG interrupts
        0x33FC, 0xC008, 0x00DF, 0xF09A, // move.w #$C008,$DFF09A: level 2 on
        0x41F9, data_high, data_low,    // lea data,a0
        0x43F8, RECEIVED_AT as u16,     // lea RECEIVED_AT,a1
        0x7C00 | SENT.len() as u16,     // moveq #SENT.len(),d6
        0x13D8, 0x00BF, 0xE101,         // move.b (a0)+,$BFE101: the first byte
        0x46FC, 0x2000,                 // move #$2000,sr
        0x60FE,                         // bra.s *
    ];
    let interrupt = [
        0x1039, 0x00BF, 0xED01,         // move.b $BFED01,d0: what, and clear it
        0x8138, 0x1000,                 // or.b d0,FLAGS_AT
        0x33FC, 0x0008, 0x00DF, 0xF09C, // move.w #8,$DFF09C
        0x4A06,                         // tst.b d6
        0x6716,                         // beq.s receive
        0x5306,                         // subq.b #1,d6
        0x6708,                         // beq.s turn
        0x13D8, 0x00BF, 0xE101,         // move.b (a0)+,$BFE101
        0x4E73,                         // rte
        0x13FC, 0x0000, 0x00BF, 0xE301, // turn: move.b #0,$BFE301: port B in
        0x4E73,                         // rte
        0x12F9, 0x00BF, 0xE101,         // receive: move.b $BFE101,(a1)+
        0x4E73,                         // rte
    ];
    let mut rom = vec![0u8; 256 * 1024];
    let mut put = |at: usize, words: &[u16]| {
        for (index, word) in words.iter().enumerate() {
            rom[at + index * 2..][..2].copy_from_slice(&word.to_be_bytes());
        }
    };
    let [start_high, start_low] = address(START);
    put(0, &[0x0000, 0x8000, start_high, start_low]);
    put(START, &start);
    put(INTERRUPT, &interrupt);
    rom[DATA..][..SENT.len()].copy_from_slice(SENT);
    rom
}
