//! Measure Read Data requests and sector boundaries on the +3 controller.

use std::error::Error;

use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_machine_sinclair_zx_spectrum_plus3::SpectrumPlus3;
use emu198x_nec_upd765a::dsk;

fn send(machine: &mut SpectrumPlus3, bytes: &[u8]) {
    assert_eq!(machine.fdc.read_status(), 0x80);
    for (index, &byte) in bytes.iter().enumerate() {
        let expected = if index == 0 { 0x80 } else { 0x90 };
        assert_eq!(machine.fdc.read_status() & 0xd0, expected);
        machine.fdc.write_data(byte);
    }
}

fn measure(
    disk: &[u8],
    delay_ms: u64,
    sector: u8,
    eot: u8,
    missing_last: bool,
) -> Result<(), Box<dyn Error>> {
    let mut machine = SpectrumPlus3::new();
    machine.insert_disk(dsk::parse(disk)?);
    // DI; LD BC,$1FFD; LD A,8; OUT (C),A; HALT.
    let motor_on = [0xf3, 0x01, 0xfd, 0x1f, 0x3e, 0x08, 0xed, 0x79, 0x76];
    for (address, byte) in (0x8000..).zip(motor_on) {
        machine.memory.write(address, byte);
    }
    machine.z80.regs.pc = 0x8000;
    machine.advance_tstates(64);
    assert!(machine.z80.halt);
    let cpu_hz = machine.fdc.host_tick_hz();
    machine.advance_tstates(u32::try_from(delay_ms * cpu_hz / 1000)?);
    send(&mut machine, &[0x03, 0xdf, 0x03]); // HLT=2 ms, non-DMA.
    send(&mut machine, &[0x46, 0, 0, 0, sector, 2, eot, 0x2a, 0xff]);
    let immediate = machine.fdc.read_status();
    let mut elapsed = 0;
    let length = (usize::from(eot - sector) + usize::from(!missing_last)) * 512;
    let mut arrivals = Vec::with_capacity(length);
    for index in 0..length {
        loop {
            match machine.fdc.read_status() & 0xf0 {
                0xf0 => break,
                0xd0 => panic!("result arrived before payload byte {index}"),
                _ => (),
            }
            assert!(elapsed < cpu_hz / 2, "Read Data timed out");
            machine.advance_tstates(1);
            elapsed += 1;
        }
        assert_eq!(
            machine.fdc.read_data(),
            sector + u8::try_from(index / 512)?,
            "wrong payload byte {index}"
        );
        arrivals.push(elapsed);
    }
    while machine.fdc.read_status() & 0xf0 != 0xd0 {
        assert_ne!(
            machine.fdc.read_status() & 0xf0,
            0xf0,
            "extra payload after the expected bytes"
        );
        assert!(elapsed < cpu_hz / 2, "Read Data result timed out");
        machine.advance_tstates(1);
        elapsed += 1;
    }
    let result: [u8; 7] = std::array::from_fn(|_| {
        assert_eq!(machine.fdc.read_status() & 0xf0, 0xd0);
        machine.fdc.read_data()
    });
    assert_eq!(machine.fdc.read_status(), 0x80);
    let expected_st1 = if missing_last { 0x04 } else { 0x80 };
    assert_eq!(result, [0x40, expected_st1, 0, 0, 0, eot, 2]);
    let microseconds = |ticks| ticks as f64 * 1_000_000.0 / cpu_hz as f64;
    if eot == sector {
        println!(
            "READ_DATA delay_ms={delay_ms} sector={sector} first_msr={immediate:02x} first_us={:.3} spacing_us={:.3} bytes={length} result={result:02x?}",
            microseconds(arrivals[0]),
            microseconds(arrivals[1] - arrivals[0]),
        );
    } else {
        let last_first = arrivals[511];
        let (event, end) = match arrivals.get(512) {
            Some(&time) => ("second_payload", time),
            None => ("missing_result", elapsed),
        };
        println!(
            "READ_DATA_CONTINUATION delay_ms={delay_ms} first_us={:.3} last_first_us={:.3} event={event} wait_us={:.3} bytes={length} result={result:02x?}",
            microseconds(arrivals[0]),
            microseconds(last_first),
            microseconds(end - last_first),
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected rotation DSK")?;
    let mode = args.next();
    if args.next().is_some() {
        return Err("expected a DSK path and at most one mode".into());
    }
    let disk = std::fs::read(path)?;
    match mode.as_deref().and_then(std::ffi::OsStr::to_str) {
        None if mode.is_none() => {
            for (delay_ms, sector) in [(500, 7), (575, 7), (700, 7), (500, 1)] {
                measure(&disk, delay_ms, sector, sector, false)?;
            }
        }
        Some("--next-sector") => measure(&disk, 500, 1, 2, false)?,
        Some("--missing-next") => measure(&disk, 500, 1, 2, true)?,
        _ => return Err("expected --next-sector or --missing-next".into()),
    }
    Ok(())
}
