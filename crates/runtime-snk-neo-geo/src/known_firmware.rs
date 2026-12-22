//! The published dumps of the Neo Geo AES firmware, by chip, size and SHA-1.
//!
//! The names and checksums are those of MAME's ROM sets `aes`. `emu198x-shell` finds
//! a chip by them whatever its file is called, on its own or in a set's zip.

use emu198x_shell::{DumpPart, KnownFirmware};

use crate::profiles::{BIOS_FIRMWARE_ID, Model, ZOOM_FIRMWARE_ID};

const NEO_EPO: DumpPart = DumpPart::whole(
    "neo-epo.bin",
    0x20000,
    "1b3b22092f30c4d1b2c15f04d1670eb1e9fbea07",
);
const NEO_PO: DumpPart = DumpPart::whole(
    "neo-po.bin",
    0x20000,
    "4e4a440cae46f3889d20234aebd7f8d5f522e22c",
);
const LO: DumpPart = DumpPart::whole(
    "000-lo.lo",
    0x20000,
    "5992277debadeb64d1c1c64b0a92d9293eaf7e4a",
);

const AES: &[KnownFirmware] = &[
    KnownFirmware::new(BIOS_FIRMWARE_ID, &[NEO_EPO]),
    KnownFirmware::new(BIOS_FIRMWARE_ID, &[NEO_PO]),
    KnownFirmware::new(ZOOM_FIRMWARE_ID, &[LO]),
];

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    match model {
        Model::Aes => AES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dump_is_for_an_image_its_model_takes() {
        for model in Model::ALL {
            let sources = model.firmware_sources();
            for entry in known_firmware(model) {
                assert!(
                    sources.iter().any(|source| source.id == entry.id),
                    "{model:?}: {}",
                    entry.id
                );
                assert_eq!(entry.image_size(), 0x20000, "{model:?}: {}", entry.id);
                for part in entry.parts {
                    assert!(part.offset + part.length <= part.size, "{}", part.chip);
                    assert_eq!(part.sha1.len(), 40, "{}", part.chip);
                }
            }
        }
    }
}
