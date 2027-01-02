//! `--autoload-tape`: types `CLOAD` and starts the tape, as a person would.
//!
//! The Aquarius can't start the recorder, so the tape has to start after the
//! ROM asks for it. The ROM then reads the tape at its own speed.

use emu198x_runtime_mattel_aquarius::{AquariusRuntime, TAPE_SLOT};
use emu198x_shell::launch::LaunchError;
use emu198x_shell::{
    ControlCommand, FamilyRuntime, HeadlessSession, InputEvent, MachineCore, MediaTransportAction,
    MediaTransportCommand,
};

/// How long to wait for each prompt. The opening screen takes the longest, at
/// about 600 frames.
const PROMPT_FRAMES: u32 = 1_200;
/// How long a key is held, and the gap after it.
const KEY_FRAMES: u32 = 5;
/// The ROM can show a prompt just before it starts to read the keyboard.
const SETTLE_FRAMES: u32 = 10;

type Session = HeadlessSession<AquariusRuntime>;

/// Starts BASIC, types `CLOAD`, and starts the tape that is in the recorder.
pub fn autoload_tape(runtime: AquariusRuntime) -> Result<AquariusRuntime, LaunchError> {
    let ticks = runtime.native_frame_ticks();
    let mut session = HeadlessSession::new(runtime, ticks);
    wait_for(&mut session, "RETURN key to start")?;
    press(&mut session, "return")?;
    wait_for(&mut session, "Ok")?;
    for key in ["c", "l", "o", "a", "d", "return"] {
        press(&mut session, key)?;
    }
    wait_for(&mut session, "RETURN key to start")?;
    press(&mut session, "return")?;
    let start = MediaTransportCommand::new(TAPE_SLOT, MediaTransportAction::Start);
    let mut runtime = session.into_machine();
    runtime
        .command(&ControlCommand::MediaTransport(start))
        .map_err(|err| failed(&err))?;
    Ok(runtime)
}

fn failed(reason: &impl ToString) -> LaunchError {
    LaunchError::Run(format!("--autoload-tape: {}", reason.to_string()))
}

fn press(session: &mut Session, key: &'static str) -> Result<(), LaunchError> {
    for pressed in [true, false] {
        session.queue_input(InputEvent::Key {
            name: key.into(),
            pressed,
        });
        session.run_frames(KEY_FRAMES).map_err(|err| failed(&err))?;
    }
    Ok(())
}

fn wait_for(session: &mut Session, text: &str) -> Result<(), LaunchError> {
    for _ in 0..PROMPT_FRAMES {
        if screen(session).contains(text) {
            session
                .run_frames(SETTLE_FRAMES)
                .map_err(|err| failed(&err))?;
            return Ok(());
        }
        session.run_frames(1).map_err(|err| failed(&err))?;
    }
    Err(failed(&format!("the screen never showed {text:?}")))
}

/// The characters on the screen, 40 to a row.
fn screen(session: &Session) -> String {
    let Some(machine) = session.machine().machine() else {
        return String::new();
    };
    (0x3000..0x33E8)
        .map(|address| char::from(machine.peek(address)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Aquarius;
    use emu198x_shell::launch::MachineApp;

    /// The ROM saves a program to a file's bytes, and a fresh machine loads and
    /// runs it.
    #[test]
    #[ignore = "FIXTURE: needs the Aquarius ROMs — run with --ignored"]
    fn a_saved_program_autoloads_and_runs() {
        let dir = std::env::temp_dir().join(format!("aquarius-tape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let path = dir.join("saved.caq");

        let app = Aquarius {
            save_tape: Some(path.clone()),
            ..Aquarius::default()
        };
        let mut session = start(app.build_runtime().expect("ROMs"));
        wait_for(&mut session, "RETURN key to start").expect("boots");
        press(&mut session, "return").expect("starts");
        wait_for(&mut session, "Ok").expect("BASIC");
        // 10 PRINT 6789-1, and CSAVE"A"
        for key in "1 0 p r i n t 6 7 8 9 - 1 return c s a v e".split(' ') {
            press(&mut session, key).expect("types");
        }
        quoted_a(&mut session);
        press(&mut session, "return").expect("types");
        wait_for(&mut session, "RETURN key to start").expect("prompt");
        press(&mut session, "return").expect("saves");
        session.run_frames(300).expect("saves");
        let mut session = HeadlessSession::new_with_query_provider(
            session.into_machine(),
            app.frame_ticks(),
            app.query_provider(),
        );
        app.after_run(&mut session).expect("writes the tape");

        let app = Aquarius {
            tape: Some(path),
            autoload_tape: true,
            ..Aquarius::default()
        };
        let mut session = start(app.build_runtime().expect("starts the tape"));
        wait_for(&mut session, "Found: ").expect("finds it");
        session.run_frames(300).expect("loads");
        for key in ["r", "u", "n", "return"] {
            press(&mut session, key).expect("types");
        }
        wait_for(&mut session, " 6788").expect("runs");
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    fn start(runtime: AquariusRuntime) -> Session {
        let ticks = runtime.native_frame_ticks();
        HeadlessSession::new(runtime, ticks)
    }

    /// Types `"A"`. A quotation mark is Shift and 2.
    fn quoted_a(session: &mut Session) {
        for pressed in [true, false] {
            session.queue_input(InputEvent::Key {
                name: "shift".into(),
                pressed,
            });
            if pressed {
                for key in ["2", "a", "2"] {
                    press(session, key).expect("types");
                }
            }
        }
    }
}
