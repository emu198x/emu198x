//! The published dumps of the Kickstart ROMs, by chip, size and SHA-1.
//!
//! The names and checksums are those of MAME's ROM sets `a2000`, `a500p` and
//! `a600`. The A1200 has two chips, each holding alternate words with their
//! bytes swapped. MAME lists the chips; the entries here are the 512 KB image
//! the two make once put together, the form Kickstart is usually kept in.
//! `emu198x-shell` finds an image by its checksum whatever its file is called,
//! on its own or in a zip.
//!
//! The A1000's bootstrap ROM is two chips of alternate bytes, a form the list
//! cannot give, so it is found by name only.

use emu198x_shell::{DumpPart, KnownFirmware};

use crate::profiles::Model;

const KICKSTART_ID: &str = "commodore-amiga-kickstart-rom";

/// 1.3, 1.2, then 3.1, the order the file names are tried in.
const OCS: &[KnownFirmware] = &[
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "315093-02.u2",
            0x40000,
            "891e9a547772fe0c6c19b610baf8bc4ea7fcb785",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "315093-01.u2",
            0x40000,
            "11f9e62cf299f72184835b7b2a70a16333fc0d88",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "kick40063.u2",
            0x80000,
            "3b7f1493b27e212830f989f26ca76c02049f09ca",
        )],
    ),
];

/// 2.04, the versions of 2.05, 3.1, then 1.3 and 1.2, which an A500 Plus was
/// often fitted with to run older games.
const ECS: &[KnownFirmware] = &[
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "390979-01.u6",
            0x80000,
            "c5839f5cb98a7a8947065c3ed2f14f5f42e334a1",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "391304-02.u6",
            0x80000,
            "02843c4253bbd29aba535b0aa3bd9a85034ecde4",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "391304-01.u6",
            0x80000,
            "f72d89148dac39c696e30b10859ebc859226637b",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "391388-01.u6",
            0x80000,
            "87508de834dc7eb47359cede72d2e3c8a2e5d8db",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "kick40063.u2",
            0x80000,
            "3b7f1493b27e212830f989f26ca76c02049f09ca",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "315093-02.u2",
            0x40000,
            "891e9a547772fe0c6c19b610baf8bc4ea7fcb785",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "315093-01.u2",
            0x40000,
            "11f9e62cf299f72184835b7b2a70a16333fc0d88",
        )],
    ),
];

/// 3.1 (40.68), then 3.0 (39.106).
const AGA: &[KnownFirmware] = &[
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "391773-01.u6a and 391774-01.u6b",
            0x80000,
            "e21545723fe8374e91342617604f1b3d703094f1",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "391523-01.u6a and 391524-01.u6b",
            0x80000,
            "70033828182fffc7ed106e5373a8b89dda76faa5",
        )],
    ),
];

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    if model.is_a1000() {
        &[]
    } else if model.is_aga() {
        AGA
    } else if model.is_ecs() {
        ECS
    } else {
        OCS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dump_is_for_an_image_its_model_takes() {
        for model in Model::VARIANTS {
            let sources = model.firmware_sources();
            for entry in known_firmware(model) {
                assert!(
                    sources.iter().any(|source| source.id == entry.id),
                    "{model:?}: {}",
                    entry.id
                );
                assert!(
                    matches!(entry.image_size(), 0x40000 | 0x80000),
                    "{model:?}: {}",
                    entry.id
                );
                for part in entry.parts {
                    assert_eq!(part.sha1.len(), 40, "{}", part.chip);
                }
            }
        }
    }
}
