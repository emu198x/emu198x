//! Concrete mapper implementations.
//!
//! One module per mapper or closely related board family. Each module defines the
//! mapper struct, its constructor, any private helpers, and the
//! `impl Mapper` block.

pub mod action53;
pub mod axrom;
pub mod bxrom;
pub mod camerica;
pub mod cnrom;
pub mod colordreams;
pub mod fds;
pub mod fds_audio;
pub mod fme7;
pub mod gxrom;
pub mod mmc1;
pub mod mmc2_mmc4;
pub mod mmc3;
pub mod mmc5;
pub mod namco163;
pub mod nina001;
pub mod nrom;
pub mod sunsoft4;
pub mod uxrom;
pub mod vrc2a;
pub mod vrc4;
pub mod vrc6;
pub mod vrc7;
pub mod vrc_irq;
