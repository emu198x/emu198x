//! Original, self-contained boot images. No external input or private ROMs.
use super::{Bus, Replay, Result};
use emu198x_machine_sinclair_zx_spectrum_issue3::SpectrumIssue3With48k;
use emu198x_runtime_acorn_bbc_micro::{BbcMicroRuntime, Model as Bbc};
use emu198x_runtime_nintendo_nes::{Model as Nes, NesRuntime};
use emu198x_runtime_sinclair_zx_spectrum::{SpectrumMachine, SpectrumRuntime};
use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};

pub type Spectrum = SpectrumRuntime<SpectrumIssue3With48k>;
impl Replay for Spectrum {
    const NAME: &'static str = "spectrum-issue3-48k-pal";
    fn image(active: bool) -> Vec<u8> {
        let mut rom = vec![0; 16384];
        // DI, INC A, OUT ($fe),A, JR back to INC. Idle with DI, HALT.
        let code: &[u8] = if active {
            &[0xf3, 0x3c, 0xd3, 0xfe, 0x18, 0xfb]
        } else {
            &[0xf3, 0x76]
        };
        rom[..code.len()].copy_from_slice(code);
        rom
    }
    fn boot(rom: &[u8]) -> Result<Self> {
        Ok(Self::from_rom_bytes(rom)?)
    }
    fn core(&mut self) -> Result<u64> {
        let m = self.machine_mut();
        let n = m.frame_halfcycles() - m.hc();
        m.run_frame();
        Ok(n.into())
    }
    fn trace(&mut self, b: Bus) {
        self.machine_mut().observe_cpu_bus(move |t, z| {
            b.push(
                t.into(),
                z.addr,
                &[
                    z.data,
                    z.data_in,
                    z.mreq as u8,
                    z.iorq as u8,
                    z.rd as u8,
                    z.wr as u8,
                    z.m1 as u8,
                    z.rfsh as u8,
                    z.irq as u8,
                    z.nmi as u8,
                    z.wait as u8,
                ],
            )
        });
    }
}
fn vectors(rom: &mut [u8], entry: u16) {
    let start = rom.len() - 6;
    for v in rom[start..].as_chunks_mut::<2>().0 {
        v.copy_from_slice(&entry.to_le_bytes());
    }
}
impl Replay for BbcMicroRuntime {
    const NAME: &'static str = "bbc-model-b-pal";
    fn image(active: bool) -> Vec<u8> {
        let mut rom = vec![0xea; 16384];
        let mut code = vec![0x78];
        // Set CRTC geometry through the board, then select bitmap video.
        for (reg, value) in [127, 80, 98, 0x28, 38, 0, 32, 34, 0, 7, 0x20, 0, 6, 0]
            .into_iter()
            .enumerate()
        {
            code.extend([0xa9, reg as u8, 0x8d, 0, 0xfe, 0xa9, value, 0x8d, 1, 0xfe]);
        }
        code.extend([0xa9, 0x9c, 0x8d, 0x20, 0xfe, 0xa9, 0xf0, 0x8d, 0x21, 0xfe]);
        let addr = 0xc000 + code.len() as u16;
        // Cycle X through the first page of screen RAM.
        if active {
            code.extend([0xe8, 0x8a, 0x9d, 0, 0x30, 0x8d, 0x21, 0xfe]);
        }
        code.push(0x4c);
        code.extend(addr.to_le_bytes());
        rom[..code.len()].copy_from_slice(&code);
        vectors(&mut rom, 0xc000);
        rom
    }
    fn boot(rom: &[u8]) -> Result<Self> {
        Ok(Self::new(Bbc::BbcModelB, rom.to_vec())?)
    }
    fn core(&mut self) -> Result<u64> {
        let m = self.machine_mut().ok_or("BBC missing")?;
        let (n, done) = m.run_native_frame();
        if !done {
            return Err("BBC incomplete field".into());
        }
        drop(m.take_audio_buffer());
        Ok(n)
    }
    fn trace(&mut self, b: Bus) {
        self.machine_mut()
            .expect("booted BBC")
            .observe_cpu_bus(move |t, c| {
                b.push(
                    t,
                    c.addr,
                    &[
                        c.data,
                        c.data_in,
                        c.rw as u8,
                        c.sync as u8,
                        c.irq as u8,
                        c.nmi as u8,
                        c.rdy as u8,
                    ],
                )
            });
    }
}
impl Replay for NesRuntime {
    const NAME: &'static str = "nes-nrom-ntsc";
    const HAS_BUS: bool = false;
    fn image(active: bool) -> Vec<u8> {
        let mut cart = vec![0; 16 + 16384];
        cart[..5].copy_from_slice(b"NES\x1a\x01");
        // NROM with CHR RAM. Change the universal background colour via PPUADDR/PPUDATA.
        let code: &[u8] = if active {
            &[
                0x78, 0xa9, 0x3f, 0x8d, 6, 0x20, 0xa9, 0, 0x8d, 6, 0x20, 0xe8, 0x8e, 7, 0x20, 0x4c,
                1, 0x80,
            ]
        } else {
            &[0x78, 0x4c, 1, 0x80]
        };
        cart[16..16 + code.len()].copy_from_slice(code);
        vectors(&mut cart, 0x8000);
        cart
    }
    fn boot(rom: &[u8]) -> Result<Self> {
        let mut m = Self::blank(Nes::NesNtsc);
        let mut media = MediaSet::new();
        media.push(MediaImage::new("cartridge-1", MediaKind::Cartridge, rom));
        m.load_media(&media)?;
        Ok(m)
    }
    fn core(&mut self) -> Result<u64> {
        let m = self.machine_mut().ok_or("NES missing")?;
        let (n, done) = m.run_native_frame();
        if !done {
            return Err("NES incomplete field".into());
        }
        drop(m.take_audio_buffer());
        Ok(n)
    }
}
