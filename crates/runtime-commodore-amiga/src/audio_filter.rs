//! Paula analog output filter chain.
//!
//! Between the DAC and the RCA jacks the Amiga runs the mixed stereo
//! signal through up to three analog filter stages. We model the vAmiga
//! topology (`AudioFilter.cpp`):
//!
//! 1. **Static low-pass** — 1-pole RC, R=360Ω / C=100nF → ~4421 Hz.
//!    Fitted on the A500 and A1000; the A1200 omits it.
//! 2. **LED filter** — 2-pole Sallen-Key biquad, R1=R2=10kΩ,
//!    C1=6.8nF / C2=3.9nF → ~3091 Hz, Q≈0.66.
//!    Switchable via CIA-A PRA bit 1 (the power-LED line):
//!    bright LED = filter on. The A1000 has no such filter.
//! 3. **Static high-pass** — 1-pole RC DC blocker at ~5 Hz, always on.
//!
//! The A1000 has a steeper low-pass of its own in place of stage 2, whatever
//! the LED does. It is flat to 3 kHz, then 9 dB down at 4 kHz and 35 dB at
//! 7 kHz. Cardinal International's drawing of the CPU board (4 July 1986,
//! sheet 1) gives the circuit, and the parts list in Commodore's A1000 service
//! manual (PN 314038-02) gives the same values. Two op-amps buffer it, so it is
//! three filters in a row: 360 Ω and 100 nF at Paula, the ladder whose poles
//! are below, and 1 kΩ, 360 Ω and 100 nF at the jack.
//!
//! Coefficients are computed once for the host sample rate. The IIR
//! history is saved so a restore continues the same audible response.

use crate::profiles::Model;
use crate::runtime::AUDIO_SAMPLE_RATE_HZ;

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

// ── Component values (vAmiga AudioFilter.cpp:245-266) ────────────────
const STATIC_LP_R: f64 = 360.0;
const STATIC_LP_C: f64 = 1e-7;
const LED_R1: f64 = 10_000.0;
const LED_R2: f64 = 10_000.0;
const LED_C1: f64 = 6.8e-9;
const LED_C2: f64 = 3.9e-9;
const HP_R_OCS: f64 = 1390.0;
const HP_C_OCS: f64 = 2.233e-5;
const HP_R_AGA: f64 = 1360.0;
const HP_C_AGA: f64 = 2.2e-5;

// ── The A1000's ladder ───────────────────────────────────────────────
// 750 Ω, 3.3 kΩ, 3.3 kΩ, 36 kΩ and 36 kΩ in series, into a buffer. After
// them in turn: 47 nF to ground, 10 nF to the buffer's output, 10 nF to ground,
// 4.7 nF to the output and 220 pF to ground. That is three real poles and a
// resonant pair; the tests check them against the circuit.
const A1000_POLES_HZ: [f64; 3] = [2_693.9, 5_410.3, 12_520.3];
const A1000_PAIR_HZ: f64 = 3_298.3;
const A1000_PAIR_Q: f64 = 1.930;
/// What the jack's capacitor sees: 1 kΩ and 360 Ω in parallel.
const A1000_JACK_R: f64 = 1_000.0 * 360.0 / 1_360.0;
const A1000_JACK_C: f64 = 1e-7;
/// Two 22 µF capacitors back to back, into 1 kΩ and 360 Ω.
const HP_R_A1000: f64 = 1_360.0;
const HP_C_A1000: f64 = 1.1e-5;

/// One-pole IIR, used both as a low-pass (`apply_lp`) and — by
/// subtracting the low-passed signal from the input — a high-pass
/// (`apply_hp`). Holds independent left/right history.
#[derive(Clone, Copy)]
struct OnePole {
    a1: f64,
    a2: f64,
    sl: f64,
    sr: f64,
}

/// Side-effect-free view of one one-pole filter stage.
///
/// The coefficients are immutable after construction. `history_left` and
/// `history_right` are the complete bounded IIR history retained by the
/// stage.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct OnePoleFilterDiagnosticSnapshot {
    /// Current-input coefficient.
    pub a1: f64,
    /// Prior-output coefficient.
    pub a2: f64,
    /// Retained left-channel low-pass output.
    pub history_left: f64,
    /// Retained right-channel low-pass output.
    pub history_right: f64,
}

impl OnePole {
    /// Matched Z-transform one-pole, from a cutoff in Hz
    /// (vAmiga `OnePoleFilter::setup`).
    fn new(sample_rate: f64, cutoff: f64) -> Self {
        let cutoff = cutoff.min(sample_rate / 2.0 - 1e-4);
        let a = 2.0 - ((2.0 * PI * cutoff) / sample_rate).cos();
        let b = a - (a * a - 1.0).sqrt();
        Self {
            a1: 1.0 - b,
            a2: b,
            sl: 0.0,
            sr: 0.0,
        }
    }

    /// Build from physical R/C values: `f_c = 1 / (2π·R·C)`.
    fn from_rc(sample_rate: f64, r: f64, c: f64) -> Self {
        Self::new(sample_rate, 1.0 / (2.0 * PI * r * c))
    }

    fn apply_lp(&mut self, l: f64, r: f64) -> (f64, f64) {
        self.sl = self.a1 * l + self.a2 * self.sl;
        self.sr = self.a1 * r + self.a2 * self.sr;
        (self.sl, self.sr)
    }

    /// `HP(x) = x - LP(x)` (vAmiga `OnePoleFilter::applyHP`).
    fn apply_hp(&mut self, l: f64, r: f64) -> (f64, f64) {
        self.sl = self.a1 * l + self.a2 * self.sl;
        self.sr = self.a1 * r + self.a2 * self.sr;
        (l - self.sl, r - self.sr)
    }

    const fn diagnostic_snapshot(&self) -> OnePoleFilterDiagnosticSnapshot {
        OnePoleFilterDiagnosticSnapshot {
            a1: self.a1,
            a2: self.a2,
            history_left: self.sl,
            history_right: self.sr,
        }
    }
}

/// Two-pole (biquad) low-pass in Direct Form I, with independent
/// left/right history (vAmiga `TwoPoleFilter`).
#[derive(Clone, Copy)]
struct TwoPole {
    a1: f64,
    a2: f64,
    b1: f64,
    b2: f64,
    // [x[n-1], x[n-2], y[n-1], y[n-2]] per channel.
    l: [f64; 4],
    r: [f64; 4],
}

/// Side-effect-free view of the switchable two-pole LED filter.
///
/// The two four-element history arrays contain, in order, `x[n-1]`,
/// `x[n-2]`, `y[n-1]`, and `y[n-2]` for each stereo channel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TwoPoleFilterDiagnosticSnapshot {
    /// Current-input and second-prior-input coefficient.
    pub a1: f64,
    /// Prior-input coefficient.
    pub a2: f64,
    /// Prior-output feedback coefficient.
    pub b1: f64,
    /// Second-prior-output feedback coefficient.
    pub b2: f64,
    /// Left-channel `[x[n-1], x[n-2], y[n-1], y[n-2]]` history.
    pub history_left: [f64; 4],
    /// Right-channel `[x[n-1], x[n-2], y[n-1], y[n-2]]` history.
    pub history_right: [f64; 4],
}

impl TwoPole {
    /// Sallen-Key biquad from the four R/C values
    /// (vAmiga `AudioFilter::setupLedFilter`).
    fn sallen_key(sample_rate: f64, r1: f64, r2: f64, c1: f64, c2: f64) -> Self {
        let rc = (r1 * r2 * c1 * c2).sqrt();
        Self::new(sample_rate, 1.0 / (2.0 * PI * rc), rc / (c2 * (r1 + r2)))
    }

    fn new(sample_rate: f64, cutoff: f64, q: f64) -> Self {
        let cutoff = cutoff.min(sample_rate / 2.0 - 1e-4);
        let a = 1.0 / (PI * cutoff / sample_rate).tan();
        let b = 1.0 / q;
        let a1 = 1.0 / (1.0 + b * a + a * a);
        Self {
            a1,
            a2: 2.0 * a1,
            b1: 2.0 * (1.0 - a * a) * a1,
            b2: (1.0 - b * a + a * a) * a1,
            l: [0.0; 4],
            r: [0.0; 4],
        }
    }

    fn apply(&mut self, l: f64, r: f64) -> (f64, f64) {
        let yl = self.a1 * l + self.a2 * self.l[0] + self.a1 * self.l[1]
            - self.b1 * self.l[2]
            - self.b2 * self.l[3];
        let yr = self.a1 * r + self.a2 * self.r[0] + self.a1 * self.r[1]
            - self.b1 * self.r[2]
            - self.b2 * self.r[3];
        self.l = [l, self.l[0], yl, self.l[2]];
        self.r = [r, self.r[0], yr, self.r[2]];
        (yl, yr)
    }

    const fn diagnostic_snapshot(&self) -> TwoPoleFilterDiagnosticSnapshot {
        TwoPoleFilterDiagnosticSnapshot {
            a1: self.a1,
            a2: self.a2,
            b1: self.b1,
            b2: self.b2,
            history_left: self.l,
            history_right: self.r,
        }
    }
}

/// Complete bounded view of the runtime-owned analog output filter.
///
/// The snapshot contains every stored coefficient, configuration flag, and
/// IIR history value. The static low-pass is `None` on models where that
/// physical stage is absent. Audio samples and unbounded output buffers are
/// deliberately excluded.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct AmigaAudioFilterDiagnosticSnapshot {
    /// Fitted one-pole static low-pass, absent on A1200 models.
    pub static_low_pass: Option<OnePoleFilterDiagnosticSnapshot>,
    /// Switchable two-pole LED low-pass, or the resonant pair of the A1000's
    /// fixed filter.
    pub led_low_pass: TwoPoleFilterDiagnosticSnapshot,
    /// The other poles of the A1000's fixed filter, absent on other models.
    pub a1000_low_pass: Option<[OnePoleFilterDiagnosticSnapshot; 4]>,
    /// Always-fitted DC-blocking high-pass.
    pub static_high_pass: OnePoleFilterDiagnosticSnapshot,
    /// Whether that stage is on whatever CIA-A says, as the A1000's is.
    pub led_always_on: bool,
    /// Whether the LED filter is effective for the next host sample.
    pub led_stage_engaged: bool,
}

/// The Amiga's analog output filter chain for one machine model.
#[derive(Clone, Copy)]
pub struct AmigaAudioFilter {
    /// Static low-pass — present on A500/A1000, absent on A1200.
    lo: Option<OnePole>,
    /// The LED filter, or the resonant pair of the A1000's fixed filter.
    led: TwoPole,
    /// The other poles of the A1000's fixed filter, the jack's last.
    a1000: Option<[OnePole; 4]>,
    /// DC-blocking high-pass — always on.
    hi: OnePole,
    /// The A1000's filter has no CIA bypass.
    led_always_on: bool,
}

/// Persist only signal history; coefficients and board wiring come from the model.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct AudioFilterHistory {
    pub(crate) low: Option<[f64; 2]>,
    pub(crate) led_left: [f64; 4],
    pub(crate) led_right: [f64; 4],
    pub(crate) high: [f64; 2],
}

/// The history of the A1000's four extra poles, left and right.
pub(crate) type A1000FilterHistory = [[f64; 2]; 4];

impl AmigaAudioFilter {
    pub(crate) fn a1000_history(&self) -> Option<A1000FilterHistory> {
        self.a1000
            .map(|poles| poles.map(|filter| [filter.sl, filter.sr]))
    }

    pub(crate) fn history(&self) -> AudioFilterHistory {
        AudioFilterHistory {
            low: self.lo.map(|filter| [filter.sl, filter.sr]),
            led_left: self.led.l,
            led_right: self.led.r,
            high: [self.hi.sl, self.hi.sr],
        }
    }

    /// `a1000` is absent for other models, and in a save from before the A1000
    /// had its own filter. Those poles then settle where the stage before them
    /// stood.
    pub(crate) fn from_history(
        model: Model,
        history: AudioFilterHistory,
        a1000: Option<A1000FilterHistory>,
    ) -> Option<Self> {
        let mut filter = Self::for_model(model);
        // The mixer is bounded to ±1. These stable, low-Q stages remain well
        // inside ±16, including switching transients. Reject nonphysical or
        // nonfinite histories before they can poison subsequent audio.
        let valid = history
            .low
            .iter()
            .flatten()
            .chain(&history.led_left)
            .chain(&history.led_right)
            .chain(&history.high)
            .chain(a1000.iter().flatten().flatten())
            .all(|value| value.is_finite() && value.abs() <= 16.0);
        if !valid
            || history.low.is_some() != filter.lo.is_some()
            || (a1000.is_some() && filter.a1000.is_none())
        {
            return None;
        }
        if let (Some(low), Some([left, right])) = (&mut filter.lo, history.low) {
            low.sl = left;
            low.sr = right;
        }
        filter.led.l = history.led_left;
        filter.led.r = history.led_right;
        if let Some(poles) = &mut filter.a1000 {
            let settled = [[history.led_left[2], history.led_right[2]]; 4];
            for (pole, [left, right]) in poles.iter_mut().zip(a1000.unwrap_or(settled)) {
                pole.sl = left;
                pole.sr = right;
            }
        }
        [filter.hi.sl, filter.hi.sr] = history.high;
        Some(filter)
    }

    /// Build the chain for a model. The static low-pass is fitted on
    /// the A500/A1000 and dropped on the A1200; the high-pass cutoff
    /// differs slightly on the A1200; and the A1000 has a fixed filter
    /// of its own.
    #[must_use]
    pub fn for_model(model: Model) -> Self {
        let fs = f64::from(AUDIO_SAMPLE_RATE_HZ);
        let led = TwoPole::sallen_key(fs, LED_R1, LED_R2, LED_C1, LED_C2);
        match model {
            Model::A1200AgaPal | Model::A1200AgaNtsc => Self {
                lo: None,
                led,
                a1000: None,
                hi: OnePole::from_rc(fs, HP_R_AGA, HP_C_AGA),
                led_always_on: false,
            },
            Model::A1000OcsPal | Model::A1000OcsNtsc => Self {
                lo: Some(OnePole::from_rc(fs, STATIC_LP_R, STATIC_LP_C)),
                led: TwoPole::new(fs, A1000_PAIR_HZ, A1000_PAIR_Q),
                a1000: Some([
                    OnePole::new(fs, A1000_POLES_HZ[0]),
                    OnePole::new(fs, A1000_POLES_HZ[1]),
                    OnePole::new(fs, A1000_POLES_HZ[2]),
                    OnePole::from_rc(fs, A1000_JACK_R, A1000_JACK_C),
                ]),
                hi: OnePole::from_rc(fs, HP_R_A1000, HP_C_A1000),
                led_always_on: true,
            },
            // A500, A500+A501, A500+, A600, maxed configs, …
            _ => Self {
                lo: Some(OnePole::from_rc(fs, STATIC_LP_R, STATIC_LP_C)),
                led,
                a1000: None,
                hi: OnePole::from_rc(fs, HP_R_OCS, HP_C_OCS),
                led_always_on: false,
            },
        }
    }

    /// Filter one stereo host sample in place. `led_bright` is CIA-A's
    /// power-LED state (PRA bit 1 clear) — when the LED is bright the
    /// switchable filter is engaged.
    pub fn apply(&mut self, left: &mut f32, right: &mut f32, led_bright: bool) {
        let (mut l, mut r) = (f64::from(*left), f64::from(*right));
        if let Some(lo) = &mut self.lo {
            (l, r) = lo.apply_lp(l, r);
        }
        if self.led_always_on || led_bright {
            (l, r) = self.led.apply(l, r);
        }
        for pole in self.a1000.iter_mut().flatten() {
            (l, r) = pole.apply_lp(l, r);
        }
        (l, r) = self.hi.apply_hp(l, r);
        *left = l as f32;
        *right = r as f32;
    }

    /// Return a complete bounded diagnostic snapshot without changing filter
    /// history.
    ///
    /// `led_bright` is the current CIA-A power-LED line state. The reported
    /// engagement folds it together with the A1000's always-on wiring.
    #[must_use]
    pub const fn diagnostic_snapshot(
        &self,
        led_bright: bool,
    ) -> AmigaAudioFilterDiagnosticSnapshot {
        AmigaAudioFilterDiagnosticSnapshot {
            static_low_pass: match self.lo {
                Some(filter) => Some(filter.diagnostic_snapshot()),
                None => None,
            },
            led_low_pass: self.led.diagnostic_snapshot(),
            a1000_low_pass: match &self.a1000 {
                Some([a, b, c, d]) => Some([
                    a.diagnostic_snapshot(),
                    b.diagnostic_snapshot(),
                    c.diagnostic_snapshot(),
                    d.diagnostic_snapshot(),
                ]),
                None => None,
            },
            static_high_pass: self.hi.diagnostic_snapshot(),
            led_always_on: self.led_always_on,
            led_stage_engaged: self.led_always_on || led_bright,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Peak |output| over the final cycle of a steady sine of frequency
    /// `freq`, after letting the filter settle. Mono (left channel).
    fn steady_state_gain(filter: &mut AmigaAudioFilter, freq: f64, led: bool) -> f32 {
        let fs = f64::from(AUDIO_SAMPLE_RATE_HZ);
        let samples_per_cycle = (fs / freq) as usize;
        let settle = samples_per_cycle * 50;
        let mut peak = 0.0f32;
        for n in 0..(settle + samples_per_cycle) {
            let x = (2.0 * PI * freq * n as f64 / fs).sin() as f32;
            let (mut l, mut r) = (x, x);
            filter.apply(&mut l, &mut r, led);
            if n >= settle {
                peak = peak.max(l.abs());
            }
        }
        peak
    }

    #[test]
    fn dc_offset_is_removed_by_the_high_pass() {
        let mut f = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let mut last = (0.0f32, 0.0f32);
        for _ in 0..20_000 {
            let (mut l, mut r) = (0.5f32, 0.5f32);
            f.apply(&mut l, &mut r, false);
            last = (l, r);
        }
        assert!(
            last.0.abs() < 0.01 && last.1.abs() < 0.01,
            "DC should settle toward zero; got {last:?}"
        );
    }

    #[test]
    fn low_frequencies_pass_roughly_unattenuated() {
        let mut f = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let gain = steady_state_gain(&mut f, 500.0, true);
        assert!(gain > 0.9, "500 Hz should pass nearly unity; got {gain}");
    }

    #[test]
    fn high_frequencies_are_attenuated() {
        let mut f = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let gain = steady_state_gain(&mut f, 15_000.0, true);
        assert!(gain < 0.3, "15 kHz should be well attenuated; got {gain}");
    }

    #[test]
    fn led_filter_attenuates_more_when_engaged() {
        let mut on = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let mut off = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let with_led = steady_state_gain(&mut on, 14_000.0, true);
        let without_led = steady_state_gain(&mut off, 14_000.0, false);
        assert!(
            with_led < without_led,
            "engaging the LED filter must cut more high-frequency energy; \
             on={with_led} off={without_led}"
        );
    }

    #[test]
    fn the_led_filter_follows_its_circuit() {
        // 10 kΩ, 10 kΩ, 6.8 nF and 3.9 nF cut at 3.09 kHz with a Q of 0.66.
        let (cutoff, q) = (3_090.5_f64, 0.6602_f64);
        for model in [Model::A500OcsPal, Model::A1200AgaPal] {
            for freq in [1e3, 2e3, 3e3, 4e3, 6e3] {
                let mut dark = AmigaAudioFilter::for_model(model);
                let mut lit = AmigaAudioFilter::for_model(model);
                let gain = f64::from(steady_state_gain(&mut lit, freq, true))
                    / f64::from(steady_state_gain(&mut dark, freq, false));
                let x = freq / cutoff;
                let circuit = 1.0 / (1.0 - x * x).hypot(x / q);
                let error = 20.0 * (gain / circuit).log10();
                assert!(error.abs() < 0.7, "{model:?} at {freq} Hz: {error} dB");
            }
        }
    }

    #[test]
    fn a1200_lacks_the_static_low_pass() {
        // With the LED filter off, the only difference between the A500
        // and A1200 chains is the A500's static low-pass. At a mid
        // frequency below the LED cutoff, the A1200 (no static LP) must
        // pass more energy than the A500.
        let mut a500 = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let mut a1200 = AmigaAudioFilter::for_model(Model::A1200AgaPal);
        let a500_gain = steady_state_gain(&mut a500, 6_000.0, false);
        let a1200_gain = steady_state_gain(&mut a1200, 6_000.0, false);
        assert!(
            a1200_gain > a500_gain,
            "A1200 omits the static low-pass so it should pass more at 6 kHz; \
             a1200={a1200_gain} a500={a500_gain}"
        );
    }

    /// Product of two complex numbers.
    fn times(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
        [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
    }

    /// The A1000 circuit's gain at `freq`, without the divider's fixed loss.
    fn a1000_circuit_gain(freq: f64) -> f64 {
        let w = 2.0 * PI * freq;
        // Walk back along the ladder from 1 V at the buffer. A capacitor to the
        // buffer's output sees 1 V less than one to ground.
        let (mut volts, mut amps) = ([1.0, 0.0], [0.0; 2]);
        for (ohms, farads, to_output) in [
            (36e3, 220e-12, 0.0),
            (36e3, 4.7e-9, 1.0),
            (3.3e3, 10e-9, 0.0),
            (3.3e3, 10e-9, 1.0),
            (750.0, 47e-9, 0.0),
        ] {
            let into = times([0.0, w * farads], [volts[0] - to_output, volts[1]]);
            amps = [amps[0] + into[0], amps[1] + into[1]];
            volts = [volts[0] + ohms * amps[0], volts[1] + ohms * amps[1]];
        }
        let low_pass = |rc: f64| 1.0 / (w * rc).hypot(1.0);
        let high = w * HP_R_A1000 * HP_C_A1000;
        low_pass(STATIC_LP_R * STATIC_LP_C) * low_pass(A1000_JACK_R * A1000_JACK_C) * high
            / high.hypot(1.0)
            / volts[0].hypot(volts[1])
    }

    #[test]
    fn the_a1000_filter_follows_its_circuit() {
        let decibels = |gain: f64| 20.0 * gain.log10();
        // The circuit, against figures worked out separately.
        let bass = a1000_circuit_gain(500.0);
        for (freq, expected) in [(3e3, -1.4), (4e3, -9.4), (5e3, -19.2), (7e3, -34.7)] {
            let gain = decibels(a1000_circuit_gain(freq) / bass);
            assert!((gain - expected).abs() < 0.1, "{freq} Hz: {gain}");
        }
        // The filter, whatever the LED does. At 48 kHz it drifts from the
        // circuit as the cut deepens: 0.8 dB at 5 kHz.
        for led in [false, true] {
            for freq in [100.0, 500.0, 1e3, 2e3, 3e3, 4e3, 5e3] {
                let mut filter = AmigaAudioFilter::for_model(Model::A1000OcsPal);
                let gain = decibels(f64::from(steady_state_gain(&mut filter, freq, led)));
                let circuit = decibels(a1000_circuit_gain(freq));
                assert!((gain - circuit).abs() < 1.0, "{freq} Hz: {gain} {circuit}");
            }
        }
    }

    #[test]
    fn output_stays_finite() {
        let mut f = AmigaAudioFilter::for_model(Model::A1000OcsPal);
        for n in 0..10_000 {
            let x = (2.0 * PI * 9_777.0 * n as f64 / f64::from(AUDIO_SAMPLE_RATE_HZ)).sin() as f32;
            let (mut l, mut r) = (x, x);
            f.apply(&mut l, &mut r, true);
            assert!(
                l.is_finite() && r.is_finite(),
                "filter output must stay finite"
            );
        }
    }

    #[test]
    fn diagnostic_snapshot_is_complete_and_side_effect_free() {
        let mut filter = AmigaAudioFilter::for_model(Model::A500OcsPal);
        let (mut left, mut right) = (0.75, -0.25);
        filter.apply(&mut left, &mut right, true);

        let first = filter.diagnostic_snapshot(true);
        let second = filter.diagnostic_snapshot(true);

        assert_eq!(first, second);
        assert!(first.static_low_pass.is_some());
        assert!(first.led_stage_engaged);
        assert_ne!(first.static_high_pass.history_left, 0.0);
        assert_ne!(first.static_high_pass.history_right, 0.0);
        assert_ne!(first.led_low_pass.history_left, [0.0; 4]);
        assert_ne!(first.led_low_pass.history_right, [0.0; 4]);
    }

    #[test]
    fn diagnostic_snapshot_reports_model_specific_filter_topology() {
        let a1000 = AmigaAudioFilter::for_model(Model::A1000OcsPal).diagnostic_snapshot(false);
        assert!(a1000.static_low_pass.is_some());
        assert!(a1000.a1000_low_pass.is_some());
        assert!(a1000.led_always_on);
        assert!(a1000.led_stage_engaged);

        let a1200 = AmigaAudioFilter::for_model(Model::A1200AgaPal).diagnostic_snapshot(false);
        assert!(a1200.static_low_pass.is_none());
        assert!(a1200.a1000_low_pass.is_none());
        assert!(!a1200.led_always_on);
        assert!(!a1200.led_stage_engaged);
    }
}
