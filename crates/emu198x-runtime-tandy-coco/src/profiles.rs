//! Tandy CoCo profile catalogue.

use emu198x_shell::{
    CapabilitySet, ClockDesc, ClockRate, Family, FirmwareRequirement, MachineId, MachineProfile,
    MediaKind, MediaSlot, ProfileId, Region, WritebackPolicy, known_capability,
};
use serde::{Deserialize, Serialize};

/// Tandy CoCo model.
///
/// A save records the model as a postcard variant index. The CoCo split
/// from the Dragon family with the Dragon 32 and Dragon 64 at indices 0 and
/// 1, so the CoCo 1 and CoCo 2 stay at 2 and 3 to keep every existing save
/// readable. [`Model::wire_index`] holds those numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    /// Tandy Color Computer (1980), NTSC: 16 or 32 KiB, Color BASIC with
    /// Extended Color BASIC if fitted.
    Coco1Ntsc,
    /// Tandy Color Computer 2 (1983), NTSC, with 64 KiB.
    Coco2Ntsc,
}

/// The save-file shape of [`Model`]: the variant order the saves were
/// written with, Dragon slots included. Only used to read them back.
/// Its variant names are the JSON wire names, so `CoCo1Ntsc` and `CoCo2Ntsc` keep their spelling.
#[derive(Deserialize)]
#[serde(rename = "Model")]
enum WireModel {
    Dragon32Pal,
    Dragon64Pal,
    CoCo1Ntsc,
    CoCo2Ntsc,
}

impl Serialize for Model {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let name = match self {
            Self::Coco1Ntsc => "CoCo1Ntsc",
            Self::Coco2Ntsc => "CoCo2Ntsc",
        };
        serializer.serialize_unit_variant("Model", self.wire_index(), name)
    }
}

impl<'de> Deserialize<'de> for Model {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match WireModel::deserialize(deserializer)? {
            WireModel::CoCo1Ntsc => Ok(Self::Coco1Ntsc),
            WireModel::CoCo2Ntsc => Ok(Self::Coco2Ntsc),
            WireModel::Dragon32Pal | WireModel::Dragon64Pal => Err(serde::de::Error::custom(
                "this save names a Dragon model, not a Tandy CoCo",
            )),
        }
    }
}

impl Model {
    pub const ALL: [Self; 2] = [Self::Coco1Ntsc, Self::Coco2Ntsc];
    pub const VARIANT_IDS: [&'static str; 2] = ["coco1", "coco2"];

    /// The variant index a save records for this model.
    const fn wire_index(self) -> u32 {
        match self {
            Self::Coco1Ntsc => 2,
            Self::Coco2Ntsc => 3,
        }
    }

    /// The board's television standard.
    #[must_use]
    pub const fn video_standard(self) -> emu198x_common_tandy_coco::VideoStandard {
        emu198x_common_tandy_coco::VideoStandard::Ntsc
    }

    #[must_use]
    pub const fn variant_id(self) -> &'static str {
        match self {
            Self::Coco1Ntsc => "coco1",
            Self::Coco2Ntsc => "coco2",
        }
    }

    #[must_use]
    pub fn from_variant_id(id: &str) -> Option<Self> {
        match id {
            "coco1" | "coco" | "tandy-coco-1-ntsc" => Some(Self::Coco1Ntsc),
            "coco2" | "tandy-coco-2-ntsc" => Some(Self::Coco2Ntsc),
            _ => None,
        }
    }

    #[must_use]
    pub fn firmware_sources(self) -> Vec<emu198x_shell::FirmwareSource> {
        use emu198x_shell::FirmwareSource;
        match self {
            // XRoar's and MAME's file names, newest revision first.
            Self::Coco1Ntsc | Self::Coco2Ntsc => vec![
                FirmwareSource::required(
                    COCO_COLOR_BASIC_ROM_ID,
                    &["bas13.rom", "bas12.rom", "bas11.rom", "bas10.rom"],
                )
                .with_env_var("EMU198X_COCO_BASIC_ROM"),
                FirmwareSource::optional(
                    COCO_EXTENDED_BASIC_ROM_ID,
                    &["extbas11.rom", "extbas10.rom"],
                )
                .with_env_var("EMU198X_COCO_EXTBASIC_ROM"),
            ],
        }
    }

    #[must_use]
    pub const fn frame_ticks(self) -> u64 {
        self.video_standard().frame_cycles()
    }

    /// Existing native-window budget, retained independently of the harness's
    /// completed-VDG-frame budget.
    #[must_use]
    pub const fn native_frame_ticks(self) -> u64 {
        894_886 / self.video_standard().frame_hz()
    }

    /// Stable profile identifier.
    #[must_use]
    pub const fn profile_id(self) -> &'static str {
        match self {
            Self::Coco1Ntsc => "tandy-coco-1-ntsc",
            Self::Coco2Ntsc => "tandy-coco-2-ntsc",
        }
    }

    /// User-facing display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Coco1Ntsc => "Tandy Color Computer (NTSC)",
            Self::Coco2Ntsc => "Tandy Color Computer 2 (NTSC)",
        }
    }

    /// Firmware image identifier used by the shared shell.
    #[must_use]
    pub const fn firmware_id(self) -> &'static str {
        match self {
            Self::Coco1Ntsc | Self::Coco2Ntsc => COCO_COLOR_BASIC_ROM_ID,
        }
    }

    const fn firmware_label(self) -> &'static str {
        match self {
            Self::Coco1Ntsc | Self::Coco2Ntsc => "Color BASIC ROM (8 KB)",
        }
    }
}

/// Color BASIC, the CoCo's 8 KB ROM at `$A000-$BFFF`.
pub const COCO_COLOR_BASIC_ROM_ID: &str = "coco-color-basic-rom";
/// Extended Color BASIC, the optional 8 KB ROM at `$8000-$9FFF`.
pub const COCO_EXTENDED_BASIC_ROM_ID: &str = "coco-extended-basic-rom";

/// A CoCo profile: tape and cartridge slots only.
///
/// The Disk BASIC controller (FD-500/502: a control latch at `$FF40`, a
/// WD1793 at `$FF48` and HALT-driven transfers) is not the DragonDOS
/// controller this runtime models, and PC-Dragon snapshots and DragonDOS
/// binaries are Dragon formats, so those slots are not offered.
fn coco_profile(model: Model) -> MachineProfile {
    MachineProfile {
        machine_id: match model {
            Model::Coco1Ntsc => MachineId::from("tandy-coco"),
            Model::Coco2Ntsc => MachineId::from("tandy-coco-2"),
        },
        profile_id: ProfileId::from(model.profile_id()),
        display_name: model.display_name().into(),
        family: Family::TandyCoco,
        region: Region::Ntsc,
        release_year: match model {
            Model::Coco2Ntsc => 1983,
            _ => 1980,
        },
        summary: match model {
            Model::Coco2Ntsc => "Tandy Color Computer 2 (NTSC) — the Dragon's MC6809E, SAM, MC6847 and two PIAs on Tandy's 64 KiB board: Color BASIC with Extended Color BASIC if fitted, the CoCo keyboard wiring, the 262-line NTSC frame, cassette and ROM cartridges.",
            _ => "Tandy Color Computer (NTSC) — the Dragon's chips on Tandy's original board with 16 or 32 KiB: Color BASIC with Extended Color BASIC if fitted, the CoCo keyboard wiring, the 262-line NTSC frame, cassette and ROM cartridges.",
        }
        .into(),
        clock: ClockDesc::new("cpu-cycle", ClockRate::from_hz(894_886)),
        firmware: vec![
            FirmwareRequirement::new(COCO_COLOR_BASIC_ROM_ID, model.firmware_label(), false),
            FirmwareRequirement::new(
                COCO_EXTENDED_BASIC_ROM_ID,
                "Extended Color BASIC ROM (8 KB) — optional",
                true,
            ),
        ],
        media_slots: vec![
            MediaSlot::new(
                "tape-1",
                "Cassette",
                MediaKind::Tape,
                false,
                WritebackPolicy::InMemoryOnly,
            ),
            MediaSlot::new(
                "cartridge-1",
                "Program Pak",
                MediaKind::Cartridge,
                false,
                WritebackPolicy::InMemoryOnly,
            ),
        ],
        capabilities: CapabilitySet::with_all([
            known_capability(emu198x_shell::capability::ids::AUDIO_OUTPUT),
            known_capability("variant-switch"),
            known_capability("cassette-media"),
            known_capability("cartridge-media"),
            known_capability("joystick-input"),
            known_capability("keyboard-matrix"),
            known_capability("scripted-input"),
            known_capability("video-framebuffer"),
        ]),
    }
}

/// Returns the Tandy CoCo catalogue.
#[must_use]
pub fn profiles() -> Vec<MachineProfile> {
    Model::ALL.into_iter().map(profile_for).collect()
}

/// Returns one Tandy CoCo profile.
#[must_use]
pub fn profile_for(model: Model) -> MachineProfile {
    coco_profile(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_unique_profile_ids() {
        let profiles = profiles();
        let mut ids: Vec<&str> = profiles
            .iter()
            .map(|profile| profile.profile_id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), profiles.len());
    }

    #[test]
    fn coco_profiles_are_ntsc_with_color_basic_and_optional_extended_basic() {
        for model in [Model::Coco1Ntsc, Model::Coco2Ntsc] {
            let profile = profile_for(model);
            assert_eq!(
                profile.machine_id.as_str(),
                if model == Model::Coco1Ntsc {
                    "tandy-coco"
                } else {
                    "tandy-coco-2"
                }
            );
            assert_eq!(profile.family, Family::TandyCoco);
            assert_eq!(profile.region, Region::Ntsc);
            assert_eq!(profile.firmware.len(), 2);
            assert_eq!(profile.firmware[0].id.as_ref(), COCO_COLOR_BASIC_ROM_ID);
            assert!(!profile.firmware[0].optional);
            assert_eq!(profile.firmware[1].id.as_ref(), COCO_EXTENDED_BASIC_ROM_ID);
            assert!(profile.firmware[1].optional);
            assert_eq!(profile.media_slots.len(), 2);
            assert_eq!(
                model.frame_ticks(),
                emu198x_common_tandy_coco::NTSC_FRAME_CYCLES
            );
            assert_eq!(model.native_frame_ticks(), 894_886 / 60);
            assert_eq!(Model::from_variant_id(model.variant_id()), Some(model));
            assert_eq!(Model::from_variant_id(model.profile_id()), Some(model));
        }
    }

    #[test]
    fn model_wire_values_match_the_saves_the_dragon_runtime_wrote() {
        // Saves are positional postcard, so the variant index is the save
        // format. The Dragon 32 and 64 held 0 and 1.
        assert_eq!(
            postcard::to_allocvec(&Model::Coco1Ntsc).expect("encodes"),
            [2]
        );
        assert_eq!(
            postcard::to_allocvec(&Model::Coco2Ntsc).expect("encodes"),
            [3]
        );
        assert_eq!(
            postcard::from_bytes::<Model>(&[2]).expect("decodes"),
            Model::Coco1Ntsc
        );
        assert_eq!(
            postcard::from_bytes::<Model>(&[3]).expect("decodes"),
            Model::Coco2Ntsc
        );
        assert!(postcard::from_bytes::<Model>(&[0]).is_err());
        assert!(postcard::from_bytes::<Model>(&[1]).is_err());
        assert!(postcard::from_bytes::<Model>(&[4]).is_err());
    }
}
