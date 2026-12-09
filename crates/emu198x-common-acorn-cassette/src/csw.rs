//! Convert sampled CSW runs into the Acorn cassette receiver's waveform.

use format198x_csw::{SIGNATURE, decode};

use crate::TapePulse;

const NANOS_PER_SECOND: u64 = 1_000_000_000;
// A single hold at least as long as a full 1200 Hz cycle is outside both
// nominal cassette tones. Keep its level and duration and break the cycle pair.
const SILENCE_HOLD_NS: u64 = NANOS_PER_SECOND.div_ceil(1200);

/// Recognise the standalone CSW signature before checking the body.
#[must_use]
pub fn is_csw(bytes: &[u8]) -> bool {
    bytes.starts_with(SIGNATURE)
}

/// Convert CSW sample lengths to nanoseconds, carrying fractional time across
/// every transition. Full cycles retain both measured halves and their phase.
///
/// # Errors
///
/// Returns the codec's error for invalid or excessive input.
pub fn to_pulses(bytes: &[u8]) -> Result<Vec<TapePulse>, format198x_csw::Error> {
    let recording = decode(bytes)?;
    let rate = u64::from(recording.sample_rate().get());
    let mut pulses = Vec::with_capacity(recording.pulse_count().div_ceil(2));
    let mut remainder = 0;
    let mut high = recording.initial_high();
    let mut first = None;

    for samples in recording.pulse_lengths() {
        let scaled = u64::from(samples.get()) * NANOS_PER_SECOND + remainder;
        let duration_ns = scaled / rate;
        remainder = scaled % rate;
        let pending = first.take();
        match (pending, duration_ns >= SILENCE_HOLD_NS) {
            (Some(first_ns), false) => pulses.push(TapePulse::SampledCycle {
                first_ns,
                second_ns: duration_ns,
                initial_high: !high,
            }),
            (pending, true) => {
                if let Some(duration_ns) = pending {
                    pulses.push(TapePulse::SampledHold {
                        duration_ns,
                        high: !high,
                    });
                }
                pulses.push(TapePulse::SampledHold { duration_ns, high });
            }
            (None, false) => first = Some(duration_ns),
        }
        high = !high;
    }

    if let Some(duration_ns) = first {
        pulses.push(TapePulse::SampledHold {
            duration_ns,
            high: !high,
        });
    }
    Ok(pulses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CassetteReceiver;

    #[test]
    fn sampled_edges_keep_their_phase_and_cumulative_time() {
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend([2, 0]);
        bytes.extend(48_000u32.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        bytes.extend([1, 1, 0]);
        bytes.extend([0; 16]);
        bytes.extend([9, 11, 9, 11]);
        let pulses = to_pulses(&bytes).expect("CSW 2.00 RLE");
        assert_eq!(
            pulses.iter().map(TapePulse::duration_ns).sum::<u64>(),
            833_333
        );

        let mut receiver = CassetteReceiver::new();
        receiver.load(pulses);
        let mut event = |event| panic!("two pulses cannot frame a byte: {event:?}");
        assert!(receiver.level());
        receiver.advance(187_499, &mut event);
        assert!(receiver.level());
        receiver.advance(1, &mut event);
        assert!(!receiver.level());
        receiver.advance(229_166, &mut event);
        assert!(receiver.level());
        receiver.advance(187_500, &mut event);
        assert!(!receiver.level());
        receiver.advance(229_167, &mut event);
        assert!(receiver.finished());
    }

    #[test]
    fn a_long_hold_keeps_its_level_and_restarts_cycle_pairing() {
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend([1, 1, 0x80, 0xbb, 1, 0, 0, 0, 0]);
        bytes.extend([9, 0]);
        bytes.extend(4_800u32.to_le_bytes());
        bytes.extend([9, 11, 8]);

        let pulses = to_pulses(&bytes).expect("CSW 1.01 RLE");
        assert_eq!(
            pulses,
            [
                TapePulse::SampledHold {
                    duration_ns: 187_500,
                    high: false
                },
                TapePulse::SampledHold {
                    duration_ns: 100_000_000,
                    high: true
                },
                TapePulse::SampledCycle {
                    first_ns: 187_500,
                    second_ns: 229_166,
                    initial_high: false,
                },
                TapePulse::SampledHold {
                    duration_ns: 166_667,
                    high: false
                },
            ]
        );
    }
}
