//! Commodore Amiga family metadata and runtime surface.

pub mod amiga_model;
mod audio_filter;
mod cpu_trace;
mod debug;
mod disk_image;
mod drive_sounds;
mod hard_disk;
mod input;
mod known_firmware;
mod live_access;
mod memory_options;
mod pointer;
mod printer;
mod profiles;
mod queries;
mod runtime;
mod snapshot;
mod typing;
mod variants;

pub use amiga_model::{
    Accelerator, AmigaConfig, ChipsetKind, CpuConfig, CpuKind, ECS_AGA_CHIP_RAM_BYTES,
    FAT_AGNUS_CHIP_RAM_BYTES, FATTER_AGNUS_CHIP_RAM_BYTES, KIB, MIB, OCS_AGNUS_CHIP_RAM_BYTES,
};
pub use audio_filter::{
    AmigaAudioFilterDiagnosticSnapshot, OnePoleFilterDiagnosticSnapshot,
    TwoPoleFilterDiagnosticSnapshot,
};
pub use common_commodore_amiga_ocs::{
    AmigaSchedulerDiagnosticSnapshot, AmigaTrackStreamDiagnosticSnapshot,
};
pub use common_commodore_amiga_ocs::{AudioControls, PaulaChannel, RamConfig};
pub use cpu_trace::CpuTraceEntry;
pub use disk_image::{FloppyImage, open_floppy};
pub use gvp_a530::{A530Config, A530RamSize};
pub use hard_disk::{MAX_COMPACT_FLASH_BYTES, MAX_HDF_BYTES};
pub use input::keys_for_char;
pub use live_access::{
    AgaLisaSnapshot, AgnusInstalledVariant, AmigaLiveAccess, Bplcon0LogEntry, CopperMoveLogEntry,
    CpuSnapshot, CustomWriteEntry, DskLogEntry, EcsAgnusTimingSnapshot, EnhancedDeniseSnapshot,
    PaletteLogEntry, RegReadLogEntry, WatchLogEntry,
};
pub use memory_options::MemoryChoices;
pub use printer::PrinterOutput;
pub use profiles::{
    A500_NTSC_CCK_HZ, A500_NTSC_FRAME_TICKS, A500_PAL_CCK_HZ, A500_PAL_FRAME_TICKS, Model,
    profile_for, profiles,
};
pub use queries::AmigaSessionQueryProvider;
pub use runtime::{AmigaRuntime, DISPLAY_HEIGHT, DISPLAY_WIDTH};
pub use typing::{
    DEFAULT_KEY_HOLD_FRAMES, DEFAULT_TYPE_SETTLE_FRAMES, MAX_KEY_HOLD_FRAMES, press_key,
    type_string,
};
pub use variants::{
    AmigaA500PlusNtscRuntime, AmigaA500PlusPalRuntime, AmigaA500Rev5NtscRuntime,
    AmigaA500Rev5PalRuntime, AmigaA500Rev6ANtscRuntime, AmigaA500Rev6APalRuntime,
    AmigaA600NtscRuntime, AmigaA600PalRuntime, AmigaA1000NtscRuntime, AmigaA1000PalRuntime,
    AmigaA1200NtscRuntime, AmigaA1200PalRuntime, AmigaA2000CrRev6NtscRuntime,
    AmigaA2000CrRev6PalRuntime, AmigaMachine, AmigaRuntimeKind,
};
