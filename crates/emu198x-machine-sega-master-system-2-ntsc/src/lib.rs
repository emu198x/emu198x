//! Fixed MasterSystem2Ntsc board over shared Sega wiring.
pub use emu198x_common_sega_master_system::{
    CartridgeHeader, CartridgeMapper, CartridgeTerritory, FmUnit, IoEvent, SmsVariant, Ym2413,
    detect_mapper, normalize_cartridge,
};
use emu198x_common_sega_master_system::{SmsBoard, SmsCore, SmsHardware};
/// This physical board's construction policy.
pub struct Board;
impl SmsBoard for Board {
    const HARDWARE: SmsHardware = SmsHardware::MasterSystem2Ntsc;
    const VARIANT: SmsVariant = SmsVariant::SmsNtsc;
}
/// This fixed physical machine.
pub type Sms = SmsCore<Board>;
