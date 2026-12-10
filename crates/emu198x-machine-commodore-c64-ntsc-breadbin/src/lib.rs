//! Fixed owner for the implemented commodore-c64-ntsc-breadbin configuration.
use emu198x_common_commodore_c64::{C64Model, board::Board};
/// Immutable board selection.
#[derive(Clone)]
pub struct Configuration;
impl Board for Configuration {
    const MODEL: C64Model = C64Model::NtscBreadbin;
    const MACHINE_ID: &'static str = "commodore-c64-ntsc-breadbin";
}
/// Fixed machine; firmware and supported peripherals remain configurable.
pub type C64 = emu198x_common_commodore_c64::board::C64Core<Configuration>;

#[cfg(test)]
mod tests;
