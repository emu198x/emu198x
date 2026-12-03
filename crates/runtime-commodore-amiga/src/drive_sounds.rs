//! Mechanical sound mixed after the Paula output filter.
//!
//! Like the original Emu198x Amiga mixer (Emu198x-Oldest, machine-commodore-amiga),
//! this reads the drive at each host sample. The present runtime uses all four
//! fitted mechanisms and the WinUAE WAVs. See drive_sounds/README.md.

use emu198x_peripheral_commodore_amiga_floppy::{AmigaFloppyChain, AmigaFloppyDrive, MAX_DRIVES};

const SOURCE_RATE: usize = 44_100;
const OUTPUT_RATE: usize = crate::runtime::AUDIO_SAMPLE_RATE_HZ as usize;
const GAIN: f32 = 0.25;

// The bundled files share the canonical 44-byte PCM header. The test below
// verifies this layout against all five unchanged upstream WAVs.
const HEADER_LEN: usize = 44;
const CLICK: &[u8] = include_bytes!("drive_sounds/drive_click.wav");
const SPIN: &[u8] = include_bytes!("drive_sounds/drive_spin.wav");
const SPIN_EMPTY: &[u8] = include_bytes!("drive_sounds/drive_spinnd.wav");
const START: &[u8] = include_bytes!("drive_sounds/drive_startup.wav");
const INSERT: &[u8] = include_bytes!("drive_sounds/drive_snatch.wav");

fn pcm(wav: &[u8]) -> &[u8] {
    &wav[HEADER_LEN..]
}

/// One fitted drive's voices, advanced by the runtime's host sample clock.
#[derive(Default)]
struct DriveSound {
    previous_steps: u32,
    motor_on: bool,
    click: Option<usize>,
    startup: Option<usize>,
    insertion: Option<usize>,
    loop_phase: usize,
}

impl DriveSound {
    fn sample(&mut self, drive: &AmigaFloppyDrive) -> f32 {
        let steps = drive.step_event_counter();
        if std::mem::replace(&mut self.previous_steps, steps) != steps {
            self.click = Some(0);
        }

        let motor_on = drive.motor_on();
        if !std::mem::replace(&mut self.motor_on, motor_on) && motor_on {
            self.startup = Some(0);
        }
        let motor = if !motor_on {
            self.startup = None;
            self.loop_phase = 0;
            0.0
        } else if self.startup.is_some() {
            one_shot(pcm(START), &mut self.startup)
        } else if drive.motor_spinning() {
            let wav = if drive.has_disk() { SPIN } else { SPIN_EMPTY };
            let data = pcm(wav);
            let period = data.len() / 2 * OUTPUT_RATE;
            self.loop_phase %= period;
            let sample = interpolate(data, self.loop_phase, true);
            self.loop_phase = (self.loop_phase + SOURCE_RATE) % period;
            sample
        } else {
            0.0
        };
        motor + one_shot(pcm(CLICK), &mut self.click) + one_shot(pcm(INSERT), &mut self.insertion)
    }
}

#[derive(Default)]
pub(crate) struct DriveSounds([DriveSound; MAX_DRIVES]);

impl DriveSounds {
    /// Observe current state without replaying old steps or motor starts.
    pub(crate) fn sync(&mut self, drives: &AmigaFloppyChain) {
        self.0 = std::array::from_fn(|unit| {
            let mut sound = DriveSound::default();
            if let Some(drive) = drives.drive(unit) {
                sound.previous_steps = drive.step_event_counter();
                sound.motor_on = drive.motor_on();
            }
            sound
        });
    }

    pub(crate) fn insert(&mut self, unit: usize) {
        self.0[unit].insertion = Some(0);
    }

    pub(crate) fn sample(&mut self, drives: &AmigaFloppyChain) -> f32 {
        self.0
            .iter_mut()
            .enumerate()
            .filter_map(|(unit, sound)| drives.drive(unit).map(|drive| sound.sample(drive)))
            .sum::<f32>()
            * GAIN
    }
}

fn one_shot(data: &[u8], phase: &mut Option<usize>) -> f32 {
    let Some(current) = *phase else { return 0.0 };
    let sample = interpolate(data, current, false);
    let next = current + SOURCE_RATE;
    *phase = (next / OUTPUT_RATE < data.len() / 2).then_some(next);
    sample
}

fn interpolate(data: &[u8], phase: usize, looping: bool) -> f32 {
    let index = phase / OUTPUT_RATE;
    let fraction = (phase % OUTPUT_RATE) as f32 / OUTPUT_RATE as f32;
    let current = pcm_sample(data, index);
    let next = if looping && index + 1 == data.len() / 2 {
        pcm_sample(data, 0)
    } else {
        pcm_sample(data, index + 1)
    };
    current + (next - current) * fraction
}

fn pcm_sample(data: &[u8], index: usize) -> f32 {
    let offset = index * 2;
    data.get(offset..offset + 2).map_or(0.0, |bytes| {
        f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_assets_have_the_expected_pcm_layout() {
        for wav in [CLICK, SPIN, SPIN_EMPTY, START, INSERT] {
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..20], b"WAVEfmt \x10\0\0\0");
            assert_eq!(&wav[20..24], b"\x01\0\x01\0");
            assert_eq!(&wav[24..28], &(SOURCE_RATE as u32).to_le_bytes());
            assert_eq!(&wav[34..40], b"\x10\0data");
            assert_eq!(&wav[40..44], &(pcm(wav).len() as u32).to_le_bytes());
            assert!(pcm(wav).len().is_multiple_of(2));
        }
    }

    #[test]
    fn external_drive_insertion_and_motor_use_the_emulated_mechanism() {
        let mut drives = AmigaFloppyChain::new();
        let mut sounds = DriveSounds::default();
        assert!(drives.fit(3));
        sounds.sync(&drives);
        assert_eq!(sounds.sample(&drives), 0.0);

        sounds.insert(3);
        assert!((0..480).any(|_| sounds.sample(&drives) != 0.0));

        sounds.sync(&drives);
        drives.update_control(0x3f); // select DF3 with the motor line low
        assert!(drives.drive(3).is_some_and(AmigaFloppyDrive::motor_on));
        assert!((0..480).any(|_| sounds.sample(&drives) != 0.0));
        for _ in 0..OUTPUT_RATE {
            sounds.sample(&drives);
        }
        assert_eq!(sounds.0[3].startup, None);
        for _ in 0..400_000 {
            drives.tick(709_379);
        }
        assert!(
            drives
                .drive(3)
                .is_some_and(AmigaFloppyDrive::motor_spinning)
        );
        assert!((0..480).any(|_| sounds.sample(&drives) != 0.0));

        drives.update_control(0xbf); // leave DF3 selected, release the motor line
        assert_eq!(sounds.sample(&drives), 0.0);

        drives.update_control(0xbc); // selected DF3, inward step pulse
        assert_eq!(
            drives.drive(3).map(AmigaFloppyDrive::step_event_counter),
            Some(1)
        );
        assert!((0..480).any(|_| sounds.sample(&drives) != 0.0));
        sounds.sync(&drives);
        assert_eq!(sounds.sample(&drives), 0.0);
    }
}
