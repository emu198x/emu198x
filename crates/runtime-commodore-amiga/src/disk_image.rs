//! Opening the floppy images this runtime takes.

use emu198x_peripheral_commodore_amiga_floppy::Adf;
use format198x_commodore_amiga_dms::{Archive, is_dms};

/// A floppy image, ready for a drive.
pub struct FloppyImage {
    /// The disk.
    pub adf: Adf,
    /// Its bytes as an ADF, whatever it was opened from.
    pub bytes: Vec<u8>,
}

/// Opens an ADF, or the disk inside a DMS archive. An archive is known by how it starts, so
/// its name doesn't matter.
///
/// An archive may hold part of a disk, because large ones were often sent in two halves. The
/// rest of the disk is then blank. The second half alone can't start, so it is refused.
///
/// # Errors
///
/// Returns the reason to show when the image isn't one of these, or is damaged.
pub fn open_floppy(bytes: Vec<u8>) -> Result<FloppyImage, String> {
    let bytes = if is_dms(&bytes) {
        let archive = Archive::read(&bytes).map_err(|why| format!("DMS archive: {why}"))?;
        if archive.missing.contains(&0) {
            return Err(
                "DMS archive: it holds only a later part of the disk, without the start".into(),
            );
        }
        archive.disk
    } else {
        bytes
    };
    let adf = Adf::from_bytes(bytes.clone()).map_err(|why| why.to_string())?;
    Ok(FloppyImage { adf, bytes })
}
