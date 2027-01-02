//! The published dumps of the Kickstart ROMs, by chip, size and SHA-1.
//!
//! The names and checksums are those of MAME's ROM sets `a2000`, `a500p` and
//! `a600`, and for the pairs of chips `a1000` and `a1200`. `emu198x-shell`
//! finds an image by its checksum whatever its file is called, on its own or
//! in a zip.
//!
//! The A1200 has two chips, each holding alternate words with their bytes
//! swapped. Kickstart is usually kept as the 512 KB image the two make, so
//! that is listed as well. The A1000's bootstrap ROM is an even and an odd
//! chip.

use emu198x_shell::{DumpPart, InterleavedFirmware, KnownFirmware};

use crate::profiles::Model;
use crate::runtime::A1000_BOOTSTRAP_ROM_ID;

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

/// The same for an A600, which shipped with 2.05: 2.04 comes after 3.1.
const A600: &[KnownFirmware] = &[ECS[1], ECS[2], ECS[3], ECS[4], ECS[0], ECS[5], ECS[6]];

/// 3.1 (40.68), then 3.0 (39.106).
const AGA: &[KnownFirmware] = &[
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "Kickstart 3.1 (40.68) in one file",
            0x80000,
            "e21545723fe8374e91342617604f1b3d703094f1",
        )],
    ),
    KnownFirmware::new(
        KICKSTART_ID,
        &[DumpPart::whole(
            "Kickstart 3.0 (39.106) in one file",
            0x80000,
            "70033828182fffc7ed106e5373a8b89dda76faa5",
        )],
    ),
];

/// 3.1, then 3.0, as the two chips on an A1200's board.
const AGA_CHIPS: &[InterleavedFirmware] = &[
    InterleavedFirmware::swapped_words(
        KICKSTART_ID,
        &[
            DumpPart::whole(
                "391773-01.u6a",
                0x40000,
                "b8800f5f909298109ea69690b1b8523fa22ddb37",
            ),
            DumpPart::whole(
                "391774-01.u6b",
                0x40000,
                "90e331be1970b0e53f53a9b0390b51b59b3869c2",
            ),
        ],
    ),
    InterleavedFirmware::swapped_words(
        KICKSTART_ID,
        &[
            DumpPart::whole(
                "391523-01.u6a",
                0x40000,
                "999eb81c65dfd07a71ee19315d99c7eb858ab186",
            ),
            DumpPart::whole(
                "391524-01.u6b",
                0x40000,
                "3341108d3a402882b5ef9d3b242cbf3c8ab1a3e9",
            ),
        ],
    ),
];

const A1000_CHIPS: &[InterleavedFirmware] = &[InterleavedFirmware::bytes(
    A1000_BOOTSTRAP_ROM_ID,
    &[
        DumpPart::whole(
            "252179-01.u5n",
            0x8000,
            "2155b4887f064c5e01e0a2ebb4a0cc2a3e88d9e8",
        ),
        DumpPart::whole(
            "252180-01.u5p",
            0x8000,
            "2c307d02f10ad332a479b50767fd0463efc2844b",
        ),
    ],
)];

pub(crate) const fn interleaved_firmware(model: Model) -> &'static [InterleavedFirmware] {
    if model.is_a1000() {
        A1000_CHIPS
    } else if model.is_aga() {
        AGA_CHIPS
    } else {
        &[]
    }
}

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    if model.is_a1000() {
        &[]
    } else if model.is_aga() {
        AGA
    } else if matches!(model, Model::A600EcsPal | Model::A600EcsNtsc) {
        A600
    } else if model.is_ecs() {
        ECS
    } else {
        OCS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The A500+'s 2.04 has no support for the A600's card slot.
    #[test]
    fn an_a600_takes_its_own_2_05_before_the_a500_plus_2_04() {
        for (model, expected_file, expected_chip) in [
            (Model::A600EcsPal, "kick205.rom", "391304-02.u6"),
            (Model::A600EcsNtsc, "kick205.rom", "391304-02.u6"),
            (Model::A500PlusEcsPal, "kick204.rom", "390979-01.u6"),
        ] {
            assert_eq!(model.firmware_sources()[0].candidates[0], expected_file);
            assert_eq!(known_firmware(model)[0].parts[0].chip, expected_chip);
        }
        let names = |model| {
            let mut names: Vec<_> = known_firmware(model)
                .iter()
                .map(|entry| entry.parts[0].chip)
                .collect();
            names.sort_unstable();
            names
        };
        assert_eq!(names(Model::A600EcsPal), names(Model::A500PlusEcsPal));
    }

    #[test]
    fn every_dump_is_for_an_image_its_model_takes() {
        for model in Model::VARIANTS {
            let sources = model.firmware_sources();
            let chips = interleaved_firmware(model).iter().map(|entry| &entry.image);
            for entry in known_firmware(model).iter().chain(chips) {
                assert!(
                    sources.iter().any(|source| source.id == entry.id),
                    "{model:?}: {}",
                    entry.id
                );
                assert!(
                    if model.is_a1000() {
                        entry.image_size() == 0x10000
                    } else {
                        matches!(entry.image_size(), 0x40000 | 0x80000)
                    },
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
