//! Capture the +3 controller's first Read ID after distinct spin-up delays.

use std::error::Error;

use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_machine_sinclair_zx_spectrum_plus3::SpectrumPlus3;
use emu198x_nec_upd765a::dsk;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected path to the rotation DSK")?;
    let empty = args.next().is_some_and(|flag| flag == "--empty");
    let disk = std::fs::read(path)?;
    for delay_ms in [500, 575, 700] {
        let mut machine = SpectrumPlus3::new();
        machine.insert_disk(dsk::parse(&disk)?);

        // DI; LD BC,$1FFD; LD A,8; OUT (C),A; HALT
        let motor_on = [0xf3, 0x01, 0xfd, 0x1f, 0x3e, 0x08, 0xed, 0x79, 0x76];
        for (address, byte) in (0x8000..).zip(motor_on) {
            machine.memory.write(address, byte);
        }
        machine.z80.regs.pc = 0x8000;
        machine.advance_tstates(64);
        assert!(machine.z80.halt, "the motor-on program did not finish");

        let cpu_hz = machine.fdc.host_tick_hz();
        machine.advance_tstates(u32::try_from(delay_ms * cpu_hz / 1000)?);
        assert_eq!(machine.fdc.read_status(), 0x80);
        machine.fdc.write_data(0x4a);
        assert_eq!(machine.fdc.read_status(), 0x90);
        machine.fdc.write_data(0);
        let immediate = machine.fdc.read_status();
        let mut elapsed = 0;
        while machine.fdc.read_status() & 0xd0 != 0xd0 {
            assert!(elapsed < cpu_hz / 2, "Read ID timed out");
            machine.advance_tstates(1);
            elapsed += 1;
        }
        let result: [u8; 7] = std::array::from_fn(|_| {
            assert_eq!(machine.fdc.read_status() & 0xd0, 0xd0);
            machine.fdc.read_data()
        });
        assert_eq!(machine.fdc.read_status(), 0x80);
        if empty {
            assert_eq!(result[..3], [0x40, 0x05, 0], "missing ID must fail");
        } else {
            assert_eq!(result[..5], [0; 5], "Read ID must succeed on track 0");
            assert!((1..=9).contains(&result[5]), "ID is outside this track");
            assert_eq!(result[6], 2, "fixture sectors are 512 bytes");
        }
        println!(
            "READ_ID delay_ms={delay_ms} first_msr={immediate:02x} ready_ms={:.3} bytes={result:02x?}",
            elapsed as f64 * 1000.0 / cpu_hz as f64
        );
    }
    Ok(())
}
