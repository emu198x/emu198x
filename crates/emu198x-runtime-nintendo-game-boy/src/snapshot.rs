//! Versioned postcard envelopes; version 3 uses its exact legacy machine layout.
use crate::machine::GameBoyMachine;
use crate::runtime::GameBoyRuntime;
use emu198x_common_nintendo_game_boy::{GameBoyState, GameBoyV3};
use emu198x_shell::{MachineError, MachineTime};
use serde::{Deserialize, Serialize};

const SNAPSHOT_VERSION: u32 = 5;

#[derive(Serialize)]
struct SnapshotRefV5<'a> {
    base: GameBoyRuntimeSnapshotRefV4<'a>,
    idu_address: Option<u16>,
}

#[derive(Deserialize)]
struct SnapshotV5 {
    base: SnapshotV4,
    idu_address: Option<u16>,
}

#[derive(Serialize)]
struct GameBoyRuntimeSnapshotRefV4<'a> {
    version: u32,
    profile_id: &'a str,
    time: MachineTime,
    cartridge_bytes: Option<&'a [u8]>,
    machine: Option<&'a GameBoyMachine>,
    boot_rom: Option<&'a [u8]>,
}

#[derive(Deserialize)]
struct SnapshotV4 {
    version: u32,
    profile_id: String,
    time: MachineTime,
    cartridge_bytes: Option<Vec<u8>>,
    // Keep framebuffer copies out of the enclosing decode frames. Box preserves the wire layout.
    machine: Option<Box<GameBoyState>>,
    boot_rom: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct SnapshotV3 {
    version: u32,
    profile_id: String,
    time: MachineTime,
    cartridge_bytes: Option<Vec<u8>>,
    machine: Option<GameBoyV3>,
}

fn invalid(reason: impl Into<String>) -> MachineError {
    MachineError::InvalidSnapshot {
        reason: reason.into(),
    }
}

fn decode_exact<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, MachineError> {
    let (value, tail) = postcard::take_from_bytes(bytes)
        .map_err(|error| invalid(format!("decode failed: {error}")))?;
    if !tail.is_empty() {
        return Err(invalid("snapshot has trailing bytes"));
    }
    Ok(value)
}

fn decode_v3(bytes: &[u8]) -> Result<SnapshotV4, MachineError> {
    let old: SnapshotV3 = decode_exact(bytes)?;
    let machine = old.machine.map(|state| Box::new(GameBoyState::from(state)));
    let boot_rom = machine
        .as_deref()
        .and_then(GameBoyState::boot_rom)
        .map(<[u8]>::to_vec);
    Ok(SnapshotV4 {
        version: old.version,
        profile_id: old.profile_id,
        time: old.time,
        cartridge_bytes: old.cartridge_bytes,
        machine,
        boot_rom,
    })
}

pub(crate) fn encode(runtime: &GameBoyRuntime) -> Result<Vec<u8>, MachineError> {
    postcard::to_allocvec(&SnapshotRefV5 {
        base: GameBoyRuntimeSnapshotRefV4 {
            version: SNAPSHOT_VERSION,
            profile_id: runtime.profile().profile_id.as_str(),
            time: runtime.time_value(),
            cartridge_bytes: runtime.cartridge_bytes(),
            machine: runtime.machine(),
            boot_rom: runtime.boot_rom(),
        },
        idu_address: runtime.machine().and_then(|machine| machine.cpu().idu_addr),
    })
    .map_err(|error| invalid(format!("encode failed: {error}")))
}

pub(crate) fn decode(runtime: &mut GameBoyRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u32>(bytes)
        .map_err(|error| invalid(format!("decode failed: {error}")))?;
    let (snapshot, idu_address) = match version {
        3 => (decode_v3(bytes)?, None),
        4 => (decode_exact(bytes)?, None),
        SNAPSHOT_VERSION => {
            let current: SnapshotV5 = decode_exact(bytes)?;
            (current.base, current.idu_address)
        }
        other => return Err(invalid(format!("unsupported snapshot version {other}"))),
    };
    if snapshot.version != version {
        return Err(invalid("snapshot version mismatch"));
    }
    if snapshot.profile_id != runtime.profile().profile_id.as_str() {
        return Err(invalid(format!(
            "snapshot profile {} does not match runtime profile {}",
            snapshot.profile_id,
            runtime.profile().profile_id.as_str()
        )));
    }
    if let Some(boot) = &snapshot.boot_rom {
        let Some((_, size)) = runtime.model().boot_firmware() else {
            return Err(invalid("boot firmware is not supported on this model"));
        };
        if boot.len() != size {
            return Err(invalid("snapshot boot firmware has the wrong size"));
        }
    }
    if let Some(machine) = &snapshot.machine {
        machine
            .validate_boot_state(runtime.model().boot_profile())
            .map_err(invalid)?;
        if machine.boot_rom() != snapshot.boot_rom.as_deref() {
            return Err(invalid("snapshot firmware and machine boot image disagree"));
        }
    } else if idu_address.is_some() {
        return Err(invalid("snapshot has a CPU address without a machine"));
    }
    // All decoding and validation completes before replacing any live state.
    let profile = runtime.model().boot_profile();
    let machine = snapshot
        .machine
        .map(|mut state| {
            state.restore_idu_address(idu_address);
            GameBoyMachine::from_state(profile, *state)
        })
        .transpose()
        .map_err(invalid)?;
    runtime.set_machine(machine);
    runtime.set_cartridge_bytes(snapshot.cartridge_bytes);
    runtime.set_boot_rom(snapshot.boot_rom);
    runtime.set_time(snapshot.time);
    runtime.clear_audio_buffer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{GameBoyRuntimeSnapshotRefV4, decode};
    use crate::{GameBoyMachine, Model, runtime::GameBoyRuntime};
    use emu198x_shell::{MachineError, MachineTime};

    const LOGO_ROM: &[u8] =
        include_bytes!("../../../test-data/synthetic-cartridges/nintendo-game-boy-logo.gb");

    #[test]
    fn v4_restores_live_boot_machine_without_a_pending_idu_address() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        let boot = vec![0; 256];
        let (_, mut machine) = GameBoyMachine::try_from_rom_with_boot_rom(
            LOGO_ROM.to_vec(),
            Model::Dmg.boot_profile(),
            Some(boot.clone()),
        )
        .expect("synthetic boot machine");
        machine.step_m_cycle();
        let bytes = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 4,
            profile_id: runtime.profile().profile_id.as_str(),
            time: MachineTime::new(1),
            cartridge_bytes: Some(LOGO_ROM),
            machine: Some(&machine),
            boot_rom: Some(&boot),
        })
        .expect("v4 machine");
        decode(&mut runtime, &bytes).expect("restore v4");
        let restored = runtime.machine().expect("restored machine");
        assert_eq!(restored.cpu_pc(), machine.cpu_pc());
        assert_eq!(restored.cpu().idu_addr, None);
        assert_eq!(runtime.boot_rom(), Some(boot.as_slice()));
        assert_eq!(runtime.time_value(), MachineTime::new(1));
        assert_eq!(super::encode(&runtime).expect("resave")[0], 5);
    }

    #[test]
    fn v5_continues_pending_idu_corruption_on_the_same_oam_row() {
        // LD DE,$FE00; loop: INC DE; DEC DE; JR loop.
        let mut boot = vec![0; 256];
        boot[..7].copy_from_slice(&[0x11, 0, 0xfe, 0x13, 0x1b, 0x18, 0xfc]);
        let (_, mut machine) = GameBoyMachine::try_from_rom_with_boot_rom(
            LOGO_ROM.to_vec(),
            Model::Dmg.boot_profile(),
            Some(boot.clone()),
        )
        .expect("synthetic boot machine");
        let initial_oam: Vec<u8> = (0..0xa0).collect();
        for (offset, &byte) in (0u16..).zip(&initial_oam) {
            machine.poke(0xfe00 + offset, byte);
        }
        machine.poke(0xff40, 0x81);
        for _ in 0..114 {
            machine.step_m_cycle();
        }
        assert_eq!(machine.peek(0xff44), 1);
        for _ in 0..7 {
            if matches!(machine.cpu().idu_addr, Some(0xfe00 | 0xfe01)) {
                break;
            }
            machine.step_m_cycle();
        }
        let pending = machine.cpu().idu_addr;
        assert!(matches!(pending, Some(0xfe00 | 0xfe01)));

        let mut original = GameBoyRuntime::blank(Model::Dmg);
        original.set_machine(Some(machine));
        original.set_boot_rom(Some(boot));
        original.set_cartridge_bytes(Some(LOGO_ROM.to_vec()));
        let bytes = super::encode(&original).expect("save pending IDU address");
        let mut restored = GameBoyRuntime::blank(Model::Dmg);
        decode(&mut restored, &bytes).expect("restore pending IDU address");

        let mut without_pending = GameBoyRuntime::blank(Model::Dmg);
        let prior = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 4,
            profile_id: original.profile().profile_id.as_str(),
            time: original.time_value(),
            cartridge_bytes: original.cartridge_bytes(),
            machine: original.machine(),
            boot_rom: original.boot_rom(),
        })
        .expect("save equivalent v4 state");
        decode(&mut without_pending, &prior).expect("restore without pending address");

        let original = original.machine_mut().expect("original machine");
        let restored = restored.machine_mut().expect("restored machine");
        let without_pending = without_pending.machine_mut().expect("v4 machine");
        assert_eq!(restored.cpu().idu_addr, pending);
        for machine in [&mut *original, &mut *restored, &mut *without_pending] {
            machine.step_m_cycle();
            machine.poke(0xff40, 0);
        }
        let read_oam = |machine: &GameBoyMachine| -> Vec<_> {
            (0xfe00..0xfea0).map(|addr| machine.peek(addr)).collect()
        };
        let uninterrupted_oam = read_oam(original);
        assert_ne!(uninterrupted_oam, initial_oam);
        assert_ne!(uninterrupted_oam, read_oam(without_pending));
        assert_eq!(read_oam(restored), uninterrupted_oam);
    }

    /// Decode rejects a snapshot whose version field is not the one
    /// the runtime knows. We can't reach this via the public encode
    /// path (which always writes `SNAPSHOT_VERSION`), so craft a
    /// future-version envelope here and confirm the version check
    /// fails before profile validation.
    #[test]
    fn decode_rejects_unsupported_version() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        let bytes = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 999,
            profile_id: runtime.profile().profile_id.as_str(),
            time: MachineTime::default(),
            cartridge_bytes: None,
            machine: None,
            boot_rom: None,
        })
        .expect("synthetic envelope should encode");

        let err = decode(&mut runtime, &bytes).expect_err("future version should reject");
        match err {
            MachineError::InvalidSnapshot { reason } => {
                assert!(
                    reason.contains("unsupported snapshot version"),
                    "unexpected reason: {reason}",
                );
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
    }
    #[test]
    fn malformed_v4_firmware_and_trailing_data_do_not_replace_live_state() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        let before = super::encode(&runtime).expect("before");
        let wrong_size = [0; 255];
        let invalid = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 4,
            profile_id: runtime.profile().profile_id.as_str(),
            time: MachineTime::new(123),
            cartridge_bytes: None,
            machine: None,
            boot_rom: Some(&wrong_size),
        })
        .expect("invalid firmware fixture");
        let mut trailing = before.clone();
        trailing.push(0);
        for bytes in [&invalid[..], &trailing[..], &before[..before.len() - 1]] {
            assert!(decode(&mut runtime, bytes).is_err());
            assert_eq!(super::encode(&runtime).expect("unchanged"), before);
        }
    }

    #[test]
    fn firmware_cache_and_machine_cannot_disagree_on_restore() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        let before = super::encode(&runtime).expect("before");
        let rom =
            include_bytes!("../../../test-data/synthetic-cartridges/nintendo-game-boy-logo.gb")
                .to_vec();
        let (_, machine) = GameBoyMachine::try_from_rom_with_boot_rom(
            rom,
            Model::Dmg.boot_profile(),
            Some(vec![0; 256]),
        )
        .expect("synthetic boot machine");
        let other = [1; 256];
        let bytes = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 4,
            profile_id: runtime.profile().profile_id.as_str(),
            time: MachineTime::new(123),
            cartridge_bytes: Some(machine.cartridge().rom()),
            machine: Some(&machine),
            boot_rom: Some(&other),
        })
        .expect("inconsistent firmware fixture");
        assert!(decode(&mut runtime, &bytes).is_err());
        assert_eq!(super::encode(&runtime).expect("unchanged"), before);
    }
    #[test]
    fn machine_hardware_must_match_the_envelope_profile() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        let before = super::encode(&runtime).expect("before");
        let rom =
            include_bytes!("../../../test-data/synthetic-cartridges/nintendo-game-boy-logo.gb")
                .to_vec();
        let (_, machine) =
            GameBoyMachine::try_from_rom_with_boot_rom(rom, Model::Cgb.boot_profile(), None)
                .expect("colour machine");
        let bytes = postcard::to_allocvec(&GameBoyRuntimeSnapshotRefV4 {
            version: 4,
            profile_id: runtime.profile().profile_id.as_str(),
            time: MachineTime::new(123),
            cartridge_bytes: Some(machine.cartridge().rom()),
            machine: Some(&machine),
            boot_rom: None,
        })
        .expect("mislabelled hardware fixture");
        assert!(decode(&mut runtime, &bytes).is_err());
        assert_eq!(super::encode(&runtime).expect("unchanged"), before);
    }
}
