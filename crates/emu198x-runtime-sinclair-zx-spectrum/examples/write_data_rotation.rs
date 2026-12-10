//! Measure the first Write Data request or rejection on the Spectrum +3.

use std::error::Error;

use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_machine_sinclair_zx_spectrum_plus3::SpectrumPlus3;
use emu198x_nec_upd765a::dsk;

fn send(machine: &mut SpectrumPlus3, bytes: &[u8]) {
    for (index, &byte) in bytes.iter().enumerate() {
        let status = if index == 0 { 0x80 } else { 0x90 };
        assert_eq!(machine.fdc.read_status() & 0xf0, status);
        machine.fdc.write_data(byte);
    }
}

fn wait_for(machine: &mut SpectrumPlus3, statuses: &[u8], ticks: &mut u64) -> u8 {
    let limit = machine.fdc.host_tick_hz() / 2;
    loop {
        let status = machine.fdc.read_status() & 0xf0;
        if statuses.contains(&status) {
            return status;
        }
        assert!(*ticks < limit, "timed out waiting for MSR {statuses:02x?}");
        machine.advance_tstates(1);
        *ticks += 1;
    }
}

fn measure(disk: &[u8], delay_ms: u64, mode: &str) -> Result<(), Box<dyn Error>> {
    let (sector, expected_st1) = match mode {
        "write" => (7, 0x80),
        "missing" => (10, 0x04),
        "protected" => (7, 0x02),
        _ => return Err("expected write, missing, or protected".into()),
    };
    let writable = mode != "protected";
    let mut expected_disk = dsk::parse(disk)?;
    let mut machine = SpectrumPlus3::new();
    machine
        .fdc
        .insert_disk_with_writable(0, expected_disk.clone(), writable);

    // DI; LD BC,$1FFD; LD A,8; OUT (C),A; HALT.
    for (address, byte) in (0x8000..).zip([0xf3, 1, 0xfd, 0x1f, 0x3e, 8, 0xed, 0x79, 0x76]) {
        machine.memory.write(address, byte);
    }
    machine.z80.regs.pc = 0x8000;
    machine.advance_tstates(64);
    assert!(machine.z80.halt);
    let hz = machine.fdc.host_tick_hz();
    machine.advance_tstates(u32::try_from(delay_ms * hz / 1000)?);
    send(&mut machine, &[3, 0xdf, 3]);
    send(
        &mut machine,
        &[0x45, 0, 0, 0, sector, 2, sector, 0x2a, 0xff],
    );

    let mut ticks = 0;
    let status = wait_for(&mut machine, &[0xb0, 0xd0], &mut ticks);
    let first = ticks;
    let mut second = first;
    let mut third = first;
    if mode == "write" {
        assert_eq!(status, 0xb0, "write must request data");
        let expected_sector = expected_disk.tracks[0][0]
            .sectors
            .iter_mut()
            .find(|candidate| candidate.id == sector)
            .expect("fixture contains the requested sector");
        for (index, byte) in expected_sector.data.iter_mut().enumerate() {
            assert_eq!(wait_for(&mut machine, &[0xb0, 0xd0], &mut ticks), 0xb0);
            if index == 1 {
                second = ticks;
            } else if index == 2 {
                third = ticks;
            }
            *byte = (index as u8).wrapping_mul(13).wrapping_add(0x51);
            machine.fdc.write_data(*byte);
        }
    } else {
        assert_eq!(status, 0xd0, "rejected command must never request data");
    }
    let result: [u8; 7] = std::array::from_fn(|_| {
        assert_eq!(wait_for(&mut machine, &[0xb0, 0xd0], &mut ticks), 0xd0);
        machine.fdc.read_data()
    });
    assert_eq!(machine.fdc.read_status(), 0x80);
    // At EOT, the sector model returns the next cylinder and sector 1.
    // For a rejection it returns the requested CHRN.
    let (cylinder, result_sector) = if mode == "write" { (1, 1) } else { (0, sector) };
    assert_eq!(
        result,
        [0x40, expected_st1, 0, cylinder, 0, result_sector, 2]
    );
    assert_eq!(
        dsk::encode_extended(machine.fdc.disk_for_export(0)?)?,
        dsk::encode_extended(&expected_disk)?,
        "complete in-memory image"
    );
    let micros = |elapsed| elapsed as f64 * 1_000_000.0 / hz as f64;
    println!(
        "WRITE_DATA mode={mode} delay_ms={delay_ms} wait_us={:.3} first_spacing_us={:.3} next_spacing_us={:.3} result={result:02x?} image=verified",
        micros(first),
        micros(second - first),
        micros(third - second),
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a rotation DSK")?;
    let disk = std::fs::read(path)?;
    for mode in ["write", "missing", "protected"] {
        for delay in [500, 575, 700] {
            measure(&disk, delay, mode)?;
        }
    }
    Ok(())
}
