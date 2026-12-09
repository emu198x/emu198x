//! Fixed Mitsubishi ML-F80 board preserving the currently implemented base hardware.
pub use emu198x_common_msx::{
    DateTime, FM_PAC_SRAM_SIZE, IoEvent, MapperType, MemoryMapper, MsxHardware, MsxLayout,
    MsxRegion, RamRegion, Rp5c01, Scc, SlotAddress, V9938, V9938Mode, Ym2413, detect_mapper,
};
use emu198x_common_msx::{MsxBoard, MsxCore};
/// This board's fixed wiring and topology.
pub struct Board;
impl MsxBoard for Board {
    const HARDWARE: MsxHardware = MsxHardware::MitsubishiMlF80;
    const REGION: MsxRegion = MsxRegion::Pal;
    const IS_MSX2: bool = false;
    fn layout() -> MsxLayout {
        MsxLayout {
            ram: vec![RamRegion {
                slot: SlotAddress::primary(1),
                start: 0,
                end: 0xFFFF,
            }],
            cartridge_ports: [SlotAddress::primary(2), SlotAddress::primary(3)],
            ..MsxLayout::default()
        }
    }
}
/// This fixed physical machine.
pub type Msx = MsxCore<Board>;
