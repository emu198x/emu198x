//! The Spectrum ROMs a build carries, and finding the ones it does not.

use std::path::Path;

#[cfg(feature = "sinclair-zx-spectrum")]
use emu198x_fleet_web::find_spectrum_firmware;
#[cfg(feature = "sinclair-zx-spectrum")]
pub use emu198x_fleet_web::snapshot_variant;
use emu198x_fleet_web::{FoundFirmware, bundled_spectrum_rom, catalogue};

/// Amstrad's other Spectrum ROMs, by the names the desktop hosts keep them
/// under. The +2A and +3 share one set. `EMU198X_SPECTRUM_ROMS` is the folder
/// `scripts/build-mac-app.sh` has checked; see `decisions/test-rom-policy.md`.
#[cfg(feature = "bundled-spectrum-roms")]
macro_rules! included {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!(env!("EMU198X_SPECTRUM_ROMS"), "/", $name)))),+]
    };
}
#[cfg(feature = "bundled-spectrum-roms")]
const INCLUDED: &[(&str, &[u8; 16 * 1024])] = included![
    "sinclair-zx-spectrum-128k/128-0.rom",
    "sinclair-zx-spectrum-128k/128-1.rom",
    "amstrad-zx-spectrum-plus2/plus2-0.rom",
    "amstrad-zx-spectrum-plus2/plus2-1.rom",
    "amstrad-zx-spectrum-plus3/plus3-0.rom",
    "amstrad-zx-spectrum-plus3/plus3-1.rom",
    "amstrad-zx-spectrum-plus3/plus3-2.rom",
    "amstrad-zx-spectrum-plus3/plus3-3.rom",
    "amstrad-zx-spectrum-plus2b/plus3-0.rom",
    "amstrad-zx-spectrum-plus2b/plus3-1.rom",
    "amstrad-zx-spectrum-plus2b/plus3-2.rom",
    "amstrad-zx-spectrum-plus2b/plus3-3.rom",
];
#[cfg(not(feature = "bundled-spectrum-roms"))]
const INCLUDED: &[(&str, &[u8; 16 * 1024])] = &[];

#[cfg(not(feature = "sinclair-zx-spectrum"))]
fn find_spectrum_firmware(variant: &str, _: &Path) -> Result<Vec<FoundFirmware>, String> {
    Err(format!("unknown Spectrum: {variant}"))
}

/// The variant a snapshot was made on.
///
/// # Errors
/// Always: this build has no Spectrum.
#[cfg(not(feature = "sinclair-zx-spectrum"))]
pub fn snapshot_variant(_: &[u8], _: &str) -> Result<&'static str, String> {
    Err("this build has no Spectrum".into())
}

fn included(name: &str) -> Option<&'static [u8]> {
    if name == "sinclair-zx-spectrum-48k/48.rom" {
        return bundled_spectrum_rom();
    }
    INCLUDED
        .iter()
        .find(|(included, _)| *included == name)
        .map(|(_, bytes)| &bytes[..])
}

/// The ROMs `variant` boots from: the ones this build carries, or, with a
/// `dir`, the ones in that folder.
///
/// # Errors
///
/// An unknown variant, a ROM that is missing, or one of the wrong size.
pub fn spectrum_firmware(variant: &str, dir: Option<&str>) -> Result<Vec<FoundFirmware>, String> {
    if let Some(dir) = dir {
        return find_spectrum_firmware(variant, Path::new(dir));
    }
    let catalogue = catalogue();
    let entry = catalogue
        .iter()
        .find(|entry| entry["family"] == "sinclair-zx-spectrum" && entry["id"] == variant)
        .ok_or_else(|| format!("unknown Spectrum: {variant}"))?;
    let mut found = Vec::new();
    for source in entry["sources"].as_array().into_iter().flatten() {
        let id = source["id"].as_str().unwrap_or_default();
        let name = source["candidates"][0].as_str().unwrap_or_default();
        match included(name) {
            Some(bytes) => found.push(FoundFirmware {
                id: id.into(),
                name: name.into(),
                bytes: bytes.to_vec(),
                known: true,
            }),
            None if source["optional"] == true => {}
            None => return Err(format!("this build does not include {name}")),
        }
    }
    Ok(found)
}
