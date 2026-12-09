//! Decode the Dragon's motor-gated DAC waveform at the CAS export boundary.

use emu198x_common_dragon::{CassetteDacRun, CassetteRecording};
use format198x_dragon_data_dragon_cas::{CasBlockKind, LEADER_BYTE, encode_cas, parse_cas};

// Inside the Dragon, §8.4.4, describes one DAC sine cycle per bit, nominally
// 2400/1200 Hz. The stock ROM holds its DAC above the midpoint for 3,312
// or 6,336 SAM ticks. Byte and block housekeeping lengthens the low half.
const DAC_MIDPOINT: u8 = 0x80;

pub(crate) fn export_cas(recording: &CassetteRecording) -> Result<Vec<u8>, String> {
    if recording.is_active() {
        return Err("cassette recording is still active".into());
    }
    let mut blocks = Vec::new();
    let mut in_file = false;
    for window in recording.completed() {
        let bytes = decode_window(window)?;
        let image = parse_cas(&bytes).map_err(|error| error.to_string())?;
        if image.blocks.is_empty() {
            return Err("cassette signal does not contain a CAS block".into());
        }
        for block in image.blocks {
            if !block.checksum_valid {
                return Err("recorded CAS block has an invalid checksum".into());
            }
            match (in_file, block.kind) {
                (false, CasBlockKind::Header) if block.header.is_some() => in_file = true,
                (true, CasBlockKind::Data) => {}
                (true, CasBlockKind::EndOfFile) if block.data.is_empty() => in_file = false,
                _ => return Err("cassette recording has an unexpected CAS block".into()),
            }
            blocks.push(block);
        }
    }
    if blocks.is_empty() || in_file {
        return Err("no complete cassette recording".into());
    }
    encode_cas(&blocks).map_err(|error| error.to_string())
}

fn decode_window(window: &[CassetteDacRun]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut tick = 0u64;
    let mut rise = None;
    let mut high = window.first().is_some_and(|run| run.level >= DAC_MIDPOINT);
    let mut byte = 0u8;
    let mut bit_index = 0;
    for run in window {
        let next_high = run.level >= DAC_MIDPOINT;
        if next_high && !high {
            rise = Some(tick);
        } else if !next_high && let Some(start) = rise.take() {
            let bit = match tick - start {
                2_600..=4_200 => 1,
                5_200..=7_400 => 0,
                period => {
                    return Err(format!(
                        "cassette signal has an unsupported high pulse of {period} master ticks at byte {} bit {bit_index}",
                        bytes.len()
                    ));
                }
            };
            byte |= bit << bit_index;
            bit_index += 1;
            if bit_index == 8 {
                bytes.push(byte);
                byte = 0;
                bit_index = 0;
            }
        }
        high = next_high;
        tick = tick.saturating_add(run.ticks);
    }
    // An unfinished trailer may carry a partial leader byte.
    let trailer_mask = (1 << bit_index) - 1;
    if rise.is_some() || byte != LEADER_BYTE & trailer_mask {
        return Err("cassette signal ends in a partial byte".into());
    }
    Ok(bytes)
}
