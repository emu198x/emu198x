//! `.z80` snapshots as Emu198x machine state.
//!
//! The file layout, including version 1 to 3 headers and `ED ED` page
//! compression, lives in `format198x-sinclair-zx-spectrum-z80`. This adapter
//! turns one into the shared [`Snapshot`] the Spectrum machines restore from,
//! as Format198x's graduation record (rule 5) leaves to the emulator. The
//! `.sna` adapter lives in the sibling `format-sinclair-zx-spectrum-sna`.
//!
//! The format crate identifies the base machine separately from an attached
//! Interface 1 or MGT. The shared snapshot restores base machine state only.
//! Unmapped hardware modes retain the 48K fallback.
//!
//! Format reference: <https://worldofspectrum.org/faq/reference/z80format.htm>

use format_sinclair_zx_spectrum_snapshot::{Snapshot, SnapshotModel};
use format198x_sinclair_zx_spectrum_z80::{Machine, Z80Snapshot};

/// Parse a .z80 file into machine state.
///
/// If the file contains SLT level data, the snapshot still restores the saved
/// machine state. The level data is outside the returned state.
///
/// # Errors
///
/// Returns an error when the format parser rejects a malformed header,
/// memory block, or SLT data.
pub fn parse_z80(data: &[u8]) -> Result<Snapshot, String> {
    let z80 = Z80Snapshot::parse(data).map_err(|error| error.to_string())?;
    let regs = z80.registers;
    Ok(Snapshot {
        af: regs.af,
        bc: regs.bc,
        de: regs.de,
        hl: regs.hl,
        af_alt: regs.af_alt,
        bc_alt: regs.bc_alt,
        de_alt: regs.de_alt,
        hl_alt: regs.hl_alt,
        ix: regs.ix,
        iy: regs.iy,
        sp: regs.sp,
        pc: regs.pc,
        i: regs.i,
        r: regs.r,
        im: regs.im,
        iff1: regs.iff1,
        iff2: regs.iff2,
        border: z80.border,
        model: model(z80.machine()),
        port_7ffd: z80.port_7ffd().unwrap_or(0),
        port_1ffd: z80.port_1ffd().unwrap_or(0),
        ay_register: z80.ay_register().unwrap_or(0),
        ay_regs: z80.ay_registers().unwrap_or([0; 16]),
        pages: z80.pages,
    })
}

/// The model a snapshot's machine restores as.
fn model(machine: Machine) -> SnapshotModel {
    match machine {
        Machine::Spectrum16K => SnapshotModel::Spectrum16K,
        Machine::Spectrum128K => SnapshotModel::Spectrum128K,
        Machine::SpectrumPlus2 => SnapshotModel::SpectrumPlus2,
        Machine::SpectrumPlus2A => SnapshotModel::SpectrumPlus2A,
        Machine::SpectrumPlus3 => SnapshotModel::SpectrumPlus3,
        Machine::Pentagon128 => SnapshotModel::Pentagon128,
        Machine::Scorpion256 => SnapshotModel::Scorpion256,
        _ => SnapshotModel::Spectrum48K,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal valid v1 header (30 bytes) with default fields.
    fn v1_header() -> Vec<u8> {
        let mut h = vec![0u8; 30];
        h[6] = 0x00; // PC low
        h[7] = 0x80; // PC high = $8000 (non-zero = v1)
        h
    }

    /// Build a minimal v2/v3 header. `ext_len` is 23 (v2) or 55 (v3).
    /// The buffer is sized to `32 + ext_len`, which is what the parser
    /// validates against. Note: the parser only reads `data[86]`
    /// (the `+3` `port_1ffd` byte) when `ext_len >= 55`, so an
    /// `ext_len = 54` buffer of 86 bytes is also safe.
    fn v2_header(ext_len: u16, hw_mode: u8) -> Vec<u8> {
        let mut h = vec![0u8; 32 + ext_len as usize];
        // PC at offset 6 = 0 marks v2/v3
        h[6] = 0;
        h[7] = 0;
        // ext_len at offset 30 (LE)
        h[30] = (ext_len & 0xFF) as u8;
        h[31] = (ext_len >> 8) as u8;
        // Hardware mode at offset 34
        h[34] = hw_mode;
        h
    }

    fn append_rle_fill(body: &mut Vec<u8>, len: usize) {
        for _ in 0..len / 255 {
            body.extend([0xED, 0xED, 255, 0]);
        }
        let remaining = (len % 255) as u8;
        if remaining != 0 {
            body.extend([0xED, 0xED, remaining, 0]);
        }
    }

    fn append_compressed_page(data: &mut Vec<u8>, page: u8, body: &[u8]) {
        let len = u16::try_from(body.len()).expect("compressed fixture fits a page block");
        data.extend(len.to_le_bytes());
        data.push(page);
        data.extend(body);
    }

    #[test]
    fn v1_header_parse() {
        // Minimal v1 header with PC != 0
        let mut data = vec![0u8; 30 + 49152];
        data[0] = 0x3E; // A
        data[1] = 0x00; // F
        data[6] = 0x00; // PC low
        data[7] = 0x80; // PC high = $8000 (non-zero = v1)
        data[12] = 0x00; // Byte 12: not compressed

        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.pc, 0x8000);
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
        assert_eq!(snap.pages.len(), 3);
    }

    // ---------------- header v1 error/edge ----------------

    #[test]
    fn parse_z80_rejects_short_buffer() {
        let data = vec![0u8; 29];
        let err = parse_z80(&data).expect_err("the malformed z80 fixture is rejected");
        assert!(err.contains("too short"));
    }

    #[test]
    fn v1_header_decodes_all_register_fields() {
        let mut data = vec![0u8; 30 + 49152];
        // A=0x12, F=0x34 (big-endian in file)
        data[0] = 0x12;
        data[1] = 0x34;
        // BC=0x5678 (LE)
        data[2] = 0x78;
        data[3] = 0x56;
        // HL=0x9ABC
        data[4] = 0xBC;
        data[5] = 0x9A;
        // PC=0x1000 (non-zero → v1)
        data[6] = 0x00;
        data[7] = 0x10;
        // SP=0x2000
        data[8] = 0x00;
        data[9] = 0x20;
        // I=0x3F
        data[10] = 0x3F;
        // R low 7 bits = 0x55
        data[11] = 0x55;
        // Byte 12: bit0 → R bit7, bits1-3 → border, bit5 → compressed
        // border=4 (bits1-3 = 100), R bit7 = 1, compressed=0
        data[12] = 0b0000_1001;
        // DE=0xDEAD
        data[13] = 0xAD;
        data[14] = 0xDE;
        // BC'=0xBEEF, DE'=0xCAFE, HL'=0x1234
        data[15] = 0xEF;
        data[16] = 0xBE;
        data[17] = 0xFE;
        data[18] = 0xCA;
        data[19] = 0x34;
        data[20] = 0x12;
        // A'=0x77, F'=0x88 (big-endian)
        data[21] = 0x77;
        data[22] = 0x88;
        // IY=0x4444, IX=0x5555
        data[23] = 0x44;
        data[24] = 0x44;
        data[25] = 0x55;
        data[26] = 0x55;
        // IFF1=1, IFF2=0
        data[27] = 0x01;
        data[28] = 0x00;
        // IM=2
        data[29] = 0x02;

        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.af, 0x1234);
        assert_eq!(snap.bc, 0x5678);
        assert_eq!(snap.hl, 0x9ABC);
        assert_eq!(snap.pc, 0x1000);
        assert_eq!(snap.sp, 0x2000);
        assert_eq!(snap.i, 0x3F);
        assert_eq!(snap.r, 0x55 | 0x80);
        assert_eq!(snap.border, 4);
        assert_eq!(snap.de, 0xDEAD);
        assert_eq!(snap.bc_alt, 0xBEEF);
        assert_eq!(snap.de_alt, 0xCAFE);
        assert_eq!(snap.hl_alt, 0x1234);
        assert_eq!(snap.af_alt, 0x7788);
        assert_eq!(snap.iy, 0x4444);
        assert_eq!(snap.ix, 0x5555);
        assert!(snap.iff1);
        assert!(!snap.iff2);
        assert_eq!(snap.im, 2);
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
        // pages 8/4/5 in that order
        assert_eq!(snap.pages[0].0, 8);
        assert_eq!(snap.pages[1].0, 4);
        assert_eq!(snap.pages[2].0, 5);
    }

    #[test]
    fn v1_byte12_0xff_is_remapped_to_one() {
        // Per format spec: byte 12 == 0xFF must be treated as 1.
        let mut data = v1_header();
        data[12] = 0xFF;
        data.extend(vec![0u8; 49152]);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        // byte=1: bit0 -> R bit7 = 1; bits1-3 -> border = 0; bit5 -> compressed = 0
        assert_eq!(snap.r, 0x80);
        assert_eq!(snap.border, 0);
    }

    #[test]
    fn v1_uncompressed_too_short_returns_error() {
        let mut data = v1_header();
        // Only 100 bytes of body — well short of 49152.
        data.extend(vec![0u8; 100]);
        let err = parse_z80(&data).expect_err("the malformed z80 fixture is rejected");
        assert!(err.contains("too short"));
    }

    #[test]
    fn v1_compressed_block_decompresses() {
        // Start the compressed 48K image with a run of four nonzero bytes.
        let mut data = v1_header();
        data[12] = 0x20; // compressed flag (bit5)
        data.extend([0xED, 0xED, 0x04, 0xAA]);
        append_rle_fill(&mut data, 49152 - 4);
        data.extend([0x00, 0xED, 0xED, 0x00]);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        // First four bytes of $4000-$7FFF (page 8) come from the RLE.
        let page8 = &snap.pages[0].1;
        assert_eq!(&page8[..4], &[0xAA, 0xAA, 0xAA, 0xAA]);
        assert_eq!(page8[5], 0x00);
    }

    #[test]
    fn v1_compressed_literal_byte_passes_through() {
        let mut data = v1_header();
        data[12] = 0x20;
        data.extend([0x12, 0x34]);
        append_rle_fill(&mut data, 49152 - 2);
        data.extend([0x00, 0xED, 0xED, 0x00]);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        let page8 = &snap.pages[0].1;
        assert_eq!(page8[0], 0x12);
        assert_eq!(page8[1], 0x34);
    }

    // ---------------- header v2/v3 ----------------

    #[test]
    fn v2_header_too_short_for_extension_returns_error() {
        // PC=0 marks v2/v3, but buffer is only 31 bytes → can't read ext_len.
        let mut data = vec![0u8; 31];
        data[6] = 0;
        data[7] = 0;
        let err = parse_z80(&data).expect_err("the malformed z80 fixture is rejected");
        assert!(err.contains("extended header"), "got {err:?}");
    }

    #[test]
    fn v2_header_too_short_for_full_extension_returns_error() {
        // ext_len=23 demands at least 55 bytes; 34 is enough to read PC
        // but short of the extension itself.
        let mut data = vec![0u8; 34];
        data[30] = 23;
        let err = parse_z80(&data).expect_err("the malformed z80 fixture is rejected");
        assert!(err.contains("extended header"));
    }

    /// Regression for the `data.len() < 32` over-read fixed alongside
    /// this test: a 32-byte buffer marked as v2/v3 (PC=0) used to
    /// panic in `read_u16(data, 32)` because the early-exit guard
    /// permitted any buffer ≥ 32 bytes through, while the read needs
    /// 34 bytes. It now returns a clean "extended header" error.
    #[test]
    fn v2_header_32_byte_buffer_returns_error_not_panic() {
        let mut data = vec![0u8; 32];
        data[6] = 0;
        data[7] = 0;
        let err = parse_z80(&data).expect_err("the malformed z80 fixture is rejected");
        assert!(err.contains("extended header"), "got {err:?}");
    }

    /// Regression for the `data[86]` over-read fixed alongside this
    /// test: a v3 file declaring `ext_len = 54` (the "v3 without
    /// port_1ffd" variant) used to crash because the parser
    /// unconditionally accessed `data[86]` whenever `ext_len >= 54`,
    /// but a 54-byte extension only spans bytes 32..=85 (file size
    /// 86). The fix gates the access on `ext_len >= 55`, leaving
    /// `port_1ffd` defaulted to 0 for the 54-byte form.
    #[test]
    fn v3_header_54_byte_extension_does_not_read_past_buffer() {
        let data = v2_header(54, 0);
        assert_eq!(data.len(), 86, "test fixture sanity");
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.port_1ffd, 0);
    }

    #[test]
    fn v2_header_23_byte_extension_parses_48k_default() {
        // ext_len = 23, hw_mode = 0 → 48K
        let data = v2_header(23, 0);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
        // The fixture's AY bytes are zero.
        assert_eq!(snap.ay_register, 0);
        assert_eq!(snap.ay_regs, [0; 16]);
        assert_eq!(snap.port_1ffd, 0);
        assert_eq!(snap.pages.len(), 0); // No memory pages appended
    }

    #[test]
    fn v2_hw_mode_1_is_48k_with_if1() {
        let data = v2_header(23, 1);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
    }

    #[test]
    fn v2_hw_mode_2_samram_treated_as_48k() {
        let data = v2_header(23, 2);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
    }

    #[test]
    fn v2_hw_mode_3_is_128k() {
        let data = v2_header(23, 3);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum128K);
    }

    #[test]
    fn v2_hw_mode_4_is_128k_with_if1() {
        let data = v2_header(23, 4);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum128K);
    }

    #[test]
    fn v2_hw_mode_unknown_falls_back_to_48k() {
        let data = v2_header(23, 99);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
    }

    #[test]
    fn v3_hw_mode_5_is_128k_with_if1() {
        let data = v2_header(55, 5);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum128K);
    }

    /// Version 3 mode 6 is a 128K with an MGT interface, which restores as
    /// the 128K. This reader used to take it for a +2A.
    #[test]
    fn v3_hw_mode_6_is_128k_with_mgt() {
        let data = v2_header(55, 6);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum128K);
    }

    /// Version 3 mode 7 is a +3. This reader used to take it for a +2A.
    #[test]
    fn v3_hw_mode_7_is_plus3() {
        let data = v2_header(55, 7);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::SpectrumPlus3);
    }

    /// Version 3 mode 3 is a 48K with an MGT interface, where version 2's
    /// mode 3 is a 128K. This reader used to read both as a 128K.
    #[test]
    fn v3_hw_mode_3_is_48k_with_mgt() {
        let data = v2_header(55, 3);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum48K);
    }

    #[test]
    fn v3_hw_mode_9_is_pentagon() {
        let data = v2_header(55, 9);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Pentagon128);
    }

    #[test]
    fn v3_hw_mode_10_is_scorpion() {
        let data = v2_header(55, 10);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Scorpion256);
    }

    #[test]
    fn v2_modified_128k_with_if1_restores_as_plus2() {
        let mut data = v2_header(23, 4);
        data[37] = 0x80;
        let snapshot = parse_z80(&data).expect("modified hardware header parses");
        assert_eq!(snapshot.model, SnapshotModel::SpectrumPlus2);
    }

    #[test]
    fn v3_hw_mode_12_is_plus2() {
        let data = v2_header(55, 12);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::SpectrumPlus2);
    }

    #[test]
    fn v3_hw_mode_13_is_plus2a() {
        let data = v2_header(55, 13);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::SpectrumPlus2A);
    }

    #[test]
    fn unknown_extension_length_is_rejected() {
        let err = parse_z80(&v2_header(25, 0)).expect_err("25 is not a defined extension length");
        assert!(err.contains("extension length 25"), "{err}");
    }

    /// A version 2 header (23 bytes) already holds the AY state at offsets
    /// 38 to 54, so a 128K saved as version 2 restores its sound chip. This
    /// reader used to ignore it below a 41-byte extension.
    #[test]
    fn v2_23_byte_extension_restores_ay_state() {
        let mut data = v2_header(23, 3);
        data[38] = 0x0E;
        for (index, byte) in data[39..55].iter_mut().enumerate() {
            *byte = 0x10 + u8::try_from(index).expect("sixteen registers");
        }
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.model, SnapshotModel::Spectrum128K);
        assert_eq!(snap.ay_register, 0x0E);
        assert_eq!(snap.ay_regs[0], 0x10);
        assert_eq!(snap.ay_regs[15], 0x1F);
    }

    #[test]
    fn v3_extension_55_bytes_reads_ay_regs_and_1ffd() {
        // ext_len = 55 (real-world v3 extension size). Both AY regs and
        // port_1ffd are decoded; pc and 7ffd live at their fixed offsets.
        let mut data = v2_header(55, 3);
        // PC at offset 32
        data[32] = 0x34;
        data[33] = 0x12;
        // port_7ffd at offset 35
        data[35] = 0x10;
        // ay_register
        data[38] = 0x05;
        // 16 ay_regs at 39..55
        for i in 0..16 {
            data[39 + i] = (i as u8) ^ 0xA5;
        }
        // port_1ffd at offset 86
        data[86] = 0xC3;

        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.pc, 0x1234);
        assert_eq!(snap.port_7ffd, 0x10);
        assert_eq!(snap.ay_register, 0x05);
        for (i, &value) in snap.ay_regs.iter().enumerate() {
            assert_eq!(value, (i as u8) ^ 0xA5);
        }
        assert_eq!(snap.port_1ffd, 0xC3);
    }

    // ---------------- v2/v3 page parsing ----------------

    #[test]
    fn v2_uncompressed_page_block_loads_full_16k() {
        // ext_len=23, then one block: len=0xFFFF (uncompressed flag), page=8
        let mut data = v2_header(23, 0);
        data.push(0xFF); // block_len lo
        data.push(0xFF); // block_len hi (== 0xFFFF)
        data.push(8); // page_num
        let mut payload = vec![0u8; 16384];
        payload[0] = 0x42;
        payload[16383] = 0xC3;
        data.extend(&payload);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.pages.len(), 1);
        assert_eq!(snap.pages[0].0, 8);
        assert_eq!(snap.pages[0].1[0], 0x42);
        assert_eq!(snap.pages[0].1[16383], 0xC3);
    }

    #[test]
    fn v2_snapshot_with_slt_data_restores_the_ram_page() {
        let mut data = v2_header(23, 0);
        data.extend([0xFF, 0xFF, 8]); // Uncompressed page at $4000.
        data.extend([0x42; 16384]);
        data.extend(b"\0\0\0SLT");
        data.extend(1u16.to_le_bytes()); // Level data.
        data.extend(3u16.to_le_bytes()); // Level number.
        data.extend(1u32.to_le_bytes()); // Payload length.
        data.extend([0; 8]); // End of table.
        data.push(0xA5); // Level payload.

        let snap = parse_z80(&data).expect("snapshot with SLT data");
        assert_eq!(snap.pages, vec![(8, vec![0x42; 16384])]);
    }

    #[test]
    fn v2_truncated_uncompressed_page_is_rejected() {
        let mut data = v2_header(23, 0);
        data.push(0xFF);
        data.push(0xFF);
        data.push(8);
        // Only 100 bytes of payload, not 16384.
        data.extend([0; 100]);
        let err = parse_z80(&data).expect_err("incomplete uncompressed block");
        assert!(err.contains("runs past the end of the file"), "{err}");
    }

    #[test]
    fn v2_compressed_page_block_decompresses() {
        // ext_len=23, then a compressed block.
        let mut data = v2_header(23, 0);
        // RLE: ED ED 03 0xAA — repeat 0xAA three times
        let mut body = vec![0xED, 0xED, 0x03, 0xAA];
        append_rle_fill(&mut body, 16384 - 3);
        append_compressed_page(&mut data, 8, &body);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.pages.len(), 1);
        let page = &snap.pages[0].1;
        assert_eq!(page[0], 0xAA);
        assert_eq!(page[1], 0xAA);
        assert_eq!(page[2], 0xAA);
        assert_eq!(page[3], 0x00);
    }

    #[test]
    fn v2_truncated_compressed_page_is_rejected() {
        // Block_len says 200 but file ends after only 50 bytes of payload.
        let mut data = v2_header(23, 0);
        data.push(200);
        data.push(0);
        data.push(8);
        data.extend([0; 50]);
        let err = parse_z80(&data).expect_err("incomplete compressed block");
        assert!(err.contains("runs past the end of the file"), "{err}");
    }

    #[test]
    fn v2_compressed_page_that_expands_to_three_bytes_is_rejected() {
        let mut data = v2_header(23, 0);
        append_compressed_page(&mut data, 8, &[0xED, 0xED, 0x03, 0xAA]);
        let err = parse_z80(&data).expect_err("decoded page must fill a bank");
        assert!(err.contains("page 8 decompresses to 3 bytes"), "{err}");
    }

    #[test]
    fn v2_two_compressed_pages_load_in_order() {
        let mut data = v2_header(23, 0);
        // First block: page 8 — RLE 0x11 four times
        let mut b1 = vec![0xED, 0xED, 0x04, 0x11];
        append_rle_fill(&mut b1, 16384 - 4);
        append_compressed_page(&mut data, 8, &b1);
        // Second block: page 5 — single literal then RLE
        let mut b2 = vec![0x99, 0xED, 0xED, 0x02, 0x88];
        append_rle_fill(&mut b2, 16384 - 3);
        append_compressed_page(&mut data, 5, &b2);
        let snap = parse_z80(&data).expect("the z80 fixture parses");
        assert_eq!(snap.pages.len(), 2);
        assert_eq!(snap.pages[0].0, 8);
        assert_eq!(snap.pages[0].1[0], 0x11);
        assert_eq!(snap.pages[0].1[3], 0x11);
        assert_eq!(snap.pages[1].0, 5);
        assert_eq!(snap.pages[1].1[0], 0x99);
        assert_eq!(snap.pages[1].1[1], 0x88);
        assert_eq!(snap.pages[1].1[2], 0x88);
    }
}
