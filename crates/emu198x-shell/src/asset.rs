//! Host-side asset loading helpers.
//!
//! Emulated machines should receive normalized raw media bytes. Archive
//! unpacking is therefore a host concern, not a runtime concern.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use thiserror::Error;
use zip::ZipArchive;

use crate::media::MediaKind;

/// One asset loaded from disk, optionally from inside one archive member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedAsset {
    /// The raw image bytes ready for runtime loading.
    pub bytes: Vec<u8>,
    /// The selected archive member path when the source was compressed.
    pub archive_member: Option<String>,
}

/// Error surfaced while loading one host-side asset.
#[derive(Debug, Error)]
pub enum AssetLoadError {
    /// One filesystem operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// One zip archive could not be parsed.
    #[error("archive {path} is not a valid zip file: {reason}")]
    InvalidZip {
        /// Archive path on disk.
        path: PathBuf,
        /// Parser failure note.
        reason: String,
    },

    /// The archive had no non-directory members.
    #[error("archive {path} does not contain any files")]
    EmptyArchive {
        /// Archive path on disk.
        path: PathBuf,
    },

    /// No suitable archive member matched the expected asset kind.
    #[error("archive {path} does not contain a loadable {expected}")]
    NoMatchingArchiveMember {
        /// Archive path on disk.
        path: PathBuf,
        /// Human-readable expected member description.
        expected: &'static str,
    },

    /// More than one suitable archive member was present and none could be
    /// chosen automatically. Select one by appending `#<name-or-index>` to the
    /// path (e.g. `roms.zip#poleposc` or `roms.zip#2`).
    #[error(
        "archive {path} contains multiple loadable {expected} entries; \
         select one with PATH#<name-or-index>: {members:?}"
    )]
    AmbiguousArchiveMembers {
        /// Archive path on disk.
        path: PathBuf,
        /// Human-readable expected member description.
        expected: &'static str,
        /// Matching member paths inside the archive.
        members: Vec<String>,
    },

    /// A `#<fragment>` selector matched no loadable member.
    #[error("archive {path} has no {expected} matching '#{fragment}'; candidates: {members:?}")]
    NoMemberMatchesFragment {
        /// Archive path on disk.
        path: PathBuf,
        /// Human-readable expected member description.
        expected: &'static str,
        /// The selector fragment that matched nothing.
        fragment: String,
        /// The loadable member paths available to choose from.
        members: Vec<String>,
    },
}

/// Reads one firmware asset from disk, expanding a zip archive when required.
///
/// # Errors
///
/// Returns an error if file I/O fails, the zip container is invalid, or the
/// archive does not contain exactly one firmware-like file.
pub fn read_firmware_asset(path: &Path) -> Result<LoadedAsset, AssetLoadError> {
    read_asset(path, "firmware image", &["rom", "bin"])
}

/// Reads one host-side source or program asset from disk, expanding a zip
/// archive when required.
///
/// # Errors
///
/// Returns an error if file I/O fails, the zip container is invalid, or the
/// archive does not contain exactly one `.bas`, `.prg`, `.t64`, `.d64`, or
/// `.p00` member. (Direct, non-zipped files skip the extension check, so the
/// numbered PC64 variants `.p01`, `.p02`, … load directly too.)
pub fn read_program_asset(path: &Path) -> Result<LoadedAsset, AssetLoadError> {
    read_asset(path, "program file", &["bas", "d64", "prg", "t64", "p00"])
}

/// Reads one media asset from disk, expanding a zip archive when required.
///
/// # Errors
///
/// Returns an error if file I/O fails, the zip container is invalid, or the
/// archive does not contain exactly one image compatible with the media kind.
pub fn read_media_asset(path: &Path, kind: MediaKind) -> Result<LoadedAsset, AssetLoadError> {
    let (expected, extensions) = archive_match_rules(kind);
    read_asset(path, expected, extensions)
}

fn read_asset(
    path: &Path,
    expected: &'static str,
    extensions: &[&str],
) -> Result<LoadedAsset, AssetLoadError> {
    let (path, member) = split_member_fragment(path);
    if !is_zip_path(&path) {
        return Ok(LoadedAsset {
            bytes: fs::read(&path)?,
            archive_member: None,
        });
    }

    read_zip_asset(&path, expected, extensions, member.as_deref())
}

/// Splits a trailing `#<fragment>` member selector off a `*.zip` path, e.g.
/// `roms.zip#poleposc` → (`roms.zip`, `Some("poleposc")`). Only `.zip` bases
/// are split, so ordinary paths containing `#` are left intact.
fn split_member_fragment(path: &Path) -> (PathBuf, Option<String>) {
    if let Some(text) = path.to_str()
        && let Some(hash) = text.rfind('#')
    {
        let (base, fragment) = (&text[..hash], &text[hash + 1..]);
        let base_is_zip = Path::new(base)
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if base_is_zip && !fragment.is_empty() {
            return (PathBuf::from(base), Some(fragment.to_owned()));
        }
    }
    (path.to_path_buf(), None)
}

fn read_zip_asset(
    path: &Path,
    expected: &'static str,
    extensions: &[&str],
    member: Option<&str>,
) -> Result<LoadedAsset, AssetLoadError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|reason| AssetLoadError::InvalidZip {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    })?;

    let mut file_count = 0usize;
    let mut matches = Vec::new();

    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|reason| AssetLoadError::InvalidZip {
                path: path.to_path_buf(),
                reason: reason.to_string(),
            })?;
        if entry.is_dir() {
            continue;
        }

        file_count += 1;
        let name = entry
            .name()
            .map_err(|reason| AssetLoadError::InvalidZip {
                path: path.to_path_buf(),
                reason: reason.to_string(),
            })?
            .into_owned();
        if entry_name_matches(&name, extensions) {
            matches.push((index, name));
        }
    }

    if file_count == 0 {
        return Err(AssetLoadError::EmptyArchive {
            path: path.to_path_buf(),
        });
    }
    if matches.is_empty() {
        return Err(AssetLoadError::NoMatchingArchiveMember {
            path: path.to_path_buf(),
            expected,
        });
    }

    // Deterministic order so a `#<index>` selector is stable; this also sorts a
    // merged MAME set's root parent ahead of its `clonename/…` subdir clones.
    matches.sort_by(|a, b| a.1.cmp(&b.1));
    let names = || matches.iter().map(|(_, name)| name.clone()).collect();

    let chosen = if let Some(fragment) = member {
        match select_by_fragment(&matches, fragment) {
            FragmentMatch::One(index) => index,
            FragmentMatch::None => {
                return Err(AssetLoadError::NoMemberMatchesFragment {
                    path: path.to_path_buf(),
                    expected,
                    fragment: fragment.to_owned(),
                    members: names(),
                });
            }
            FragmentMatch::Ambiguous(members) => {
                return Err(AssetLoadError::AmbiguousArchiveMembers {
                    path: path.to_path_buf(),
                    expected,
                    members,
                });
            }
        }
    } else if matches.len() == 1 {
        0
    } else {
        // No selector: prefer the single archive-root member (in a merged MAME
        // set that is the parent; clones live in `clonename/…` subdirs).
        let roots: Vec<usize> = (0..matches.len())
            .filter(|&i| !matches[i].1.contains('/'))
            .collect();
        match roots.as_slice() {
            [only] => *only,
            _ => {
                return Err(AssetLoadError::AmbiguousArchiveMembers {
                    path: path.to_path_buf(),
                    expected,
                    members: names(),
                });
            }
        }
    };

    let (index, member_name) = matches[chosen].clone();
    let mut entry = archive
        .by_index(index)
        .map_err(|reason| AssetLoadError::InvalidZip {
            path: path.to_path_buf(),
            reason: reason.to_string(),
        })?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;

    Ok(LoadedAsset {
        bytes,
        archive_member: Some(member_name),
    })
}

/// Outcome of resolving a `#<fragment>` selector against the matched members.
enum FragmentMatch {
    /// Exactly one member resolved, at this index into the sorted matches.
    One(usize),
    /// The fragment matched nothing.
    None,
    /// The fragment matched several members.
    Ambiguous(Vec<String>),
}

/// Resolves a selector fragment: a bare integer is an index into the sorted
/// matches; otherwise a case-insensitive substring of the member path (so a
/// MAME clone's short name like `poleposc`, or a descriptive `tron`/`pal`,
/// selects it).
fn select_by_fragment(matches: &[(usize, String)], fragment: &str) -> FragmentMatch {
    if let Ok(index) = fragment.parse::<usize>() {
        return if index < matches.len() {
            FragmentMatch::One(index)
        } else {
            FragmentMatch::None
        };
    }
    let needle = fragment.to_ascii_lowercase();
    let hits: Vec<usize> = (0..matches.len())
        .filter(|&i| matches[i].1.to_ascii_lowercase().contains(&needle))
        .collect();
    match hits.as_slice() {
        [] => FragmentMatch::None,
        [one] => FragmentMatch::One(*one),
        _ => FragmentMatch::Ambiguous(hits.iter().map(|&i| matches[i].1.clone()).collect()),
    }
}

fn is_zip_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

fn entry_name_matches(name: &str, extensions: &[&str]) -> bool {
    Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| {
            extensions
                .iter()
                .any(|expected| ext.eq_ignore_ascii_case(expected))
        })
}

fn archive_match_rules(kind: MediaKind) -> (&'static str, &'static [&'static str]) {
    match kind {
        MediaKind::Tape => ("tape image", &["cas", "csw", "pzx", "tap", "tzx"]),
        MediaKind::Disk => (
            "disk image",
            &[
                "adf", "atr", "d64", "d71", "d81", "dsk", "g64", "ipf", "nib", "trd", "vdk", "woz",
            ],
        ),
        MediaKind::Cartridge => (
            "cartridge image",
            &[
                "a26", "a52", "a78", "bin", "car", "crt", "dgn", "gb", "gbc", "md", "nes", "rom",
            ],
        ),
        MediaKind::Optical => ("optical image", &["bin", "ccd", "chd", "cue", "img", "iso"]),
        MediaKind::Snapshot => ("snapshot image", &["pak", "pst", "sna", "szx", "z80"]),
        MediaKind::Program => ("program image", &["bin"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Cursor, Write};

    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    fn write_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, bytes) in entries {
                writer
                    .start_file(*name, options)
                    .expect("zip test entry should start");
                writer
                    .write_all(bytes)
                    .expect("zip test entry should write");
            }
            writer.finish().expect("zip test archive should finish");
        }
        cursor.into_inner()
    }

    fn temp_path(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "emu198x-shell-asset-{}-{suffix}",
            std::process::id()
        ))
    }

    #[test]
    fn read_media_asset_extracts_matching_member_from_zip() {
        let path = temp_path("media.zip");
        let zip = write_zip(&[
            ("manual.txt", b"not media"),
            ("Manic Miner.tzx", b"ZXTape!\x1A\x01"),
        ]);
        fs::write(&path, zip).expect("zip test fixture should write");

        let loaded = read_media_asset(&path, MediaKind::Tape)
            .expect("zip tape asset should extract one tzx member");

        assert_eq!(loaded.bytes, b"ZXTape!\x1A\x01");
        assert_eq!(loaded.archive_member.as_deref(), Some("Manic Miner.tzx"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_media_asset_extracts_spectrum_tape_and_disk_from_zip() {
        let tape = b"PZXT\x02\x00\x00\x00\x01\x00";
        let disk = [0x42; 256];
        for (kind, name, bytes) in [
            (MediaKind::Tape, "replay.PZX", tape.as_slice()),
            (
                MediaKind::Tape,
                "replay.CSW",
                b"Compressed Square Wave\x1a".as_slice(),
            ),
            (MediaKind::Disk, "replay.TRD", disk.as_slice()),
        ] {
            let path = temp_path(&format!("{name}.zip"));
            fs::write(&path, write_zip(&[("readme.txt", b"notes"), (name, bytes)]))
                .expect("archive fixture should write");

            let loaded = read_media_asset(&path, kind).expect("extract Spectrum media");
            assert_eq!(loaded.bytes, bytes);
            assert_eq!(loaded.archive_member.as_deref(), Some(name));
            fs::remove_file(path).expect("remove archive fixture");
        }
    }

    #[test]
    fn read_media_asset_preserves_utf8_member_names() {
        let path = temp_path("utf8.zip");
        let name = "Jeux/Évasion.tzx";
        fs::write(&path, write_zip(&[(name, b"tape")])).expect("UTF-8 fixture should write");

        let loaded = read_media_asset(&path, MediaKind::Tape)
            .expect("UTF-8 member should load without changing its name");
        assert_eq!(loaded.bytes, b"tape");
        assert_eq!(loaded.archive_member.as_deref(), Some(name));

        fs::remove_file(path).expect("UTF-8 fixture should be removed");
    }

    #[test]
    fn read_media_asset_decodes_cp437_member_names() {
        let path = temp_path("cp437.zip");
        let mut bytes = write_zip(&[("xvasion.tzx", b"tape")]);
        // Replace the name in both headers with CP437 é (0x82). Keeping the
        // byte length and file data unchanged leaves the archive valid.
        let offsets: Vec<_> = bytes
            .windows(b"xvasion.tzx".len())
            .enumerate()
            .filter_map(|(offset, name)| (name == b"xvasion.tzx").then_some(offset))
            .collect();
        assert_eq!(offsets.len(), 2, "local and central names must both change");
        for offset in offsets {
            bytes[offset] = 0x82;
        }
        fs::write(&path, bytes).expect("CP437 fixture should write");

        let loaded =
            read_media_asset(&path, MediaKind::Tape).expect("legacy CP437 member should load");
        assert_eq!(loaded.bytes, b"tape");
        assert_eq!(loaded.archive_member.as_deref(), Some("évasion.tzx"));

        fs::remove_file(path).expect("CP437 fixture should be removed");
    }

    #[test]
    fn read_media_asset_extracts_a26_cartridge_from_zip() {
        // TOSEC distributes Atari 2600 carts zipped with the `.a26` extension;
        // the cartridge match rules must recognise it.
        let path = temp_path("cart-a26.zip");
        let zip = write_zip(&[("scans.txt", b"not a rom"), ("Combat.a26", &[0xEA; 2048])]);
        fs::write(&path, zip).expect("zip test fixture should write");

        let loaded = read_media_asset(&path, MediaKind::Cartridge)
            .expect("zip cartridge asset should extract the .a26 member");

        assert_eq!(loaded.bytes.len(), 2048);
        assert_eq!(loaded.archive_member.as_deref(), Some("Combat.a26"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_media_asset_extracts_dragon_pak_snapshot() {
        let path = temp_path("snapshot.zip");
        let zip = write_zip(&[("manual.txt", b"not media"), ("game.pak", &[0x35, 0x7f])]);
        fs::write(&path, zip).expect("zip test fixture should write");

        let loaded = read_media_asset(&path, MediaKind::Snapshot)
            .expect("zip snapshot asset should extract one PAK member");

        assert_eq!(loaded.bytes, vec![0x35, 0x7f]);
        assert_eq!(loaded.archive_member.as_deref(), Some("game.pak"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_media_asset_rejects_ambiguous_zip_members() {
        let path = temp_path("ambiguous.zip");
        let zip = write_zip(&[("a.tap", b"a"), ("b.tzx", b"b")]);
        fs::write(&path, zip).expect("zip test fixture should write");

        let error =
            read_media_asset(&path, MediaKind::Tape).expect_err("multiple tape members must fail");

        assert!(matches!(
            error,
            AssetLoadError::AmbiguousArchiveMembers { .. }
        ));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_firmware_asset_reads_plain_file() {
        let path = temp_path("48.rom");
        fs::write(&path, [0x01, 0x02, 0x03]).expect("firmware fixture should write");

        let loaded = read_firmware_asset(&path).expect("plain firmware file should read directly");

        assert_eq!(loaded.bytes, vec![0x01, 0x02, 0x03]);
        assert_eq!(loaded.archive_member, None);

        let _ = fs::remove_file(path);
    }

    /// A merged MAME software-list zip: the parent ROM at the archive root and
    /// clones in `clonename/…` subdirs. Mirrors the real `a2600/polepos.zip`.
    fn merged_software_list_zip() -> Vec<u8> {
        write_zip(&[
            ("pole position (cx2694).bin", &[0xA0; 32]),
            ("polepos1/pole position [a].bin", &[0xA1; 32]),
            ("poleposc/pole position (cce).bin", &[0xCC; 32]),
            ("polepost/pole position (tron).bin", &[0x70; 32]),
        ])
    }

    #[test]
    fn merged_zip_loads_the_root_parent_by_default() {
        let path = temp_path("merged.zip");
        fs::write(&path, merged_software_list_zip()).expect("fixture writes");

        let loaded = read_media_asset(&path, MediaKind::Cartridge)
            .expect("the single root member (parent) loads with no selector");
        assert_eq!(loaded.bytes[0], 0xA0);
        assert_eq!(
            loaded.archive_member.as_deref(),
            Some("pole position (cx2694).bin")
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn member_fragment_selects_a_clone_by_short_name() {
        let path = temp_path("merged-name.zip");
        fs::write(&path, merged_software_list_zip()).expect("fixture writes");
        let selector = PathBuf::from(format!("{}#poleposc", path.display()));

        let loaded = read_media_asset(&selector, MediaKind::Cartridge)
            .expect("clone subdir short name selects it");
        assert_eq!(loaded.bytes[0], 0xCC);

        // A descriptive substring works too.
        let selector = PathBuf::from(format!("{}#tron", path.display()));
        let loaded = read_media_asset(&selector, MediaKind::Cartridge)
            .expect("descriptive substring selects");
        assert_eq!(loaded.bytes[0], 0x70);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn member_fragment_selects_by_index() {
        let path = temp_path("merged-index.zip");
        fs::write(&path, merged_software_list_zip()).expect("fixture writes");
        // Sorted order puts the space-prefixed root parent first (#0).
        let selector = PathBuf::from(format!("{}#0", path.display()));

        let loaded = read_media_asset(&selector, MediaKind::Cartridge).expect("index selects");
        assert_eq!(loaded.bytes[0], 0xA0);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn member_fragment_miss_is_reported_with_candidates() {
        let path = temp_path("merged-miss.zip");
        fs::write(&path, merged_software_list_zip()).expect("fixture writes");
        let selector = PathBuf::from(format!("{}#nonesuch", path.display()));

        let error = read_media_asset(&selector, MediaKind::Cartridge)
            .expect_err("a fragment matching nothing fails");
        assert!(matches!(
            error,
            AssetLoadError::NoMemberMatchesFragment { .. }
        ));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn multiple_root_members_stay_ambiguous() {
        // Two members both at the archive root, no selector: nothing to prefer.
        let path = temp_path("multi-root.zip");
        let zip = write_zip(&[("a.bin", &[0x01; 16]), ("b.bin", &[0x02; 16])]);
        fs::write(&path, zip).expect("fixture writes");

        let error = read_media_asset(&path, MediaKind::Cartridge)
            .expect_err("two root members are ambiguous");
        assert!(matches!(
            error,
            AssetLoadError::AmbiguousArchiveMembers { .. }
        ));

        let _ = fs::remove_file(path);
    }
}
