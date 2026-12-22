//! The published dumps of TOS, and of EmuTOS 1.4, by name, size and SHA-1.
//!
//! TOS's names and checksums are those of MAME's ROM sets `st`, `st_uk`,
//! `st_de`, `st_fr`, `st_es`, `st_nl`, `st_se` and `st_sg`. EmuTOS's are those
//! of its own 1.4 release. `emu198x-shell` finds an image by them whatever its
//! file is called, on its own or in a set's zip.

use common_atari_st::VideoStandard;
use emu198x_shell::{DumpPart, KnownFirmware};

use crate::profiles::{Model, TOS_FIRMWARE_ID};

/// British TOS first, newest version first, then the other languages.
const PAL: &[KnownFirmware] = &[
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104uk.bin",
            0x30000,
            "9526ef63b9cb1d2a7109e278547ae78a5c1db6c6",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102uk.bin",
            0x30000,
            "87900a40a890fdf03bd08be6c60cc645855cbce5",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100uk.bin",
            0x30000,
            "9a6e4c88533a9eaa4d55cdc040e47443e0226eb2",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104.bin",
            0x30000,
            "2487f330b0895e5d88d580d4ecb24061125e88ad",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102.bin",
            0x30000,
            "735793fdba07fe8d5295caa03484f6ef3de931f5",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100.bin",
            0x30000,
            "7bcc2311d122f451bd03c9763ade5a119b2f90da",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104de.bin",
            0x30000,
            "5313733f91b083c6265d93674cb9d0b7efd02da8",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102de.bin",
            0x30000,
            "cad5d2902e875d8bf0a14dc5b5b8080b30254148",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100de.bin",
            0x30000,
            "663d9c87cfb44ae8ada855fe9ed3cccafaa7a4ce",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104fr.bin",
            0x30000,
            "20dba880344b810cf63cec5066797c5a971db870",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102fr.bin",
            0x30000,
            "f5a79aac0a4e812ca77b6ac51d58d98726f331fe",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100fr.bin",
            0x30000,
            "ecb00a2e351a6205089a281b4ce6e08959953704",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104es.bin",
            0x30000,
            "df63f8ac09125d0877b55d5ba1282779b7f99c16",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104nl.bin",
            0x30000,
            "6de7c96b2d2e5c68778f4bce3eaf85a4e121f166",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104se.bin",
            0x30000,
            "b7ad34d5cdfbe86ea74ae79eca11dce421a7bbfd",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102se.bin",
            0x30000,
            "433de547e09576743ae9ffc43d43f2279782e127",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104sg.bin",
            0x30000,
            "aa40bf7203f02b2251b9e4850a1a73ff1c7da106",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102sg.bin",
            0x30000,
            "45acb2fc4b1b13bd806c751aebd66c8304fc79bc",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos256uk.img",
            0x40000,
            "b9dba5346cdd237fe4ba8d89d04bc4d82e4eec72",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos192uk.img",
            0x30000,
            "904ea9dc09ff8286f6e0272c12255dfe85beb17a",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos256us.img",
            0x40000,
            "2e0a0160d14e5340913b330aa7fe817adcf62365",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos192us.img",
            0x30000,
            "c03ae6379c88b31303dd6ebe63087054f716cba0",
        )],
    ),
];

/// American TOS first, newest version first, then the other languages.
const NTSC: &[KnownFirmware] = &[
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104.bin",
            0x30000,
            "2487f330b0895e5d88d580d4ecb24061125e88ad",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102.bin",
            0x30000,
            "735793fdba07fe8d5295caa03484f6ef3de931f5",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100.bin",
            0x30000,
            "7bcc2311d122f451bd03c9763ade5a119b2f90da",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104uk.bin",
            0x30000,
            "9526ef63b9cb1d2a7109e278547ae78a5c1db6c6",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102uk.bin",
            0x30000,
            "87900a40a890fdf03bd08be6c60cc645855cbce5",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100uk.bin",
            0x30000,
            "9a6e4c88533a9eaa4d55cdc040e47443e0226eb2",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104de.bin",
            0x30000,
            "5313733f91b083c6265d93674cb9d0b7efd02da8",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102de.bin",
            0x30000,
            "cad5d2902e875d8bf0a14dc5b5b8080b30254148",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100de.bin",
            0x30000,
            "663d9c87cfb44ae8ada855fe9ed3cccafaa7a4ce",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104fr.bin",
            0x30000,
            "20dba880344b810cf63cec5066797c5a971db870",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102fr.bin",
            0x30000,
            "f5a79aac0a4e812ca77b6ac51d58d98726f331fe",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos100fr.bin",
            0x30000,
            "ecb00a2e351a6205089a281b4ce6e08959953704",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104es.bin",
            0x30000,
            "df63f8ac09125d0877b55d5ba1282779b7f99c16",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104nl.bin",
            0x30000,
            "6de7c96b2d2e5c68778f4bce3eaf85a4e121f166",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104se.bin",
            0x30000,
            "b7ad34d5cdfbe86ea74ae79eca11dce421a7bbfd",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102se.bin",
            0x30000,
            "433de547e09576743ae9ffc43d43f2279782e127",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos104sg.bin",
            0x30000,
            "aa40bf7203f02b2251b9e4850a1a73ff1c7da106",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "tos102sg.bin",
            0x30000,
            "45acb2fc4b1b13bd806c751aebd66c8304fc79bc",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos256us.img",
            0x40000,
            "2e0a0160d14e5340913b330aa7fe817adcf62365",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos192us.img",
            0x30000,
            "c03ae6379c88b31303dd6ebe63087054f716cba0",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos256uk.img",
            0x40000,
            "b9dba5346cdd237fe4ba8d89d04bc4d82e4eec72",
        )],
    ),
    KnownFirmware::new(
        TOS_FIRMWARE_ID,
        &[DumpPart::whole(
            "etos192uk.img",
            0x30000,
            "904ea9dc09ff8286f6e0272c12255dfe85beb17a",
        )],
    ),
];

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    match model.standard() {
        VideoStandard::Pal => PAL,
        VideoStandard::Ntsc => NTSC,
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
                assert!(
                    matches!(entry.image_size(), 0x30000 | 0x40000),
                    "{model:?}: {}",
                    entry.id
                );
                for part in entry.parts {
                    assert_eq!(part.sha1.len(), 40, "{}", part.chip);
                }
            }
        }
    }

    /// The shell refuses an image of a size no entry has, and the machine
    /// takes both.
    #[test]
    fn both_rom_sizes_are_listed() {
        for model in Model::ALL {
            for size in [0x30000, 0x40000] {
                assert!(
                    known_firmware(model)
                        .iter()
                        .any(|entry| entry.image_size() == size)
                );
            }
        }
    }
}
