//! The published dump of the licence check's boot ROM, by size and SHA-1.
//!
//! The name and checksum are those of MAME's ROM set `genesis_tmss`, whose
//! 16 KB file is the chip's 2 KB and zeros. `emu198x-shell` finds it by them
//! whatever its file is called, on its own or in the set's zip.

use common_sega_mega_drive::tmss::BOOT_ROM_LEN;
use emu198x_shell::{DumpPart, KnownFirmware};

use crate::profiles::{Model, TMSS_FIRMWARE_ID};

const TMSS: &[KnownFirmware] = &[KnownFirmware::new(
    TMSS_FIRMWARE_ID,
    &[DumpPart::whole(
        "tmss_usa.bin",
        0x4000,
        "453fca4e1db6fae4a10657c4451bccbb71955628",
    )
    .slice(0, BOOT_ROM_LEN)],
)];

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    if model.tmss() { TMSS } else { &[] }
}
