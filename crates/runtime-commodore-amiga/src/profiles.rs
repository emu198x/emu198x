//! Commodore Amiga family profile catalogue.

use common_commodore_amiga_ocs::RamConfig;
use emu198x_commodore_agnus_ocs::{
    NTSC_CCKS_PER_LINE_LONG, NTSC_CCKS_PER_LINE_SHORT, NTSC_LINES_PER_FRAME, PAL_CCKS_PER_LINE,
    PAL_LINES_PER_FRAME,
};
use emu198x_shell::{
    CapabilitySet, ClockDesc, ClockRate, Family, FirmwareRequirement, FirmwareSource, MachineId,
    MachineProfile, MediaKind, MediaSlot, ProfileId, Region, WritebackPolicy, known_capability,
};
use gvp_a530::{A530Config, A530RamSize};
use motorola_68000::CpuModel;

use crate::amiga_model::{Accelerator, AmigaConfig, CpuConfig, CpuKind};

/// Supported Amiga models in the fresh workspace bootstrap.
///
/// Each variant bundles a named RAM layout and a video region. The
/// PAL group covers the common A500 configurations users actually
/// shipped in Europe (313-line non-interlaced fields at 49.92 Hz). The
/// NTSC group covers the same configurations as sold in North America
/// (263-line fields at 59.83 Hz, with the short/long line alternation
/// modelled in the chip layer per HRM p. 785). See
/// `decisions/amiga-long-fields.md`. Custom layouts outside these presets are
/// available through the runtime variant's `with_ram_config` constructor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Model {
    /// A1000 OCS PAL (shipping config, 1985): 256 KiB chip RAM,
    /// 64 KiB bootstrap ROM, and writable WOM for Kickstart loaded
    /// from floppy.
    A1000OcsPal,
    /// A1000 OCS NTSC (US shipping config, 1985): same RAM/bootstrap
    /// layout as the PAL A1000; differs only in Agnus region.
    A1000OcsNtsc,
    /// Stock A500 OCS PAL: 512 KiB chip RAM only.
    A500OcsPal,
    /// Stock A500 OCS NTSC.
    A500OcsNtsc,
    /// A500 + A501 trapdoor: 512 KiB chip + 512 KiB slow RAM (PAL).
    A500OcsPalA501,
    /// A500 + A501 trapdoor (NTSC).
    A500OcsNtscA501,
    /// A500+ (Plus) layout: 1 MiB chip RAM, no trapdoor (PAL).
    /// **ECS chipset** — A500+ shipped with ECS Agnus 8375 and ECS
    /// (Super) Denise 8373, plus Kickstart 2.04. Backed by
    /// the fixed A500+ owner over shared ECS wiring.
    A500PlusEcsPal,
    /// A500+ (Plus) layout (NTSC). ECS chipset; Kickstart 2.04.
    A500PlusEcsNtsc,
    /// Maxed A500: 1 MiB chip + 512 KiB slow + 8 MiB Zorro-II fast (PAL).
    A500OcsPalMaxed,
    /// Maxed A500 (NTSC).
    A500OcsNtscMaxed,
    /// A1200 AGA PAL: 2 MiB chip RAM, 68EC020 CPU, Alice + Lisa
    /// chipset, Gayle IDE, Kickstart 3.0 / 3.1. Backed by
    /// `AmigaA1200`.
    A1200AgaPal,
    /// A1200 AGA NTSC.
    A1200AgaNtsc,
    /// A600 ECS PAL: 1 MiB chip RAM, 68000 CPU, ECS Agnus 8375 + ECS
    /// Denise 8373, Gayle (IDE + PCMCIA decode), Kickstart 2.05.
    /// Backed by `AmigaEcs` — the chip stack is identical to the
    /// A500+ (same Agnus + Denise + Paula); A600 distinctive
    /// features (Gayle-driven IDE, PCMCIA slot, smaller form
    /// factor) layer over the same ECS substrate.
    A600EcsPal,
    /// A600 ECS NTSC.
    A600EcsNtsc,
    /// A2000 mixed PAL: ECS Fat Agnus 8372A jumpered for 1 MiB chip
    /// RAM, OCS Denise, 68000 CPU, Zorro-II slots and Kickstart 1.3 /
    /// 2.04. The fixed A2000CR rev-6 owner retains the
    /// OCS Denise shape. German A2000A (8367 PAL / 8361 NTSC) and PCB 312720-01
    /// (8371 PAL / 8370 NTSC), both with 512 KiB chip RAM, do not yet have
    /// distinct runtime catalogue entries.
    A2000OcsPal,
    /// A2000 OCS NTSC.
    A2000OcsNtsc,
    /// A500 OCS PAL validation configuration with a 40 MHz GVP A530,
    /// 1 MiB accelerator-local RAM, cache disabled, and SCSI autoboot
    /// disabled.
    A500OcsPalGvpA530,
    /// NTSC counterpart of the A500 + GVP A530 validation
    /// configuration.
    A500OcsNtscGvpA530,
}

/// Native PAL frame length in machine ticks (master/4 = 2 per CCK): one
/// long field, 313 lines × 227 CCKs × 2 = 142,102.
///
/// LOF selects the long field with or without interlace and is set from
/// reset, so a non-interlaced display repeats this field (49.92 Hz). See
/// `decisions/amiga-long-fields.md`.
pub const A500_PAL_FRAME_TICKS: u64 =
    (PAL_LINES_PER_FRAME as u64 + 1) * PAL_CCKS_PER_LINE as u64 * 2;

/// PAL Agnus colour-clock rate in Hz. PAL master clock = 28.37516
/// MHz; CCK = master / 8.
pub const A500_PAL_CCK_HZ: u64 = 28_375_160 / 8;

/// Native NTSC frame length in machine ticks (master/4 = 2 per CCK),
/// averaged over two long fields: 263 lines × 455 = 119,665.
///
/// Lines alternate 227 and 228 CCKs (HRM p. 785), so a line averages
/// 455 ticks. The 263-line field has an odd line count, so it is 59,832
/// or 59,833 CCKs (119,664 or 119,666 ticks) as its first line is short
/// or long, and consecutive fields alternate. The shell paces a runtime
/// with one budget, so this is the pair average, exact over every two
/// fields (59.83 Hz).
pub const A500_NTSC_FRAME_TICKS: u64 = (NTSC_LINES_PER_FRAME as u64 + 1)
    * (NTSC_CCKS_PER_LINE_SHORT as u64 + NTSC_CCKS_PER_LINE_LONG as u64);

/// NTSC Agnus colour-clock rate in Hz. NTSC master clock = 28.63636
/// MHz (4 × the colour subcarrier 3.579545 MHz); CCK = master / 8.
pub const A500_NTSC_CCK_HZ: u64 = 28_636_360 / 8;

impl Model {
    /// Stable machine-local model identifier.
    #[must_use]
    pub const fn model_id(self) -> &'static str {
        match self {
            Self::A1000OcsPal => "commodore-amiga-a1000-ocs-pal",
            Self::A1000OcsNtsc => "commodore-amiga-a1000-ocs-ntsc",
            Self::A500OcsPal => "commodore-amiga-a500-ocs-pal",
            Self::A500OcsNtsc => "commodore-amiga-a500-ocs-ntsc",
            Self::A500OcsPalA501 => "commodore-amiga-a500-ocs-pal-a501",
            Self::A500OcsNtscA501 => "commodore-amiga-a500-ocs-ntsc-a501",
            Self::A500PlusEcsPal => "commodore-amiga-a500-plus-ecs-pal",
            Self::A500PlusEcsNtsc => "commodore-amiga-a500-plus-ecs-ntsc",
            Self::A500OcsPalMaxed => "commodore-amiga-a500-ocs-pal-maxed",
            Self::A500OcsNtscMaxed => "commodore-amiga-a500-ocs-ntsc-maxed",
            Self::A1200AgaPal => "commodore-amiga-a1200-aga-pal",
            Self::A1200AgaNtsc => "commodore-amiga-a1200-aga-ntsc",
            Self::A600EcsPal => "commodore-amiga-a600-ecs-pal",
            Self::A600EcsNtsc => "commodore-amiga-a600-ecs-ntsc",
            Self::A2000OcsPal => "commodore-amiga-a2000-ocs-pal",
            Self::A2000OcsNtsc => "commodore-amiga-a2000-ocs-ntsc",
            Self::A500OcsPalGvpA530 => "commodore-amiga-a500-ocs-pal-gvp-a530-40mhz-1m",
            Self::A500OcsNtscGvpA530 => "commodore-amiga-a500-ocs-ntsc-gvp-a530-40mhz-1m",
        }
    }

    /// Stable profile identifier.
    #[must_use]
    pub const fn profile_id(self) -> &'static str {
        self.model_id()
    }

    /// Every selectable preset, grouped by base model and configuration.
    /// The historical unsuffixed ids keep their PAL meaning; NTSC presets
    /// have a distinct `-ntsc` suffix.
    pub const VARIANTS: [Self; 18] = [
        Self::A1000OcsPal,
        Self::A1000OcsNtsc,
        Self::A500OcsPal,
        Self::A500OcsNtsc,
        Self::A500OcsPalA501,
        Self::A500OcsNtscA501,
        Self::A500OcsPalMaxed,
        Self::A500OcsNtscMaxed,
        Self::A500OcsPalGvpA530,
        Self::A500OcsNtscGvpA530,
        Self::A500PlusEcsPal,
        Self::A500PlusEcsNtsc,
        Self::A600EcsPal,
        Self::A600EcsNtsc,
        Self::A1200AgaPal,
        Self::A1200AgaNtsc,
        Self::A2000OcsPal,
        Self::A2000OcsNtsc,
    ];

    /// Every selectable preset id, in [`Self::VARIANTS`] order.
    pub const VARIANT_IDS: [&'static str; 18] = [
        "a1000",
        "a1000-ntsc",
        "a500",
        "a500-ntsc",
        "a500-a501",
        "a500-a501-ntsc",
        "a500-maxed",
        "a500-maxed-ntsc",
        "a500-gvp-a530",
        "a500-gvp-a530-ntsc",
        "a500-plus",
        "a500-plus-ntsc",
        "a600",
        "a600-ntsc",
        "a1200",
        "a1200-ntsc",
        "a2000",
        "a2000-ntsc",
    ];

    /// Stable id shared by the launcher, scripts, MCP and the native menu.
    #[must_use]
    pub const fn variant_id(self) -> &'static str {
        match self {
            Self::A1000OcsPal => "a1000",
            Self::A1000OcsNtsc => "a1000-ntsc",
            Self::A500OcsPal => "a500",
            Self::A500OcsNtsc => "a500-ntsc",
            Self::A500OcsPalA501 => "a500-a501",
            Self::A500OcsNtscA501 => "a500-a501-ntsc",
            Self::A500OcsPalMaxed => "a500-maxed",
            Self::A500OcsNtscMaxed => "a500-maxed-ntsc",
            Self::A500OcsPalGvpA530 => "a500-gvp-a530",
            Self::A500OcsNtscGvpA530 => "a500-gvp-a530-ntsc",
            Self::A500PlusEcsPal => "a500-plus",
            Self::A500PlusEcsNtsc => "a500-plus-ntsc",
            Self::A600EcsPal => "a600",
            Self::A600EcsNtsc => "a600-ntsc",
            Self::A1200AgaPal => "a1200",
            Self::A1200AgaNtsc => "a1200-ntsc",
            Self::A2000OcsPal => "a2000",
            Self::A2000OcsNtsc => "a2000-ntsc",
        }
    }

    /// Base machine name, independent of region and fitted expansions.
    #[must_use]
    pub const fn base_model_label(self) -> &'static str {
        match self {
            Self::A1000OcsPal | Self::A1000OcsNtsc => "Amiga 1000",
            Self::A500PlusEcsPal | Self::A500PlusEcsNtsc => "Amiga 500+",
            Self::A600EcsPal | Self::A600EcsNtsc => "Amiga 600",
            Self::A1200AgaPal | Self::A1200AgaNtsc => "Amiga 1200",
            Self::A2000OcsPal | Self::A2000OcsNtsc => "Amiga 2000",
            Self::A500OcsPal
            | Self::A500OcsNtsc
            | Self::A500OcsPalA501
            | Self::A500OcsNtscA501
            | Self::A500OcsPalMaxed
            | Self::A500OcsNtscMaxed
            | Self::A500OcsPalGvpA530
            | Self::A500OcsNtscGvpA530 => "Amiga 500",
        }
    }

    /// Hardware configuration within the base model, independent of region.
    #[must_use]
    pub const fn configuration_label(self) -> &'static str {
        match self {
            Self::A500OcsPalA501 | Self::A500OcsNtscA501 => "A501 RAM expansion",
            Self::A500OcsPalMaxed | Self::A500OcsNtscMaxed => {
                "Expanded RAM (1 MiB chip, 512 KiB slow, 8 MiB fast)"
            }
            Self::A500OcsPalGvpA530 | Self::A500OcsNtscGvpA530 => {
                "GVP A530 (40 MHz, 1 MiB; research)"
            }
            Self::A2000OcsPal | Self::A2000OcsNtsc => "8372A Agnus, 1 MiB chip RAM",
            _ => "Standard configuration",
        }
    }

    /// Region and configuration shown inside the base model's menu group.
    #[must_use]
    pub fn menu_label(self) -> String {
        let region = if self.is_ntsc() { "NTSC" } else { "PAL" };
        format!("{region}: {}", self.configuration_label())
    }

    /// Initial frame budget in machine ticks, from the existing board timing.
    /// A live runtime remains authoritative after construction or a switch.
    #[must_use]
    pub const fn frame_ticks(self) -> u64 {
        if self.is_ntsc() {
            A500_NTSC_FRAME_TICKS
        } else {
            A500_PAL_FRAME_TICKS
        }
    }

    /// The model a variant id names.
    #[must_use]
    pub fn from_variant_id(id: &str) -> Option<Self> {
        match id {
            "commodore-amiga-a1000-pal" => return Some(Self::A1000OcsPal),
            "commodore-amiga-a1000-ntsc" => return Some(Self::A1000OcsNtsc),
            "commodore-amiga-a500-rev5-pal" => return Some(Self::A500OcsPal),
            "commodore-amiga-a500-rev5-ntsc" => return Some(Self::A500OcsNtsc),
            "commodore-amiga-a500-rev6a-pal" => return Some(Self::A500OcsPalMaxed),
            "commodore-amiga-a500-rev6a-ntsc" => return Some(Self::A500OcsNtscMaxed),
            "commodore-amiga-a2000cr-rev6-pal" => return Some(Self::A2000OcsPal),
            "commodore-amiga-a2000cr-rev6-ntsc" => return Some(Self::A2000OcsNtsc),

            "commodore-amiga-a500-plus-pal" => return Some(Self::A500PlusEcsPal),
            "commodore-amiga-a500-plus-ntsc" => return Some(Self::A500PlusEcsNtsc),
            "commodore-amiga-a600-pal" => return Some(Self::A600EcsPal),
            "commodore-amiga-a600-ntsc" => return Some(Self::A600EcsNtsc),
            "commodore-amiga-a1200-pal" => return Some(Self::A1200AgaPal),
            "commodore-amiga-a1200-ntsc" => return Some(Self::A1200AgaNtsc),
            _ => {}
        }
        Self::VARIANTS
            .into_iter()
            .find(|model| model.variant_id() == id)
    }

    /// The ROM this model boots and the Kickstart file names to look for
    /// in the family's ROM directory, first hit wins. The A1000 boots a
    /// small bootstrap ROM and pulls Kickstart from disk; every later
    /// model carries a resident Kickstart, whose shipping version differs
    /// by chip stack.
    #[must_use]
    pub fn firmware_sources(self) -> Vec<FirmwareSource> {
        let (id, candidates): (&'static str, &'static [&'static str]) = if self.is_a1000() {
            (
                "commodore-amiga-a1000-bootstrap-rom",
                &[
                    "a1000-bootstrap.rom",
                    "a1000_bootstrap.rom",
                    "bootstrap.rom",
                ],
            )
        } else if self.is_aga() {
            (
                "commodore-amiga-kickstart-rom",
                &[
                    "kick31a1200.rom",
                    "kick30a1200.rom",
                    "kick31.rom",
                    "kick30.rom",
                    "kickstart.rom",
                    "kick.rom",
                ],
            )
        } else if matches!(self, Self::A600EcsPal | Self::A600EcsNtsc) {
            // The A600 shipped with 2.05. The A500+'s 2.04 knows nothing of
            // its card slot, so every later version comes first.
            (
                "commodore-amiga-kickstart-rom",
                &[
                    "kick205.rom",
                    "kick31a600.rom",
                    "kick31.rom",
                    "kick21.rom",
                    "kick204.rom",
                    "kickstart.rom",
                    "kick.rom",
                ],
            )
        } else if self.is_ecs() {
            (
                "commodore-amiga-kickstart-rom",
                &[
                    "kick204.rom",
                    "kick205.rom",
                    "kick21.rom",
                    "kick31.rom",
                    "kick31a600.rom",
                    "kickstart.rom",
                    "kick.rom",
                ],
            )
        } else {
            (
                "commodore-amiga-kickstart-rom",
                &[
                    "kick13.rom",
                    "kick12.rom",
                    "kick31.rom",
                    "kickstart.rom",
                    "kick.rom",
                ],
            )
        };
        vec![FirmwareSource::required(id, candidates)]
    }

    /// User-facing display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::A1000OcsPal => "Commodore Amiga 1000 (OCS PAL)",
            Self::A1000OcsNtsc => "Commodore Amiga 1000 (OCS NTSC)",
            Self::A500OcsPal => "Commodore Amiga 500 (OCS PAL)",
            Self::A500OcsNtsc => "Commodore Amiga 500 (OCS NTSC)",
            Self::A500OcsPalA501 => "Commodore Amiga 500 + A501 trapdoor (OCS PAL)",
            Self::A500OcsNtscA501 => "Commodore Amiga 500 + A501 trapdoor (OCS NTSC)",
            Self::A500PlusEcsPal => "Commodore Amiga 500+ (ECS PAL)",
            Self::A500PlusEcsNtsc => "Commodore Amiga 500+ (ECS NTSC)",
            Self::A500OcsPalMaxed => "Commodore Amiga 500 maxed (OCS PAL, 1M+512K+8M)",
            Self::A500OcsNtscMaxed => "Commodore Amiga 500 maxed (OCS NTSC, 1M+512K+8M)",
            Self::A1200AgaPal => "Commodore Amiga 1200 (AGA PAL)",
            Self::A1200AgaNtsc => "Commodore Amiga 1200 (AGA NTSC)",
            Self::A600EcsPal => "Commodore Amiga 600 (ECS PAL)",
            Self::A600EcsNtsc => "Commodore Amiga 600 (ECS NTSC)",
            Self::A2000OcsPal => "Commodore Amiga 2000 (OCS PAL, Fat Agnus 8372A)",
            Self::A2000OcsNtsc => "Commodore Amiga 2000 (OCS NTSC, Fat Agnus 8372A)",
            Self::A500OcsPalGvpA530 => "Commodore Amiga 500 + GVP A530 (OCS PAL, 40 MHz, 1 MiB)",
            Self::A500OcsNtscGvpA530 => "Commodore Amiga 500 + GVP A530 (OCS NTSC, 40 MHz, 1 MiB)",
        }
    }

    /// RAM layout for this model. Use the runtime variant's
    /// `with_ram_config` constructor for a layout outside the preset set.
    /// The PAL/NTSC pairs
    /// share a layout — only Agnus differs.
    #[must_use]
    pub const fn ram_config(self) -> RamConfig {
        match self {
            Self::A1000OcsPal | Self::A1000OcsNtsc => RamConfig {
                chip_kb: 256,
                slow_kb: 0,
                fast_kb: 0,
            },
            Self::A500OcsPal
            | Self::A500OcsNtsc
            | Self::A500OcsPalGvpA530
            | Self::A500OcsNtscGvpA530 => RamConfig::bare(),
            Self::A500OcsPalA501 | Self::A500OcsNtscA501 => RamConfig::a501_trapdoor(),
            Self::A500PlusEcsPal | Self::A500PlusEcsNtsc => RamConfig::a500_plus(),
            Self::A500OcsPalMaxed | Self::A500OcsNtscMaxed => RamConfig::a500_maxed(),
            // Stock A1200: AGA ceiling (2 MiB) of chip RAM, no slow,
            // no fast. Trapdoor accelerators + fast RAM expansions
            // are accelerator config, not stock.
            Self::A1200AgaPal | Self::A1200AgaNtsc => RamConfig {
                chip_kb: (crate::amiga_model::ECS_AGA_CHIP_RAM_BYTES / crate::amiga_model::KIB)
                    as u32,
                slow_kb: 0,
                fast_kb: 0,
            },
            // Stock A600: 1 MiB chip RAM (ECS Agnus 8375 ceiling
            // for stock; expansion to 2 MiB via the A604 trapdoor
            // is reachable through with_ram_config). No slow, no
            // fast Zorro — A600 has no Zorro slots.
            Self::A600EcsPal | Self::A600EcsNtsc => RamConfig::a500_plus(),
            // Canonical A2000CR rev-6 profile: Fat Agnus 8372A, factory
            // jumpered for 1 MiB chip RAM (service update 25/3-2.1).
            // No slow trapdoor is present; additional RAM is normally
            // provided by a Zorro-II board.
            Self::A2000OcsPal | Self::A2000OcsNtsc => RamConfig::a500_plus(),
        }
    }

    /// Whether this model uses the A1000 bootstrap-ROM boot path
    /// (64 KiB bootstrap into WOM) or the standard Kickstart boot
    /// path (256 / 512 KiB Kickstart). True for both A1000 PAL and
    /// A1000 NTSC.
    #[must_use]
    pub const fn is_a1000(self) -> bool {
        matches!(self, Self::A1000OcsPal | Self::A1000OcsNtsc)
    }

    /// Whether this OCS-shaped profile installs Fat Agnus 8372A.
    ///
    /// This is a silicon-revision choice, not a deduction from the
    /// configured RAM size: a 512 KiB-populated board can contain an
    /// 8372A, while no RAM expansion can turn an early Agnus into one.
    #[must_use]
    pub const fn uses_fat_agnus_8372a(self) -> bool {
        matches!(
            self,
            Self::A500OcsPalMaxed | Self::A500OcsNtscMaxed | Self::A2000OcsPal | Self::A2000OcsNtsc
        )
    }

    /// Whether this motherboard contains the Gayle IDE and PCMCIA controller.
    #[must_use]
    pub const fn uses_gayle(self) -> bool {
        matches!(
            self,
            Self::A600EcsPal | Self::A600EcsNtsc | Self::A1200AgaPal | Self::A1200AgaNtsc
        )
    }

    /// Whether this model is NTSC. Drives the Agnus region selection
    /// and the runtime frame-tick / CCK-rate constants.
    #[must_use]
    pub const fn is_ntsc(self) -> bool {
        matches!(
            self,
            Self::A1000OcsNtsc
                | Self::A500OcsNtsc
                | Self::A500OcsNtscA501
                | Self::A500PlusEcsNtsc
                | Self::A500OcsNtscMaxed
                | Self::A1200AgaNtsc
                | Self::A600EcsNtsc
                | Self::A2000OcsNtsc
                | Self::A500OcsNtscGvpA530
        )
    }

    /// Whether this model uses the AGA chip stack (`AmigaA1200`).
    /// Drives the third dispatch arm in `AmigaRuntimeKind::new`.
    #[must_use]
    pub const fn is_aga(self) -> bool {
        matches!(self, Self::A1200AgaPal | Self::A1200AgaNtsc)
    }

    /// Whether this model uses the ECS chip stack (`AmigaEcs`).
    /// Drives the dispatch in `AmigaRuntimeKind::new`. A500+ and
    /// A600 share the ECS chipset (Agnus 8375 + Denise 8373);
    /// A3000 joins once Cpu68030 wiring in `AmigaEcs` lands.
    #[must_use]
    pub const fn is_ecs(self) -> bool {
        matches!(
            self,
            Self::A500PlusEcsPal | Self::A500PlusEcsNtsc | Self::A600EcsPal | Self::A600EcsNtsc
        )
    }

    /// Chipset family for this model. Per
    /// [`amiga-machine-catalogue.md`], chipset is the only axis the
    /// kind enum discriminates on; everything else (CPU, memory
    /// layout, region, Kickstart) is configuration.
    ///
    /// [`amiga-machine-catalogue.md`]: ../../../decisions/amiga-machine-catalogue.md
    #[must_use]
    pub const fn chipset(self) -> crate::amiga_model::ChipsetKind {
        use crate::amiga_model::ChipsetKind;
        match self {
            Self::A1000OcsPal
            | Self::A1000OcsNtsc
            | Self::A500OcsPal
            | Self::A500OcsNtsc
            | Self::A500OcsPalA501
            | Self::A500OcsNtscA501
            | Self::A500OcsPalMaxed
            | Self::A500OcsNtscMaxed
            | Self::A2000OcsPal
            | Self::A2000OcsNtsc
            | Self::A500OcsPalGvpA530
            | Self::A500OcsNtscGvpA530 => ChipsetKind::Ocs,
            Self::A500PlusEcsPal | Self::A500PlusEcsNtsc | Self::A600EcsPal | Self::A600EcsNtsc => {
                ChipsetKind::Ecs
            }
            Self::A1200AgaPal | Self::A1200AgaNtsc => ChipsetKind::Aga,
        }
    }

    /// Active CPU type for this model configuration.
    ///
    /// [`amiga-machine-catalogue.md`]: ../../../decisions/amiga-machine-catalogue.md
    #[must_use]
    pub const fn cpu(self) -> crate::amiga_model::CpuKind {
        use crate::amiga_model::CpuKind;
        match self {
            Self::A1000OcsPal
            | Self::A1000OcsNtsc
            | Self::A500OcsPal
            | Self::A500OcsNtsc
            | Self::A500OcsPalA501
            | Self::A500OcsNtscA501
            | Self::A500OcsPalMaxed
            | Self::A500OcsNtscMaxed
            | Self::A500PlusEcsPal
            | Self::A500PlusEcsNtsc
            | Self::A600EcsPal
            | Self::A600EcsNtsc
            | Self::A2000OcsPal
            | Self::A2000OcsNtsc => CpuKind::M68000,
            Self::A1200AgaPal | Self::A1200AgaNtsc => CpuKind::M68EC020,
            Self::A500OcsPalGvpA530 | Self::A500OcsNtscGvpA530 => CpuKind::M68EC030,
        }
    }

    /// Canonical immutable construction configuration.
    #[must_use]
    pub const fn config(self) -> AmigaConfig {
        let system_tick_hz = if self.is_ntsc() {
            A500_NTSC_CCK_HZ * 2
        } else {
            A500_PAL_CCK_HZ * 2
        };
        let cpu_clock_hz = match self.cpu() {
            CpuKind::M68000 | CpuKind::M68010 => system_tick_hz,
            CpuKind::M68EC020 => system_tick_hz * 2,
            CpuKind::M68020 => system_tick_hz,
            CpuKind::M68EC030 => 40_000_000,
            CpuKind::M68030 | CpuKind::M68040 | CpuKind::Ac68080 => system_tick_hz,
        };
        let cpu_model = match self {
            Self::A1000OcsPal
            | Self::A1000OcsNtsc
            | Self::A500OcsPal
            | Self::A500OcsNtsc
            | Self::A500OcsPalA501
            | Self::A500OcsNtscA501
            | Self::A500OcsPalMaxed
            | Self::A500OcsNtscMaxed
            | Self::A500PlusEcsPal
            | Self::A500PlusEcsNtsc
            | Self::A600EcsPal
            | Self::A600EcsNtsc
            | Self::A2000OcsPal
            | Self::A2000OcsNtsc => CpuModel::M68000,
            Self::A1200AgaPal | Self::A1200AgaNtsc => CpuModel::M68EC020,
            Self::A500OcsPalGvpA530 | Self::A500OcsNtscGvpA530 => CpuModel::M68EC030,
        };
        let accelerator = match self {
            Self::A500OcsPalGvpA530 | Self::A500OcsNtscGvpA530 => Some(Accelerator::GvpA530(
                A530Config::new(A530RamSize::Mib1, 0)
                    .with_cache_enabled(false)
                    .with_autoboot_enabled(false),
            )),
            _ => None,
        };
        AmigaConfig::new(
            self,
            self.ram_config(),
            CpuConfig::new(cpu_model, cpu_clock_hz),
            accelerator,
        )
    }
}

/// Returns the initial Amiga family catalogue.
#[must_use]
pub fn profiles() -> Vec<MachineProfile> {
    vec![
        profile_for(Model::A1000OcsPal),
        profile_for(Model::A1000OcsNtsc),
        profile_for(Model::A500OcsPal),
        profile_for(Model::A500OcsNtsc),
        profile_for(Model::A500OcsPalA501),
        profile_for(Model::A500OcsNtscA501),
        profile_for(Model::A500PlusEcsPal),
        profile_for(Model::A500PlusEcsNtsc),
        profile_for(Model::A500OcsPalMaxed),
        profile_for(Model::A500OcsNtscMaxed),
        profile_for(Model::A1200AgaPal),
        profile_for(Model::A1200AgaNtsc),
        profile_for(Model::A600EcsPal),
        profile_for(Model::A600EcsNtsc),
        profile_for(Model::A2000OcsPal),
        profile_for(Model::A2000OcsNtsc),
        profile_for(Model::A500OcsPalGvpA530),
        profile_for(Model::A500OcsNtscGvpA530),
    ]
}

/// Returns the profile metadata for one Amiga model.
///
/// PAL and NTSC variants of the same hardware share firmware, media
/// slots, capabilities, and family — they differ in `region`,
/// `clock`, and the descriptive strings. The advertised `clock` is the
/// emulator's *system-tick* rate — two ticks per Agnus colour clock, so
/// 7.159090 MHz on NTSC and 7.093790 MHz on PAL (the stock 68000 clock).
/// It is deliberately the tick rate, not the 3.5 MHz colour clock: the
/// session derives the recording frame rate as `clock.rate /
/// native_frame_ticks`, and `native_frame_ticks` is counted in ticks
/// (`A500_PAL_FRAME_TICKS` is the field's CCKs × 2). Advertising the colour clock here
/// would halve the computed fps (25 instead of 50) and, via the
/// `-shortest` audio mux, truncate recordings to half their frames — the
/// double-buffer "freeze" of issue #470. Every other core follows the same
/// convention (Spectrum advertises its 14 MHz master cycle, not the 3.5 MHz
/// CPU clock).
#[must_use]
pub fn profile_for(model: Model) -> MachineProfile {
    let release_year = match model {
        Model::A1000OcsPal | Model::A1000OcsNtsc => 1985,
        Model::A500OcsPal
        | Model::A500OcsNtsc
        | Model::A500OcsPalA501
        | Model::A500OcsNtscA501
        | Model::A500OcsPalMaxed
        | Model::A500OcsNtscMaxed => 1987,
        Model::A500PlusEcsPal | Model::A500PlusEcsNtsc => 1991,
        Model::A1200AgaPal
        | Model::A1200AgaNtsc
        | Model::A500OcsPalGvpA530
        | Model::A500OcsNtscGvpA530 => 1992,
        Model::A600EcsPal | Model::A600EcsNtsc => 1992,
        // A2000A shipped 1987 alongside the A500; A2000B (Fat Agnus
        // Rev 6.x) is 1989+. We catalogue the Rev B variant here, so
        // 1989 is the closer release year.
        Model::A2000OcsPal | Model::A2000OcsNtsc => 1989,
    };
    let (firmware_id, firmware_name) = if model.is_a1000() {
        (
            "commodore-amiga-a1000-bootstrap-rom",
            "Amiga 1000 bootstrap ROM",
        )
    } else {
        ("commodore-amiga-kickstart-rom", "Amiga Kickstart ROM")
    };
    let region = if model.is_ntsc() {
        Region::Ntsc
    } else {
        Region::Pal
    };
    let cck_hz = if model.is_ntsc() {
        A500_NTSC_CCK_HZ
    } else {
        A500_PAL_CCK_HZ
    };
    // System tick = two ticks per colour clock (see `TICKS_PER_CCK`); this
    // is the unit `native_frame_ticks` counts, so it is the rate the
    // recording-fps derivation needs. See the `profile_for` doc comment.
    let tick_hz = cck_hz.saturating_mul(2);
    let capabilities = CapabilitySet::with_all([
        known_capability(emu198x_shell::capability::ids::AUDIO_OUTPUT),
        known_capability(emu198x_shell::capability::ids::MEDIA_EXPORT),
        known_capability("keyboard-input"),
        known_capability("memory-watch"),
        known_capability("scripted-input"),
        known_capability("variant-switch"),
    ]);
    MachineProfile {
        machine_id: match model {
            Model::A500PlusEcsPal => MachineId::from("commodore-amiga-a500-plus-pal"),
            Model::A500PlusEcsNtsc => MachineId::from("commodore-amiga-a500-plus-ntsc"),
            Model::A600EcsPal => MachineId::from("commodore-amiga-a600-pal"),
            Model::A600EcsNtsc => MachineId::from("commodore-amiga-a600-ntsc"),
            Model::A1200AgaPal => MachineId::from("commodore-amiga-a1200-pal"),
            Model::A1200AgaNtsc => MachineId::from("commodore-amiga-a1200-ntsc"),
            Model::A1000OcsPal => MachineId::from("commodore-amiga-a1000-pal"),
            Model::A1000OcsNtsc => MachineId::from("commodore-amiga-a1000-ntsc"),
            Model::A500OcsPal | Model::A500OcsPalA501 | Model::A500OcsPalGvpA530 => MachineId::from("commodore-amiga-a500-rev5-pal"),
            Model::A500OcsNtsc | Model::A500OcsNtscA501 | Model::A500OcsNtscGvpA530 => MachineId::from("commodore-amiga-a500-rev5-ntsc"),
            Model::A500OcsPalMaxed => MachineId::from("commodore-amiga-a500-rev6a-pal"),
            Model::A500OcsNtscMaxed => MachineId::from("commodore-amiga-a500-rev6a-ntsc"),
            Model::A2000OcsPal => MachineId::from("commodore-amiga-a2000cr-rev6-pal"),
            Model::A2000OcsNtsc => MachineId::from("commodore-amiga-a2000cr-rev6-ntsc"),
        },
        profile_id: ProfileId::from(model.profile_id()),
        display_name: model.display_name().into(),
        family: Family::Amiga,
        region,
        release_year,
        summary: match model {
            Model::A1000OcsPal => "Amiga 1000 OCS PAL — bootstrap-ROM cold boot into writable WOM, 768x576 ARGB framebuffer, Paula-backed stereo runtime audio, DF0 ADF insertion, keyboard input. Kickstart-to-Workbench disk swaps are scriptable via headless media reloads.".into(),
            Model::A1000OcsNtsc => "Amiga 1000 OCS NTSC — bootstrap-ROM cold boot into writable WOM, 768x576 ARGB framebuffer, Paula-backed stereo runtime audio, DF0 ADF insertion, keyboard input. Boot path matches PAL A1000; Agnus runs on the NTSC clock with the short/long line alternation modelled in the chip layer.".into(),
            Model::A500OcsPal | Model::A500OcsPalA501 => "Amiga 500 rev 5 PAL — original Agnus and OCS Denise, 512 KiB chip RAM with an optional A501 trapdoor RAM/clock profile. Kickstart boot, native video/audio, DF0 media, input and snapshots are implemented; broader software coverage remains under validation.".into(),
            Model::A500OcsPalMaxed => "Amiga 500 rev 6a PAL — 8372A Fat Agnus with OCS Denise. This modified-RAM profile fits 1 MiB chip, 512 KiB slow and 8 MiB fast RAM; the factory board has 512 KiB chip RAM. Native output and exact save continuation are covered; this is not a factory 1 MiB A500.".into(),
            Model::A500OcsNtsc | Model::A500OcsNtscA501 => "Amiga 500 rev 5 NTSC — original Agnus and OCS Denise, 512 KiB chip RAM with an optional A501 trapdoor RAM/clock profile. The regional clock and short/long line alternation remain fixed to the NTSC board. Native output and exact save continuation are covered; broader software coverage remains under validation.".into(),
            Model::A500OcsNtscMaxed => "Amiga 500 rev 6a NTSC — 8372A Fat Agnus with OCS Denise. This modified-RAM profile fits 1 MiB chip, 512 KiB slow and 8 MiB fast RAM; the factory board has 512 KiB chip RAM. The NTSC board retains its regional clock and native output.".into(),
            Model::A500PlusEcsPal => "Amiga 500 Plus ECS PAL — 68000 + ECS Agnus 8375 / Denise 8373, 1 MiB chip RAM and Kickstart 2.04. The full ECS chip stack supplies programmable timing and enhanced display registers.".into(),
            Model::A500PlusEcsNtsc => "Amiga 500 Plus ECS NTSC — same ECS chip stack as the PAL profile, with NTSC beam timing.".into(),
            Model::A1200AgaPal => "Amiga 1200 AGA PAL — 68EC020 + Alice/Lisa chipset + Gayle, 2 MiB chip RAM, Kickstart 3.0/3.1, 1536x576 ARGB framebuffer, Paula-backed stereo runtime audio, DF0 ADF insertion, keyboard input. Workbench boot and six exact AGA Test Kit video cases are registered; broader software compatibility remains under active validation.".into(),
            Model::A1200AgaNtsc => "Amiga 1200 AGA NTSC — 68EC020 + Alice/Lisa chipset + Gayle, 2 MiB chip RAM. NTSC boot validation pending; PAL Agnus path is the active target.".into(),
            Model::A600EcsPal => "Amiga 600 ECS PAL — 68000 + ECS Agnus 8375 / Denise 8373 + Gayle (IDE + PCMCIA decode), 1 MiB chip RAM, Kickstart 2.05. Shares the ECS chip stack with the A500+; A600 form factor and Gayle-driven IDE distinguish it.".into(),
            Model::A600EcsNtsc => "Amiga 600 ECS NTSC — same chip stack as the A600 PAL, NTSC Agnus.".into(),
            Model::A2000OcsPal => "Amiga 2000 mixed PAL — 68000 + ECS Fat Agnus 8372A + OCS Denise + Paula, configured for 1 MiB chip RAM, Kickstart 1.3 / 2.04 and Zorro-II slots. The 8372A path covers identity, RAM ceiling, ten-bit sprite comparators, extended blits, DIWHIGH display-DMA gating and the currently modelled programmable timing registers; additional ECS Agnus behavior remains incomplete. The German A2000A (8367 PAL / 8361 NTSC) and PCB 312720-01 (8371 PAL / 8370 NTSC), both with 512 KiB chip RAM, do not yet have distinct runtime models; those board populations remain unqualified.".into(),
            Model::A2000OcsNtsc => "Amiga 2000 mixed NTSC — the same ECS Fat Agnus 8372A + OCS Denise stack as the PAL profile, with NTSC beam timing and the currently modelled 8372A extension registers; additional ECS Agnus behavior remains incomplete.".into(),
            Model::A500OcsPalGvpA530 => "Research validation profile: Amiga 500 OCS PAL with a 40 MHz MC68EC030 GVP A530 and 1 MiB accelerator-local RAM. Cache and SCSI autoboot are disabled so validation does not claim unimplemented behaviour.".into(),
            Model::A500OcsNtscGvpA530 => "Research validation profile: Amiga 500 OCS NTSC with a 40 MHz MC68EC030 GVP A530 and 1 MiB accelerator-local RAM. Cache and SCSI autoboot are disabled so validation does not claim unimplemented behaviour.".into(),
        },
        clock: ClockDesc::new("system-tick", ClockRate::from_hz(tick_hz)),
        firmware: vec![FirmwareRequirement::new(firmware_id, firmware_name, false)],
        // DF0 is the internal drive; DF1 to DF3 are fitted when a disk
        // goes into their slot.
        media_slots: crate::runtime::FLOPPY_SLOTS
            .iter()
            .zip(["DF0:", "DF1:", "DF2:", "DF3:"])
            .map(|(&id, name)| {
                MediaSlot::new(
                    id,
                    name,
                    MediaKind::Disk,
                    false,
                    WritebackPolicy::SidecarOnly,
                )
            })
            .collect(),
        capabilities,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_ids_are_unique() {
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
    fn gayle_is_a_motherboard_property_of_a600_and_a1200_profiles() {
        for model in [
            Model::A600EcsPal,
            Model::A600EcsNtsc,
            Model::A1200AgaPal,
            Model::A1200AgaNtsc,
        ] {
            assert!(model.uses_gayle(), "{model:?} should contain Gayle");
        }
        assert!(!Model::A500PlusEcsPal.uses_gayle());
        assert!(!Model::A500PlusEcsNtsc.uses_gayle());
    }

    #[test]
    fn amiga_profile_declares_kickstart_and_four_drives() {
        let profile = profile_for(Model::A500OcsPal);
        assert_eq!(profile.family, Family::Amiga);
        assert_eq!(profile.region, Region::Pal);
        assert_eq!(profile.firmware.len(), 1);
        assert_eq!(
            profile.firmware[0].id.as_ref(),
            "commodore-amiga-kickstart-rom"
        );
        let slots: Vec<_> = profile
            .media_slots
            .iter()
            .map(|slot| (slot.id.as_ref(), slot.display_name.as_ref(), slot.kind))
            .collect();
        assert_eq!(
            slots,
            [
                ("floppy-0", "DF0:", MediaKind::Disk),
                ("floppy-1", "DF1:", MediaKind::Disk),
                ("floppy-2", "DF2:", MediaKind::Disk),
                ("floppy-3", "DF3:", MediaKind::Disk),
            ]
        );
    }

    #[test]
    fn a1000_profile_declares_bootstrap_rom() {
        let profile = profile_for(Model::A1000OcsPal);
        assert_eq!(profile.firmware.len(), 1);
        assert_eq!(
            profile.firmware[0].id.as_ref(),
            "commodore-amiga-a1000-bootstrap-rom"
        );
        assert_eq!(profile.media_slots.len(), 4);
        assert_eq!(profile.media_slots[0].id.as_ref(), "floppy-0");
    }

    #[test]
    fn a530_profiles_keep_the_system_clock_regional() {
        let pal = profile_for(Model::A500OcsPalGvpA530);
        let ntsc = profile_for(Model::A500OcsNtscGvpA530);

        assert_eq!(pal.clock.rate.numerator_hz, A500_PAL_CCK_HZ * 2);
        assert_eq!(ntsc.clock.rate.numerator_hz, A500_NTSC_CCK_HZ * 2);
        assert_eq!(pal.region, Region::Pal);
        assert_eq!(ntsc.region, Region::Ntsc);
        assert_eq!(pal.profile_id.as_str(), Model::A500OcsPalGvpA530.model_id());
        assert_eq!(
            ntsc.profile_id.as_str(),
            Model::A500OcsNtscGvpA530.model_id()
        );
    }
}
