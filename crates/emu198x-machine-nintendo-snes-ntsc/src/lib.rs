//! Fixed NTSC configuration over the shared SNES engine.
//! Specific PCB/chip populations and CIC execution remain unqualified.
use emu198x_common_nintendo_snes::{Region, owner::Configuration as BoardConfiguration};
#[derive(Clone, Debug)]
pub struct Configuration;
impl BoardConfiguration for Configuration {
    const REGION: Region = Region::Ntsc;
    const MACHINE_ID: &'static str = "nintendo-snes-ntsc";
}
pub type Snes = emu198x_common_nintendo_snes::owner::SnesCore<Configuration>;

#[cfg(test)]
mod tests;
