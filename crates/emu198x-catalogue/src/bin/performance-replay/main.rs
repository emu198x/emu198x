//! Native synthetic replays. Correctness and cost are separate runs.
mod machines;
use emu198x_shell::{
    AudioCapture, HeadlessSession, HostIo, LatestFrameCapture, MachineCore, NullAudioSink,
    NullFrameSink, NullTraceSink, StopReason,
};
use serde_json::{Value, json};
use std::{
    hash::Hasher,
    sync::{Arc, Mutex},
    time::Instant,
};
use twox_hash::XxHash64;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default, Clone)]
struct Bus(Arc<Mutex<(XxHash64, u64)>>);
impl Bus {
    fn push(&self, t: u64, addr: u16, pins: &[u8]) {
        let mut b = self.0.lock().expect("bus observer");
        b.0.write(&t.to_le_bytes());
        b.0.write(&addr.to_le_bytes());
        b.0.write(pins);
        b.1 += 1;
    }
}
trait Replay: MachineCore + Sized {
    const NAME: &'static str;
    const HAS_BUS: bool = true;
    fn image(active: bool) -> Vec<u8>;
    fn boot(image: &[u8]) -> Result<Self>;
    fn core(&mut self) -> Result<u64>;
    fn trace(&mut self, _bus: Bus) {
        unreachable!("observer unavailable")
    }
}
fn digest(data: &[u8]) -> String {
    let mut h = XxHash64::default();
    h.write(data);
    format!("{:016x}", h.finish())
}
fn evidence<M: Replay>(rom: &[u8], frames: usize, traced: bool) -> Result<Vec<Value>> {
    let mut m = M::boot(rom)?;
    let bus = Bus::default();
    if traced {
        m.trace(bus.clone());
    }
    let mut video = LatestFrameCapture::default();
    let mut rows = Vec::new();
    let mut resume = None;
    for i in 1..=frames {
        let mut audio = AudioCapture::default();
        let result = m.run_frame(&mut HostIo {
            input_events: &[],
            frame_sink: &mut video,
            audio_sink: &mut audio,
            trace_sink: &mut NullTraceSink,
        })?;
        if result.stop_reason != StopReason::ReachedTarget || video.frames_seen() != i as u64 {
            return Err("missing or extra native frame".into());
        }
        let frame = video.frame().ok_or("missing video")?;
        let sound = audio.audio().ok_or("missing audio")?;
        if frame.pixels.is_empty() || sound.samples.is_empty() || frame.timestamp != m.time() {
            return Err("empty or mistimed evidence".into());
        }
        let samples: Vec<_> = sound
            .samples
            .iter()
            .flat_map(|x| x.to_bits().to_le_bytes())
            .collect();
        let signal = frame.signal.as_ref().map(|s| {
            let mut h = XxHash64::default();
            for x in &s.codes {
                h.write(&x.to_le_bytes())
            }
            for x in s.levels.iter().flatten() {
                h.write(&x.to_le_bytes())
            }
            h.write(format!("{:?}{:?}{:?}", s.timing, s.encoding, s.field).as_bytes());
            format!("{:016x}", h.finish())
        });
        let mut row = json!({
            "frame": i, "ticks": m.time().get(),
            "width": frame.width, "height": frame.height,
            "format": format!("{:?}", frame.format),
            "native": digest(&frame.pixels), "rgba": digest(&frame.rgba_pixels()?),
            "signal": signal, "painted": video.last_painted_frame(),
            "samples": sound.samples.len(), "rate": sound.sample_rate,
            "channels": sound.channels, "audio": digest(&samples),
        });
        if traced {
            let mut b = bus.0.lock().expect("observer");
            if b.1 == 0 {
                return Err("empty CPU trace".into());
            }
            row["bus"] = json!({"events":b.1,"digest":format!("{:016x}",b.0.finish())});
            *b = Default::default();
        }
        if i == frames / 2 || i == frames {
            let state = m.snapshot()?;
            row["state"] = json!(digest(&state));
            if i == frames / 2 && !traced {
                let mut copy = M::boot(rom)?;
                copy.restore(&state)?;
                resume = Some(copy);
            }
        }
        rows.push(row);
    }
    if let Some(mut copy) = resume {
        for expected in &rows[frames / 2..] {
            let mut v = LatestFrameCapture::default();
            let mut a = AudioCapture::default();
            copy.run_frame(&mut HostIo {
                input_events: &[],
                frame_sink: &mut v,
                audio_sink: &mut a,
                trace_sink: &mut NullTraceSink,
            })?;
            let samples: Vec<_> = a
                .audio()
                .ok_or("restore audio")?
                .samples
                .iter()
                .flat_map(|x| x.to_bits().to_le_bytes())
                .collect();
            if expected["ticks"] != copy.time().get()
                || expected["rgba"] != digest(&v.frame().ok_or("restore frame")?.rgba_pixels()?)
                || expected["audio"] != digest(&samples)
            {
                return Err(
                    format!("{} restore divergence at {}", M::NAME, expected["frame"]).into(),
                );
            }
        }
        if rows[frames - 1]["state"] != digest(&copy.snapshot()?) {
            return Err(format!("{} restored state differs", M::NAME).into());
        }
    }
    Ok(rows)
}
fn measure<M: Replay>(rom: &[u8], layer: &str, n: usize, ticks: u64) -> Result<(u64, u64, u64)> {
    let cold = Instant::now();
    let mut m = M::boot(rom)?;
    let mut elapsed = 0;
    let mut step: Box<dyn FnMut() -> Result<u64>> = match layer {
        "core" => Box::new(move || {
            elapsed += m.core()?;
            Ok(elapsed)
        }),
        "runtime" => Box::new(move || {
            let r = m.run_frame(&mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            })?;
            if r.stop_reason != StopReason::ReachedTarget {
                return Err("incomplete runtime frame".into());
            }
            Ok(m.time().get())
        }),
        "capture" => {
            let mut s = HeadlessSession::new(m, ticks);
            Box::new(move || {
                let before = s.frames_emitted();
                s.run_frames(1)?;
                if s.frames_emitted() != before + 1 {
                    return Err("missing frame".into());
                }
                Ok(s.time().get())
            })
        }
        _ => return Err("unknown layer".into()),
    };
    step()?;
    let startup = cold.elapsed().as_nanos() as u64;
    for _ in 0..3 {
        step()?;
    }
    let start = Instant::now();
    let mut end = 0;
    for _ in 0..n {
        end = step()?;
    }
    Ok((startup, start.elapsed().as_nanos() as u64 / n as u64, end))
}
fn run<M: Replay>(active: bool, n: usize, reps: usize) -> Result<Value> {
    let rom = M::image(active);
    let mut rows = evidence::<M>(&rom, n + 4, false)?;
    if M::HAS_BUS {
        let traced = evidence::<M>(&rom, n + 4, true)?;
        for (a, mut b) in rows.iter_mut().zip(traced) {
            let bus = b
                .as_object_mut()
                .expect("checkpoint")
                .remove("bus")
                .expect("trace");
            if *a != b {
                return Err("trace changed replay".into());
            }
            a["bus"] = bus;
        }
    }
    let mut costs = json!({"interactive":null,"host_instructions":null,"allocation_bytes":null});
    for layer in ["core", "runtime", "capture"] {
        let mut cold = vec![];
        let mut times = vec![];
        for _ in 0..reps {
            let (boot, ns, end) = measure::<M>(
                &rom,
                layer,
                n,
                rows[0]["ticks"].as_u64().ok_or("missing first timestamp")?,
            )?;
            if rows[n + 3]["ticks"] != end {
                return Err(format!(
                    "{} {layer} time differs: {end} vs {}",
                    M::NAME,
                    rows[n + 3]["ticks"]
                )
                .into());
            }
            cold.push(boot);
            times.push(ns);
        }
        times.sort_unstable();
        costs[layer] = json!({"startup_ns":cold,"ns_per_frame":times,"median_ns":times[reps/2]});
    }
    Ok(
        json!({"model":M::NAME,"active":active,"fixture":digest(&rom),"checkpoints":rows,"cost":costs}),
    )
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let n: usize = args.next().unwrap_or_else(|| "16".into()).parse()?;
    let reps: usize = args.next().unwrap_or_else(|| "5".into()).parse()?;
    if !(1..=10000).contains(&n) || !(1..=101).contains(&reps) || args.next().is_some() {
        return Err("usage: performance-replay [frames 1..10000] [repetitions 1..101]".into());
    }
    let mut runs = vec![];
    for active in [false, true] {
        runs.push(run::<machines::Spectrum>(active, n, reps)?);
        runs.push(run::<emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime>(
            active, n, reps,
        )?);
        runs.push(run::<emu198x_runtime_nintendo_nes::NesRuntime>(
            active, n, reps,
        )?);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema": 1, "warmup": 4, "frames": n, "repetitions": reps,
            "runs": runs, "arch": std::env::consts::ARCH, "os": std::env::consts::OS,
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_workloads_repeat_and_restore() -> Result<()> {
        fn check<M: Replay>() -> Result<()> {
            for active in [false, true] {
                let image = M::image(active);
                let first = evidence::<M>(&image, 4, false)?;
                assert_eq!(first, evidence::<M>(&image, 4, false)?, "{}", M::NAME);
            }
            Ok(())
        }
        check::<machines::Spectrum>()?;
        check::<emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime>()?;
        check::<emu198x_runtime_nintendo_nes::NesRuntime>()
    }

    #[test]
    fn border_write_change_is_visible() -> Result<()> {
        let mut image = machines::Spectrum::image(true);
        let reference = evidence::<machines::Spectrum>(&image, 4, true)?;
        image[1] = 0x3d; // DEC A in place of INC A, same instruction timing.
        let changed = evidence::<machines::Spectrum>(&image, 4, true)?;
        assert_eq!(reference[0]["ticks"], changed[0]["ticks"]);
        assert_ne!(reference[0]["bus"], changed[0]["bus"]);
        assert_ne!(reference[0]["rgba"], changed[0]["rgba"]);
        Ok(())
    }
}
