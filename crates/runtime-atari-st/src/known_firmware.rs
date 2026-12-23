//! The published dumps of TOS, and of EmuTOS 1.4, by name, size and SHA-1.
//!
//! TOS's names and checksums are those of MAME's ROM sets `st`, `st_uk`,
//! `st_de`, `st_fr`, `st_es`, `st_nl`, `st_se` and `st_sg`. EmuTOS's are those
//! of its own 1.4 release. `emu198x-shell` finds an image by them whatever its
//! file is called, on its own or in a set's zip.
//!
//! `st_de` and `st_fr` also have a TOS on six chips, which are joined.

use common_atari_st::VideoStandard;
use emu198x_shell::{DumpPart, InterleavedFirmware, KnownFirmware};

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

/// A German and a French TOS on six chips: three pairs of an even and an odd
/// one. MAME gives the version of neither.
pub(crate) const SIX_CHIPS: &[InterleavedFirmware] = &[
    InterleavedFirmware::bytes(
        TOS_FIRMWARE_ID,
        &[
            DumpPart::whole(
                "st 7c1 a4.u4",
                0x8000,
                "320d12acf510301e6e9ab2e3cf3ee60b0334baa0",
            ),
            DumpPart::whole(
                "st 7c1 a9.u7",
                0x8000,
                "253f26ff64b202b2681ab68ffc9954125120baea",
            ),
            DumpPart::whole(
                "st 7c1 b0.u3",
                0x8000,
                "21a338f9bbd87bce4a12d38048e03a361f58d33e",
            ),
            DumpPart::whole(
                "st 7a4 a6.u6",
                0x8000,
                "72b998c1f25211c2a96c81a038d71b6a390585c2",
            ),
            DumpPart::whole(
                "st 7c1 a2.u2",
                0x8000,
                "49855a3585e2f75b2af932dd4414ed64e6d9501f",
            ),
            DumpPart::whole(
                "st 7c1 b1.u5",
                0x8000,
                "2b52b81a1a4e0818d63f98ee4b25c30e2eba61cb",
            ),
        ],
    ),
    InterleavedFirmware::bytes(
        TOS_FIRMWARE_ID,
        &[
            DumpPart::whole(
                "c101658-001.u63",
                0x8000,
                "d4a3ea47568ef6233f3f2056e384b09eedd84961",
            ),
            DumpPart::whole(
                "c101661-001.u67",
                0x8000,
                "9e06d42df88557252a36791b514afe455600f679",
            ),
            DumpPart::whole(
                "c101657-001.u59",
                0x8000,
                "434f443472fc649568e4f8be6880f39c2def7819",
            ),
            DumpPart::whole(
                "c101660-001.u62",
                0x8000,
                "d041c113050dfb00166c4a7a52766e1b7eac9cab",
            ),
            DumpPart::whole(
                "c101656-001.u48",
                0x8000,
                "cf9ec11e4bc2465490e7e6c981d9f61eae6cb359",
            ),
            DumpPart::whole(
                "c101659-001.u53",
                0x8000,
                "917a17e9f83bee015c25b327780eebb11cb2c5a5",
            ),
        ],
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
            let chips = SIX_CHIPS.iter().map(|entry| &entry.image);
            for entry in known_firmware(model).iter().chain(chips) {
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
