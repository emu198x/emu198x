//! UEF writer — the inverse of [`crate::uef::parse`], used by cassette `SAVE`.
//!
//! Encodes recovered tape data blocks as a plain (uncompressed) UEF image so a
//! `SAVE` can be persisted and loaded back. Each block is a carrier-tone leader
//! (chunk `&0110`) followed by an implicit-data block (chunk `&0100`), the two
//! chunk types [`crate::uef::parse`] reconstructs into the Kansas-City waveform.
//! `format198x-acorn-uef` lays the chunks out; this decides which to write.

use format198x_acorn_uef::{Chunk, Uef};

/// Inter-block silence written after each block, as the integer-gap chunk
/// (`&0112`) the parser reads. Its unit is the 1200 Hz base half-period, so
/// 2400 ≈ 1 s; ~0.3 s separates blocks like a real tape and lets a loader resync.
const INTER_BLOCK_GAP_UNITS: u16 = 720;

/// Encode tape data blocks as a UEF image.
///
/// Opens with a baud-rate chunk (`&0117` = 300), then each block is a carrier-tone
/// leader (`&0110`, `leader_cycles` 2400 Hz cycles — long enough to trip carrier
/// detection on load), the data (`&0100`), then a silent gap (`&0112`) before the
/// next block. The result round-trips through [`crate::uef::parse`].
///
/// The Atom records at **300 baud** (a `1` is 8 cycles of 2400 Hz, a `0` is 4 of
/// 1200 Hz), so the baud chunk is essential: [`crate::uef::parse`] defaults to 1200
/// baud and would otherwise frame each byte four times too fast for the Atom COS.
///
/// # Panics
///
/// Panics if a block is over 4 GiB, which no cassette `SAVE` produces.
#[must_use]
pub fn encode_blocks(blocks: &[Vec<u8>], leader_cycles: u16) -> Vec<u8> {
    const ATOM_BAUD: u16 = 300;
    let mut uef = Uef::new(0x0a, 0x00); // version 0.10
    uef.chunks.push(Chunk::baud_rate(ATOM_BAUD));
    for block in blocks {
        uef.chunks.push(Chunk::carrier(leader_cycles));
        uef.chunks.push(Chunk::implicit_data(block));
        uef.chunks.push(Chunk::integer_gap(INTER_BLOCK_GAP_UNITS));
    }
    uef.encode()
        .expect("a cassette SAVE block fits a UEF chunk's 32-bit length")
}

/// Encode a captured 1200-baud CUTS bitstream as a UEF image.
///
/// # Errors
///
/// Rejects a recording without carrier or data, an incomplete or incorrectly
/// framed byte, and data chunks too large for UEF.
pub fn encode_cuts_bits(mut bits: &[bool]) -> Result<Vec<u8>, String> {
    if bits.first() != Some(&true) {
        return Err("the recording does not start with a CUTS carrier".to_owned());
    }
    let mut data = Vec::new();
    let mut uef = Uef::new(0x0a, 0x00);
    let mut has_data = false;
    while !bits.is_empty() {
        let idle = bits.iter().take_while(|&&mark| mark).count();
        if idle != 0 {
            if !data.is_empty() {
                uef.chunks.push(Chunk::implicit_data(&data));
                data.clear();
            }
            // Each mark spans two 2400 Hz cycles. Split long carriers at
            // whole-bit boundaries within the chunk's 16-bit cycle count.
            let mut left = idle;
            while left != 0 {
                let count = left.min(usize::from(u16::MAX / 2)) as u16;
                uef.chunks.push(Chunk::carrier(count * 2));
                left -= usize::from(count);
            }
            bits = &bits[idle..];
            continue;
        }
        let Some((frame, rest)) = bits.split_first_chunk::<10>() else {
            return Err("the recording ends during a CUTS frame".to_owned());
        };
        if !frame[9] {
            return Err("the recording contains a CUTS frame without a stop bit".to_owned());
        }
        let byte = frame[1..9]
            .iter()
            .enumerate()
            .fold(0, |acc, (index, &bit)| acc | (u8::from(bit) << index));
        data.push(byte);
        has_data = true;
        bits = rest;
    }
    if !has_data {
        return Err("the recording contains no CUTS data".to_owned());
    }
    if !data.is_empty() {
        uef.chunks.push(Chunk::implicit_data(&data));
    }
    uef.encode().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_keeps_the_recorded_carrier_and_data() {
        let bits = [
            true, true, false, false, true, true, false, false, true, false, true, true, true,
        ];
        let image = encode_cuts_bits(&bits).expect("complete CUTS signal");
        let uef = Uef::parse(&image).expect("UEF image");
        assert_eq!(
            uef.chunks,
            [
                Chunk::carrier(4),
                Chunk::implicit_data(&[0xA6]),
                Chunk::carrier(2)
            ]
        );
    }

    #[test]
    fn cuts_refuses_a_partial_or_malformed_frame() {
        assert!(encode_cuts_bits(&[true, false]).is_err());
        assert!(
            encode_cuts_bits(&[
                true, false, false, false, false, false, false, false, false, false, false
            ])
            .is_err()
        );
        assert!(encode_cuts_bits(&[true; 10]).is_err());
    }

    /// The exact image a one-block `SAVE` writes: magic, version 0.10, the
    /// 300-baud chunk, then leader, data and gap.
    #[test]
    fn encode_blocks_writes_the_expected_bytes() {
        let image = encode_blocks(&[vec![0x2A, 0x0D]], 0x0960);
        let mut expected = b"UEF File!\0".to_vec();
        expected.extend_from_slice(&[0x0A, 0x00]);
        expected.extend_from_slice(&[0x17, 0x01, 2, 0, 0, 0, 0x2C, 0x01]);
        expected.extend_from_slice(&[0x10, 0x01, 2, 0, 0, 0, 0x60, 0x09]);
        expected.extend_from_slice(&[0x00, 0x01, 2, 0, 0, 0, 0x2A, 0x0D]);
        expected.extend_from_slice(&[0x12, 0x01, 2, 0, 0, 0, 0xD0, 0x02]);
        assert_eq!(image, expected);
    }
    use crate::{TapePulse, demodulate_blocks};

    /// Frame bytes into a 300-baud Kansas-City waveform the way the COS bit-bangs
    /// a SAVE: a carrier leader, then each byte as start(0) + 8 data bits (LSB
    /// first) + stop(1), a `1` being 8 cycles of 2400 Hz and a `0` four of 1200 Hz.
    /// Stands in for the machine's captured cassette output.
    fn captured_save(blocks: &[&[u8]]) -> Vec<TapePulse> {
        const ONE_HALF: u32 = 208_333; // 2400 Hz
        const ZERO_HALF: u32 = 416_667; // 1200 Hz
        let bit = |pulses: &mut Vec<TapePulse>, set: bool| {
            pulses.push(if set {
                TapePulse::Cycles {
                    half_period_ns: ONE_HALF,
                    count: 8,
                }
            } else {
                TapePulse::Cycles {
                    half_period_ns: ZERO_HALF,
                    count: 4,
                }
            });
        };
        let mut pulses = Vec::new();
        for block in blocks {
            pulses.push(TapePulse::Cycles {
                half_period_ns: ONE_HALF,
                count: 256,
            }); // leader
            for &byte in *block {
                bit(&mut pulses, false);
                for i in 0..8 {
                    bit(&mut pulses, (byte >> i) & 1 == 1);
                }
                bit(&mut pulses, true);
            }
            pulses.push(TapePulse::Gap {
                duration_ns: 2_000_000,
            });
        }
        pulses
    }

    #[test]
    fn a_saved_program_round_trips_through_load() {
        // The full SAVE -> LOAD data path: a captured cassette-output waveform is
        // demodulated to blocks, written as a UEF, then parsed and demodulated
        // again (as LOAD would) — and the bytes survive intact.
        let program: &[u8] = &[0x2A, 0x12, 0x29, 0x00, 0x48, 0x49, 0xC3];
        let header: &[u8] = &[0x2A, b'Z', 0x00, 0x29];

        let captured = captured_save(&[header, program]);
        let saved_blocks = demodulate_blocks(captured); // the SAVE write path
        let uef = encode_blocks(&saved_blocks, 256); // the .uef writer

        let reloaded = demodulate_blocks(crate::uef::parse(&uef).expect("UEF parses").pulses);
        assert_eq!(reloaded, vec![header.to_vec(), program.to_vec()]);
    }

    #[test]
    fn round_trips_through_parse_and_demodulate() {
        // Two carrier-separated blocks survive encode -> parse -> demodulate.
        let blocks = vec![vec![0x2A, 0x41, 0x42, 0xFF], vec![0x2A, 0x99, 0x00]];
        let uef = encode_blocks(&blocks, 256);
        let tape = crate::uef::parse(&uef).expect("encoded UEF parses");
        let recovered = crate::demodulate_blocks(tape.pulses);
        assert_eq!(recovered, blocks);
    }

    #[test]
    fn output_carries_the_uef_magic() {
        let uef = encode_blocks(&[vec![0x01]], 16);
        assert!(uef.starts_with(b"UEF File!\0"));
    }

    #[test]
    fn blocks_are_separated_by_gaps() {
        // Each block is followed by a silent gap, so the parsed waveform carries a
        // TapePulse::Gap between blocks (the timing structure a real tape has).
        let uef = encode_blocks(&[vec![0x01], vec![0x02]], 256);
        let gaps = crate::uef::parse(&uef)
            .expect("parses")
            .pulses
            .iter()
            .filter(|p| matches!(p, TapePulse::Gap { .. }))
            .count();
        assert_eq!(gaps, 2, "one gap chunk per block");
    }
}
