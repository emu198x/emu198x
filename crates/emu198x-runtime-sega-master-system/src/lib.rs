//! Sega Master System machine profiles and runtime constructors.
//!
//! Concrete Master System and Mark III boards retain one family catalogue.
//! The Game Gear has its own catalogue and runner; both use the common
//! runtime class, which owns dispatch among their fixed machine crates.

mod profiles;

pub use emu198x_runtime_sega_master_system_class::{
    FmUnit, Sms, SmsSessionQueryProvider, SmsVariant,
};
pub use profiles::{Model, blank, profile_for, profiles, with_cartridge};

/// Shared implementation parameterised by this system's model catalogue.
pub type SmsRuntime = emu198x_runtime_sega_master_system_class::SmsRuntime<Model>;
