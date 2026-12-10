//! Spectrum-family direct-to-RAM BASIC loader.
//!
//! Pokes a tokenised BASIC program at `PROG` and patches the system
//! variables that track program, variables and workspace boundaries.
//! The stock editors share the clean-boot program layout. They differ in
//! how they start and how the ROM accepts the RUN command.

use emu198x_shell::{
    HeadlessSession, MachineCore, MachineTime, SessionDriver, SessionError, SessionQueryProvider,
};
use format198x_sinclair_zx_spectrum_bas::BasicProgram;
use thiserror::Error;

use crate::SpectrumLiveAccess;
use crate::autoload::{
    BootMenu, decoded_prompt_line, screen_text_line, tap_key, tap_shift_combo, wait_for_boot_menu,
    wait_for_prompt_line,
};
use crate::profiles::Model;

/// Default frame budget used to wait for the ROM boot banner before
/// installing the program. Mirrors the autoload-tape default so script
/// authors can use the same value across both helpers.
pub const DEFAULT_BASIC_LOADER_BOOT_FRAMES: u32 = 250;

/// Frames spent letting the interpreter execute `RUN` after the keyword
/// has been typed. Long enough for the editor to accept the command and the
/// first interpreted statement to draw to the screen.
const RUN_SETTLE_FRAMES: u32 = 30;

/// Standard 48K BASIC program area start, derived by the boot ROM and
/// pointed at by the `PROG` system variable on a clean boot.
const PROG_ADDR: u16 = 0x5CCB;

/// Bytes written immediately after the tokenised program: `$80` ends
/// the variables area, `$0D` terminates the empty edit line, and the
/// final `$80` marks the workspace boundary.
const TRAILING_BYTES: [u8; 3] = [0x80, 0x0D, 0x80];

const VARS_SYSVAR: u16 = 0x5C4B;
const E_LINE_SYSVAR: u16 = 0x5C59;
const K_CUR_SYSVAR: u16 = 0x5C5B;
const WORKSP_SYSVAR: u16 = 0x5C61;
const STKBOT_SYSVAR: u16 = 0x5C63;
const STKEND_SYSVAR: u16 = 0x5C65;

/// Maximum tokenised program size that fits below the BASIC stacks on
/// a vanilla 48K. Leaves a generous safety margin for the calculator
/// and GOSUB stacks which grow downward from `RAMTOP`.
const MAX_PROGRAM_BYTES: usize = 0x9000;

/// Result of installing one BASIC program in RAM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadBasicResult {
    /// Tokenised program length in bytes.
    pub program_bytes: u16,
    /// Final value written into the `VARS` system variable.
    pub vars_addr: u16,
    /// Final value written into the `E_LINE` system variable.
    pub e_line_addr: u16,
    /// Whether the helper drove the editor to `RUN` the program.
    pub ran: bool,
    /// Machine time reached after the helper completed.
    pub reached: MachineTime,
}

/// Failure surfaced by the BASIC loader.
#[derive(Debug, Error)]
pub enum LoadBasicError {
    /// One headless-session operation failed.
    #[error(transparent)]
    Session(#[from] SessionError),

    /// The supplied tokenised program is empty.
    #[error("BASIC program is empty")]
    EmptyProgram,

    /// The tokenised program would not fit in the 48K BASIC area.
    #[error("BASIC program is {actual} bytes; maximum supported is {limit}")]
    ProgramTooLarge {
        /// Actual program size in bytes.
        actual: usize,
        /// Maximum supported size for the helper.
        limit: usize,
    },

    /// The ROM editor did not reach the expected prompt.
    #[error("BASIC prompt was not ready; observed {line:?}")]
    PromptNotReady {
        /// Decoded row-23 text observed when the check failed.
        line: String,
    },
}

/// Installs a tokenised BASIC program in RAM and (optionally) RUNs it.
///
/// Opens the stock ROM editor, installs the program and updates the
/// interpreter's program and workspace pointers. On the 128K, +2, +2A,
/// +2B and +3, selects the native editor and spells RUN as a word. The
/// keyword editor enters RUN with the R shortcut.
///
/// # Errors
///
/// Returns [`LoadBasicError::EmptyProgram`] for empty input,
/// [`LoadBasicError::ProgramTooLarge`] when the program overflows the
/// 48K BASIC area, [`LoadBasicError::PromptNotReady`] when the editor
/// is not ready, or wraps a [`SessionError`] for boot-wait
/// or input failures.
pub fn load_basic_program<R, Q>(
    session: &mut HeadlessSession<R, Q>,
    program: &BasicProgram,
    run: bool,
    max_boot_frames: u32,
) -> Result<LoadBasicResult, LoadBasicError>
where
    R: MachineCore + SpectrumLiveAccess,
    Q: SessionQueryProvider<R>,
{
    let native_editor = [
        Model::Spectrum128KPal,
        Model::SpectrumPlus2,
        Model::SpectrumPlus2A,
        Model::SpectrumPlus2B,
        Model::SpectrumPlus3,
    ]
    .iter()
    .any(|model| model.profile_id() == session.machine().profile().profile_id.as_str());
    load_basic_program_in_editor(
        session,
        program,
        run,
        max_boot_frames,
        native_editor,
        |session, addr, byte| session.machine_mut().write_byte(addr, byte),
    )
}

/// Installs BASIC into the 48K editor through a driver with direct RAM access.
/// The writer must update the same machine that the driver runs and queries.
/// This keeps browser and native hosts on the same ROM boot and RUN path.
///
/// # Errors
/// Returns the same validation, boot and prompt errors as [`load_basic_program`].
pub fn load_basic_program_with_writer<D: SessionDriver>(
    session: &mut D,
    program: &BasicProgram,
    run: bool,
    max_boot_frames: u32,
    write: impl FnMut(&mut D, u16, u8),
) -> Result<LoadBasicResult, LoadBasicError> {
    load_basic_program_in_editor(session, program, run, max_boot_frames, false, write)
}

fn load_basic_program_in_editor<D: SessionDriver>(
    session: &mut D,
    program: &BasicProgram,
    run: bool,
    max_boot_frames: u32,
    native_editor: bool,
    mut write: impl FnMut(&mut D, u16, u8),
) -> Result<LoadBasicResult, LoadBasicError> {
    if program.bytes.is_empty() {
        return Err(LoadBasicError::EmptyProgram);
    }
    if program.bytes.len() > MAX_PROGRAM_BYTES {
        return Err(LoadBasicError::ProgramTooLarge {
            actual: program.bytes.len(),
            limit: MAX_PROGRAM_BYTES,
        });
    }
    let program_len = program.bytes.len() as u16;

    let _ = session.wait_for_boot(max_boot_frames)?;

    if native_editor {
        open_native_editor(session)?;
    } else {
        // ENTER clears the classic copyright banner. Wait for the cursor
        // to be repainted before installing the program (#1413).
        if decoded_prompt_line(session)?.trim_end() != "K" {
            tap_key(session, "enter")?;
        }
        let prompt = wait_for_prompt_line(session)?;
        if prompt.trim_end() != "K" {
            return Err(LoadBasicError::PromptNotReady { line: prompt });
        }
    }

    for (i, byte) in program
        .bytes
        .iter()
        .chain(TRAILING_BYTES.iter())
        .enumerate()
    {
        write(session, PROG_ADDR + i as u16, *byte);
    }

    let trail_addr = PROG_ADDR.saturating_add(program_len);
    let vars = trail_addr;
    let e_line = vars.saturating_add(1);
    let worksp = e_line.saturating_add(2);

    // Keep the edit cursor with the relocated empty edit line; leaving it at
    // its boot address would make the next key overwrite the program header.
    for (addr, value) in [
        (VARS_SYSVAR, vars),
        (E_LINE_SYSVAR, e_line),
        (K_CUR_SYSVAR, e_line),
        (WORKSP_SYSVAR, worksp),
        (STKBOT_SYSVAR, worksp),
        (STKEND_SYSVAR, worksp),
    ] {
        let [low, high] = value.to_le_bytes();
        write(session, addr, low);
        write(session, addr + 1, high);
    }

    let ran = if run {
        tap_key(session, "r")?;
        if native_editor {
            tap_key(session, "u")?;
            tap_key(session, "n")?;
        }
        tap_key(session, "enter")?;
        session.run_frames(RUN_SETTLE_FRAMES)?;
        true
    } else {
        false
    };

    Ok(LoadBasicResult {
        program_bytes: program_len,
        vars_addr: vars,
        e_line_addr: e_line,
        ran,
        reached: session.time(),
    })
}

/// The stock native editor occupies the second menu entry and identifies
/// itself in the status bar on row 21. The +2A, +2B and +3 call it +3 BASIC.
fn open_native_editor<D: SessionDriver>(session: &mut D) -> Result<(), LoadBasicError> {
    const STATUS_ROW: usize = 21;
    const EDITOR_WAIT_FRAMES: u32 = 200;

    if wait_for_boot_menu(session)? != Some(BootMenu::TapeLoader) {
        return Err(LoadBasicError::PromptNotReady {
            line: decoded_prompt_line(session)?,
        });
    }
    tap_shift_combo(session, "caps", "6")?;
    tap_key(session, "enter")?;

    for _ in 0..EDITOR_WAIT_FRAMES {
        let status = screen_text_line(session, STATUS_ROW)?;
        if status.starts_with("128 BASIC ") || status.starts_with("+3 BASIC ") {
            // The status bar is visible before the editor accepts commands.
            // Stock 128K firmware still dropped the first key after 16
            // frames, and accepted it after 24 in the cold-boot replay.
            session.run_frames(35)?;
            return Ok(());
        }
        session.run_frames(1)?;
    }
    Err(LoadBasicError::PromptNotReady {
        line: screen_text_line(session, STATUS_ROW)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpectrumIssue3Ram48kRuntime;
    use crate::runtime::SpectrumMachine;
    use emu198x_shell::{FirmwareImage, FirmwareSet, QueryResult};
    use serde_json::json;

    fn loaded_runtime() -> SpectrumIssue3Ram48kRuntime {
        let mut firmware = FirmwareSet::new();
        firmware.push(FirmwareImage::new(
            "sinclair-zx-spectrum-48k-rom",
            &[0; 16 * 1024],
        ));
        SpectrumIssue3Ram48kRuntime::from_firmware(&firmware).expect("dummy firmware should boot")
    }

    /// Provider that reports a detected boot status and a row-23 K
    /// prompt — drives the loader's success path without needing a
    /// real ROM.
    struct ReadyPromptProvider;

    impl SessionQueryProvider<SpectrumIssue3Ram48kRuntime> for ReadyPromptProvider {
        fn query_paths(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            _prefix: Option<&str>,
        ) -> Vec<String> {
            vec![
                "boot.detected".to_owned(),
                "boot.reason".to_owned(),
                "boot.row".to_owned(),
                "screen.text.lines".to_owned(),
            ]
        }

        fn query(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            path: &str,
        ) -> Result<Option<QueryResult>, emu198x_shell::QueryError> {
            let value = match path {
                "boot.detected" => json!(true),
                "boot.reason" => json!("found copyright banner on row 23"),
                "boot.row" => json!(23),
                "screen.text.lines" => {
                    let mut lines = vec![" ".repeat(32); 24];
                    lines[23] = "K                               ".to_owned();
                    json!(lines)
                }
                _ => return Ok(None),
            };
            Ok(Some(QueryResult {
                path: path.to_owned(),
                value,
            }))
        }
    }

    #[test]
    fn empty_program_is_rejected() {
        let runtime = loaded_runtime();
        let mut session = HeadlessSession::new_with_query_provider(runtime, 1, ReadyPromptProvider);
        let program = BasicProgram { bytes: Vec::new() };
        let err = load_basic_program(
            &mut session,
            &program,
            false,
            DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .expect_err("empty program should be rejected");
        assert!(matches!(err, LoadBasicError::EmptyProgram));
    }

    #[test]
    fn oversized_program_is_rejected() {
        let runtime = loaded_runtime();
        let mut session = HeadlessSession::new_with_query_provider(runtime, 1, ReadyPromptProvider);
        let program = BasicProgram {
            bytes: vec![0u8; MAX_PROGRAM_BYTES + 1],
        };
        let err = load_basic_program(
            &mut session,
            &program,
            false,
            DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .expect_err("oversized program should be rejected");
        assert!(matches!(err, LoadBasicError::ProgramTooLarge { .. }));
    }

    #[test]
    fn poke_writes_program_bytes_and_updates_system_variables() {
        // Use a fake-ROM runtime; we only need the memory bus to be
        // wired up, not the full BASIC ROM, because we're verifying
        // the address-level behaviour rather than actual interpretation.
        let runtime = loaded_runtime();
        let mut session = HeadlessSession::new_with_query_provider(runtime, 1, ReadyPromptProvider);

        let program = BasicProgram {
            bytes: vec![0xAA, 0xBB, 0xCC, 0xDD],
        };
        let result = load_basic_program(
            &mut session,
            &program,
            false,
            DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .expect("loader should succeed");

        assert_eq!(result.program_bytes, 4);
        assert_eq!(result.vars_addr, PROG_ADDR + 4);
        assert_eq!(result.e_line_addr, PROG_ADDR + 5);
        assert!(!result.ran);

        // Read back the four poked bytes.
        let machine = session.machine().machine();
        for (i, expected) in program.bytes.iter().enumerate() {
            assert_eq!(machine.read_byte(PROG_ADDR + i as u16), *expected);
        }
        // Trailing markers.
        assert_eq!(machine.read_byte(PROG_ADDR + 4), 0x80);
        assert_eq!(machine.read_byte(PROG_ADDR + 5), 0x0D);
        assert_eq!(machine.read_byte(PROG_ADDR + 6), 0x80);

        // System variables written little-endian.
        let read_word = |addr: u16| -> u16 {
            u16::from(machine.read_byte(addr)) | (u16::from(machine.read_byte(addr + 1)) << 8)
        };
        assert_eq!(read_word(VARS_SYSVAR), PROG_ADDR + 4);
        assert_eq!(read_word(E_LINE_SYSVAR), PROG_ADDR + 5);
        assert_eq!(read_word(WORKSP_SYSVAR), PROG_ADDR + 7);
        assert_eq!(read_word(STKBOT_SYSVAR), PROG_ADDR + 7);
        assert_eq!(read_word(STKEND_SYSVAR), PROG_ADDR + 7);
    }

    /// Provider returning a non-K prompt — drives the PromptNotReady arm.
    struct StuckPromptProvider;

    impl SessionQueryProvider<SpectrumIssue3Ram48kRuntime> for StuckPromptProvider {
        fn query_paths(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            _prefix: Option<&str>,
        ) -> Vec<String> {
            vec!["boot.detected".to_owned(), "screen.text.lines".to_owned()]
        }

        fn query(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            path: &str,
        ) -> Result<Option<QueryResult>, emu198x_shell::QueryError> {
            let value = match path {
                "boot.detected" => json!(true),
                "screen.text.lines" => {
                    let lines = vec!["X".repeat(32); 24];
                    json!(lines)
                }
                _ => return Ok(None),
            };
            Ok(Some(QueryResult {
                path: path.to_owned(),
                value,
            }))
        }
    }

    #[test]
    fn loader_refuses_to_poke_when_prompt_is_not_ready() {
        let runtime = loaded_runtime();
        let mut session = HeadlessSession::new_with_query_provider(runtime, 1, StuckPromptProvider);
        let program = BasicProgram {
            bytes: vec![0x00, 0x0A, 0x02, 0x00, 0xFB, 0x0D],
        };
        let err = load_basic_program(
            &mut session,
            &program,
            false,
            DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .expect_err("loader must refuse to type into a non-K prompt");
        match err {
            LoadBasicError::PromptNotReady { line } => assert!(line.starts_with('X')),
            other => panic!("expected PromptNotReady, got {other:?}"),
        }
    }

    /// Provider that repaints row 23 the way the real ROM does: the
    /// copyright banner, then a gap of blank rows while the ROM clears
    /// and redraws the edit line, then the `K` cursor.
    ///
    /// `ReadyPromptProvider` reports `K` from the very first read, which
    /// is why the existing tests passed while the loader was broken on
    /// every real 48K boot (#1413).
    struct RepaintingPromptProvider {
        reads: std::cell::Cell<usize>,
    }

    impl RepaintingPromptProvider {
        /// Row-23 reads that come back before the cursor is drawn.
        const BLANK_READS: usize = 4;

        fn new() -> Self {
            Self {
                reads: std::cell::Cell::new(0),
            }
        }
    }

    impl SessionQueryProvider<SpectrumIssue3Ram48kRuntime> for RepaintingPromptProvider {
        fn query_paths(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            _prefix: Option<&str>,
        ) -> Vec<String> {
            vec!["boot.detected".to_owned(), "screen.text.lines".to_owned()]
        }

        fn query(
            &self,
            _machine: &SpectrumIssue3Ram48kRuntime,
            path: &str,
        ) -> Result<Option<QueryResult>, emu198x_shell::QueryError> {
            let value = match path {
                "boot.detected" => json!(true),
                "screen.text.lines" => {
                    let seen = self.reads.get();
                    self.reads.set(seen + 1);
                    let row23 = if seen == 0 {
                        // wait_for_boot returns on the banner.
                        format!("{:<32}", "\u{a9} 1982 Sinclair Research Ltd")
                    } else if seen <= Self::BLANK_READS {
                        // Cleared, not yet repainted. This is the state
                        // the loader used to sample exactly once.
                        " ".repeat(32)
                    } else {
                        format!("{:<32}", "K")
                    };
                    let mut lines = vec![" ".repeat(32); 24];
                    lines[23] = row23;
                    json!(lines)
                }
                _ => return Ok(None),
            };
            Ok(Some(QueryResult {
                path: path.to_owned(),
                value,
            }))
        }
    }

    #[test]
    fn the_prompt_is_waited_for_rather_than_sampled_once() {
        let runtime = loaded_runtime();
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, 1, RepaintingPromptProvider::new());
        let program = BasicProgram {
            bytes: vec![0x00, 0x0A, 0x02, 0x00, 0xFB, 0x0D],
        };

        let result = load_basic_program(
            &mut session,
            &program,
            false,
            DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .expect("loader must wait for the cursor instead of failing on the repaint gap");

        assert_eq!(result.program_bytes, 6);
    }
}
