//! Game Boy family machine catalogue.
//!
//! Concrete DMG, Pocket, SGB/SGB2, CGB and Advance-in-CGB-mode owners.
//! DMG0 is a boot-ROM revision. SGB execution remains partial (#326).

use emu198x_common_nintendo_game_boy::BootProfile;
use emu198x_shell::{
    CapabilitySet, ClockDesc, ClockRate, Family, FirmwareRequirement, FirmwareSource, MachineId,
    MachineProfile, MediaKind, MediaSlot, ProfileId, Region, WritebackPolicy, known_capability,
};

/// Supported Game Boy models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    /// Original Game Boy with the DMG0 boot-ROM exit profile.
    Dmg0,
    /// Original 1989 Game Boy (DMG-01). Grey-LCD, 4-shade palette,
    /// 4.194304 MHz master clock.
    Dmg,
    /// Game Boy Pocket skipped-boot profile.
    Mgb,
    /// Super Game Boy skipped-boot profile.
    Sgb,
    /// Super Game Boy 2 skipped-boot profile.
    Sgb2,
    /// Game Boy Color (CGB-001).
    Cgb,
    /// Game Boy Advance running Game Boy Color software.
    Agb,
}

/// Firmware id of the optional CGB boot ROM.
pub const CGB_BOOT_ROM_ID: &str = "cgb-boot-rom";
/// Firmware id of the optional early DMG boot ROM.
pub const DMG0_BOOT_ROM_ID: &str = "dmg0-boot-rom";
/// Firmware id of the optional DMG boot ROM.
pub const DMG_BOOT_ROM_ID: &str = "dmg-boot-rom";
/// Firmware id of the optional Pocket boot ROM.
pub const MGB_BOOT_ROM_ID: &str = "mgb-boot-rom";

impl Model {
    pub const ALL: [Self; 7] = [
        Self::Dmg0,
        Self::Dmg,
        Self::Mgb,
        Self::Sgb,
        Self::Sgb2,
        Self::Cgb,
        Self::Agb,
    ];
    pub const VARIANT_IDS: [&'static str; 7] = ["dmg0", "dmg", "mgb", "sgb", "sgb2", "cgb", "agb"];

    /// Whether this is colour hardware.
    #[must_use]
    pub const fn is_cgb(self) -> bool {
        matches!(self, Self::Cgb | Self::Agb)
    }

    /// Optional firmware for the selected existing model. SGB execution is separate.
    #[must_use]
    pub fn firmware_sources(self) -> Vec<FirmwareSource> {
        let source = match self {
            Self::Dmg0 => FirmwareSource::optional(DMG0_BOOT_ROM_ID, &["dmg0_boot.bin"])
                .with_env_var("EMU198X_GB_DMG0_BOOT_ROM"),
            Self::Dmg => FirmwareSource::optional(DMG_BOOT_ROM_ID, &["dmg_boot.bin"])
                .with_env_var("EMU198X_GB_DMG_BOOT_ROM"),
            Self::Mgb => FirmwareSource::optional(MGB_BOOT_ROM_ID, &["mgb_boot.bin"])
                .with_env_var("EMU198X_GB_MGB_BOOT_ROM"),
            Self::Cgb | Self::Agb => {
                FirmwareSource::optional(CGB_BOOT_ROM_ID, &["cgb_boot.bin", "cgb.bin"])
                    .with_env_var("EMU198X_GB_CGB_BOOT_ROM")
            }
            Self::Sgb | Self::Sgb2 => return Vec::new(),
        };
        vec![source]
    }

    pub(crate) const fn boot_firmware(self) -> Option<(&'static str, usize)> {
        match self {
            Self::Dmg0 => Some((
                DMG0_BOOT_ROM_ID,
                emu198x_common_nintendo_game_boy::MONO_BOOT_ROM_SIZE,
            )),
            Self::Dmg => Some((
                DMG_BOOT_ROM_ID,
                emu198x_common_nintendo_game_boy::MONO_BOOT_ROM_SIZE,
            )),
            Self::Mgb => Some((
                MGB_BOOT_ROM_ID,
                emu198x_common_nintendo_game_boy::MONO_BOOT_ROM_SIZE,
            )),
            Self::Cgb | Self::Agb => Some((
                CGB_BOOT_ROM_ID,
                emu198x_common_nintendo_game_boy::cgb::CGB_BOOT_ROM_SIZE,
            )),
            Self::Sgb | Self::Sgb2 => None,
        }
    }

    #[must_use]
    pub const fn variant_id(self) -> &'static str {
        match self {
            Self::Dmg0 => "dmg0",
            Self::Dmg => "dmg",
            Self::Mgb => "mgb",
            Self::Sgb => "sgb",
            Self::Sgb2 => "sgb2",
            Self::Cgb => "cgb",
            Self::Agb => "agb",
        }
    }

    #[must_use]
    pub fn from_variant_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|model| model.variant_id() == id || model.profile_id() == id)
    }

    /// Existing host budget in machine cycles; chip timing is unchanged.
    #[must_use]
    pub const fn frame_ticks(self) -> u64 {
        emu198x_common_nintendo_game_boy::MCYCLES_PER_FRAME as u64
    }

    /// Stable model identifier.
    #[must_use]
    pub const fn model_id(self) -> &'static str {
        self.profile_id()
    }

    /// Stable profile identifier.
    #[must_use]
    pub const fn profile_id(self) -> &'static str {
        match self {
            Self::Dmg0 => "nintendo-game-boy-dmg0",
            Self::Dmg => "nintendo-game-boy-dmg",
            Self::Mgb => "nintendo-game-boy-mgb",
            Self::Sgb => "nintendo-super-game-boy",
            Self::Sgb2 => "nintendo-super-game-boy-2",
            Self::Cgb => "nintendo-game-boy-color",
            Self::Agb => "nintendo-game-boy-advance",
        }
    }

    /// User-facing display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Dmg0 => "Nintendo Game Boy (DMG0 boot profile)",
            Self::Dmg => "Nintendo Game Boy (DMG)",
            Self::Mgb => "Nintendo Game Boy Pocket (MGB)",
            Self::Sgb => "Nintendo Super Game Boy (Game Boy execution only)",
            Self::Sgb2 => "Nintendo Super Game Boy 2 (Game Boy execution only)",
            Self::Cgb => "Nintendo Game Boy Color (CGB)",
            Self::Agb => "Nintendo Game Boy Advance (Game Boy Color software)",
        }
    }

    /// Year of original release.
    #[must_use]
    pub const fn release_year(self) -> u16 {
        match self {
            Self::Dmg0 | Self::Dmg => 1989,
            Self::Mgb => 1996,
            Self::Sgb => 1994,
            Self::Sgb2 | Self::Cgb => 1998,
            Self::Agb => 2001,
        }
    }

    /// Skipped-boot ROM exit profile used by the machine layer.
    #[must_use]
    pub const fn boot_profile(self) -> BootProfile {
        match self {
            Self::Dmg0 => BootProfile::Dmg0,
            Self::Dmg => BootProfile::DmgAbc,
            Self::Mgb => BootProfile::Mgb,
            Self::Sgb => BootProfile::Sgb,
            Self::Sgb2 => BootProfile::Sgb2,
            Self::Cgb => BootProfile::Cgb,
            Self::Agb => BootProfile::Agb,
        }
    }

    /// One-line hardware description for the profile summary.
    const fn hardware(self) -> &'static str {
        match self {
            Self::Dmg0 | Self::Dmg | Self::Mgb => {
                "160×144 monochrome Game Boy execution and four-channel audio, with optional model-matched boot firmware or its skipped-boot state."
            }
            Self::Sgb | Self::Sgb2 => {
                "Partial Super Game Boy support: Game Boy execution from the skipped-boot state. SGB boot firmware, SNES communication, borders and host timing remain unimplemented (#326)."
            }
            Self::Cgb => {
                "Game Boy Color hardware: banked memory, palettes, double speed, HDMA and optional boot firmware, including monochrome compatibility mode."
            }
            Self::Agb => {
                "Game Boy Advance execution of Game Boy Color software only, with its existing boot profile. This does not emulate the full Game Boy Advance."
            }
        }
    }
}

/// Returns the full Game Boy family catalogue.
#[must_use]
pub fn profiles() -> Vec<MachineProfile> {
    Model::ALL.into_iter().map(profile_for).collect()
}

/// Returns the metadata for one Game Boy model.
#[must_use]
pub fn profile_for(model: Model) -> MachineProfile {
    MachineProfile {
        machine_id: match model {
            Model::Dmg0 | Model::Dmg => MachineId::from("nintendo-game-boy"),
            Model::Mgb => MachineId::from("nintendo-game-boy-pocket"),
            Model::Sgb => MachineId::from("nintendo-super-game-boy"),
            Model::Sgb2 => MachineId::from("nintendo-super-game-boy-2"),
            Model::Cgb => MachineId::from("nintendo-game-boy-color"),
            Model::Agb => MachineId::from("nintendo-game-boy-advance"),
        },
        profile_id: ProfileId::from(model.profile_id()),
        display_name: model.display_name().into(),
        family: Family::GameBoy,
        // The DMG isn't really PAL/NTSC — the LCD is its own
        // refresh standard. `Other` is the closest fit.
        region: Region::Other,
        release_year: model.release_year(),
        summary: format!("{}: {}", model.display_name(), model.hardware()).into(),
        // run_until timestamps and native_frame_ticks count M-cycles, each
        // four master ticks. See knowledge/systems/nintendo-game-boy/timing.md
        // and SameBoy Core/sm83_cpu.c's four-cycle CPU advance. Describing
        // these timestamps as master ticks makes generic hosts run 4x fast.
        clock: ClockDesc::new(
            "m-cycle",
            ClockRate::from_ratio(emu198x_common_nintendo_game_boy::DMG_MASTER_HZ.into(), 4),
        ),
        firmware: model.boot_firmware().map_or_else(Vec::new, |(id, size)| {
            vec![FirmwareRequirement::new(
                id,
                format!("{} boot ROM ({size} bytes)", model.display_name()),
                true,
            )]
        }),
        media_slots: vec![MediaSlot::new(
            "cartridge",
            "Cartridge",
            MediaKind::Cartridge,
            false,
            WritebackPolicy::InMemoryOnly,
        )],
        capabilities: CapabilitySet::with_all([
            known_capability(emu198x_shell::capability::ids::AUDIO_OUTPUT),
            known_capability("variant-switch"),
            known_capability("controller-input"),
            known_capability("scripted-input"),
            known_capability("snapshot-export"),
            known_capability("snapshot-import"),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmg_profile_offers_optional_boot_firmware() {
        let profile = profile_for(Model::Dmg);
        assert_eq!(profile.firmware.len(), 1);
        assert_eq!(profile.firmware[0].id.as_ref(), DMG_BOOT_ROM_ID);
        assert!(profile.firmware[0].optional);
        assert_eq!(profile.media_slots.len(), 1);
        assert_eq!(profile.media_slots[0].id.as_ref(), "cartridge");
        assert_eq!(profile.media_slots[0].kind, MediaKind::Cartridge);
    }

    /// Every supported model returns one match arm for each of
    /// `model_id`, `profile_id`, `display_name`, `release_year`, and
    /// `boot_profile`. One assert per arm catches a regression where
    /// a rename or year-fix silently shifts a model boundary.
    #[test]
    fn every_model_has_consistent_metadata() {
        let dmg0 = Model::Dmg0;
        assert_eq!(dmg0.model_id(), "nintendo-game-boy-dmg0");
        assert_eq!(dmg0.profile_id(), "nintendo-game-boy-dmg0");
        assert_eq!(dmg0.display_name(), "Nintendo Game Boy (DMG0 boot profile)");
        assert_eq!(dmg0.release_year(), 1989);
        assert_eq!(dmg0.boot_profile(), BootProfile::Dmg0);

        let dmg = Model::Dmg;
        assert_eq!(dmg.model_id(), "nintendo-game-boy-dmg");
        assert_eq!(dmg.profile_id(), "nintendo-game-boy-dmg");
        assert_eq!(dmg.display_name(), "Nintendo Game Boy (DMG)");
        assert_eq!(dmg.release_year(), 1989);
        assert_eq!(dmg.boot_profile(), BootProfile::DmgAbc);

        let mgb = Model::Mgb;
        assert_eq!(mgb.model_id(), "nintendo-game-boy-mgb");
        assert_eq!(mgb.profile_id(), "nintendo-game-boy-mgb");
        assert_eq!(mgb.display_name(), "Nintendo Game Boy Pocket (MGB)");
        assert_eq!(mgb.release_year(), 1996);
        assert_eq!(mgb.boot_profile(), BootProfile::Mgb);

        let sgb = Model::Sgb;
        assert_eq!(sgb.model_id(), "nintendo-super-game-boy");
        assert_eq!(sgb.profile_id(), "nintendo-super-game-boy");
        assert_eq!(
            sgb.display_name(),
            "Nintendo Super Game Boy (Game Boy execution only)"
        );
        assert_eq!(sgb.release_year(), 1994);
        assert_eq!(sgb.boot_profile(), BootProfile::Sgb);

        let sgb2 = Model::Sgb2;
        assert_eq!(sgb2.model_id(), "nintendo-super-game-boy-2");
        assert_eq!(sgb2.profile_id(), "nintendo-super-game-boy-2");
        assert_eq!(
            sgb2.display_name(),
            "Nintendo Super Game Boy 2 (Game Boy execution only)"
        );
        assert_eq!(sgb2.release_year(), 1998);
        assert_eq!(sgb2.boot_profile(), BootProfile::Sgb2);
    }

    #[test]
    fn colour_models_offer_an_optional_boot_rom() {
        for model in [Model::Cgb, Model::Agb] {
            let profile = profile_for(model);
            assert_eq!(profile.firmware.len(), 1);
            assert_eq!(profile.firmware[0].id.as_ref(), CGB_BOOT_ROM_ID);
            assert!(profile.firmware[0].optional);
            assert_eq!(model.firmware_sources().len(), 1);
            assert!(model.firmware_sources()[0].optional);
        }
        assert_eq!(Model::Dmg.firmware_sources().len(), 1);
        assert!(Model::Sgb.firmware_sources().is_empty());
        assert!(Model::Sgb2.firmware_sources().is_empty());

        let cgb = Model::Cgb;
        assert_eq!(cgb.variant_id(), "cgb");
        assert_eq!(cgb.profile_id(), "nintendo-game-boy-color");
        assert_eq!(cgb.release_year(), 1998);
        assert_eq!(cgb.boot_profile(), BootProfile::Cgb);
        let agb = Model::Agb;
        assert_eq!(agb.variant_id(), "agb");
        assert_eq!(agb.profile_id(), "nintendo-game-boy-advance");
        assert_eq!(agb.release_year(), 2001);
        assert_eq!(agb.boot_profile(), BootProfile::Agb);
    }

    /// `profiles()` returns the full catalogue — seven models, each
    /// with the GameBoy family marker. A regression where someone
    /// drops a model from the vec should trip this immediately.
    #[test]
    fn profiles_returns_full_catalogue() {
        let all = profiles();
        assert_eq!(all.len(), 7);
        let boards = [
            "nintendo-game-boy",
            "nintendo-game-boy",
            "nintendo-game-boy-pocket",
            "nintendo-super-game-boy",
            "nintendo-super-game-boy-2",
            "nintendo-game-boy-color",
            "nintendo-game-boy-advance",
        ];
        for (profile, board) in all.iter().zip(boards) {
            assert_eq!(profile.machine_id.as_str(), board);
            assert_eq!(profile.family, Family::GameBoy);
            assert_eq!(profile.region, Region::Other);
            assert!(profile.firmware.iter().all(|firmware| firmware.optional));
            assert_eq!(profile.media_slots.len(), 1);
        }
        let ids: Vec<&str> = all.iter().map(|p| p.profile_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "nintendo-game-boy-dmg0",
                "nintendo-game-boy-dmg",
                "nintendo-game-boy-mgb",
                "nintendo-super-game-boy",
                "nintendo-super-game-boy-2",
                "nintendo-game-boy-color",
                "nintendo-game-boy-advance",
            ],
        );
    }
}
