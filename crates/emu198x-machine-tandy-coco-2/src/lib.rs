//! Fixed CoCo2 Ntsc board over shared CoCo wiring.
pub use emu198x_common_tandy_coco::{
    AddressRange, COCO_AUDIO_SAMPLE_RATE, COCO_CPU_HZ, COCO_FRAME_CYCLES, COCO_JOYSTICK_CENTER,
    COCO_JOYSTICK_MAX, COCO_JOYSTICK_MIN, COCO_MASTER_HZ, CocoCartridgeKind, CocoDiskError,
    CocoDiskSummary, CocoHardwareModel, CocoJoystickAxis, CocoJoystickError, CocoKey, CocoKeyboard,
    CocoProgramLoadError, CocoVideoPhase, CpuInterruptAcceptTrace, CpuInterruptKind,
    CpuInterruptLineTrace, CpuRegisterTrace, DeviceAccess, DeviceRegion, DragonSnapshotPeripherals,
    DragonSnapshotRegisters, FetchTrace, KeyboardMatrixError, MatrixKey, MemoryEvent,
    MemoryWriteTrace, NTSC_FRAME_CYCLES, PiaSignalTrace, RAM_SIZE, ROM_SIZE, ReadonlyWrite,
    RunOptions, RunReport, StopReason, VdgModeWriteTrace, VdgSampleTrace, VideoStandard,
    WatchedFetchTrace, disk_serde,
};
use emu198x_common_tandy_coco::{CocoBoard, CocoCore, CocoHardware};
/// Static physical board policy.
#[derive(Debug, Clone)]
pub struct Board;
impl CocoBoard for Board {
    const HARDWARE: CocoHardware = CocoHardware::Coco2;
    const COLD_BOOT_MODEL: CocoHardwareModel = CocoHardwareModel::Coco64k;
    const VIDEO: VideoStandard = VideoStandard::Ntsc;
}
/// This fixed physical machine.
pub type Coco2 = CocoCore<Board>;
