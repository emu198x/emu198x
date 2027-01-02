//! A printer in the parallel port, from a guest program to the host's file.

#[path = "../../common-commodore-amiga-ocs/tests/support/parallel_guest.rs"]
mod parallel_guest;

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use emu198x_shell::{DebugTarget, FamilyRuntime, HeadlessSession, MachineCore, ResetKind};
use parallel_guest::{SENT, rom};
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model, PrinterOutput};

const CIA_B_PRA: u32 = 0x00BF_D000;
const BUSY: u8 = 1;
const POUT: u8 = 2;
const SEL: u8 = 4;

/// The paper: everything written to the host's file so far.
#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<u8>>>);

impl Paper {
    fn text(&self) -> Vec<u8> {
        self.0.lock().expect("the paper").clone()
    }
}

impl Write for Paper {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("the paper").write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct FullDisk;

impl Write for FullDisk {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn session(model: Model) -> HeadlessSession<AmigaRuntimeKind> {
    let runtime = AmigaRuntimeKind::with_config(model.config(), rom()).expect("a machine");
    let ticks = runtime.native_frame_ticks();
    HeadlessSession::new(runtime, ticks)
}

fn with_printer(model: Model) -> (HeadlessSession<AmigaRuntimeKind>, Paper) {
    let mut session = session(model);
    let paper = Paper::default();
    session
        .machine_mut()
        .connect_printer(PrinterOutput::new(paper.clone()));
    (session, paper)
}

fn status(session: &HeadlessSession<AmigaRuntimeKind>) -> u8 {
    session.machine().read_word(CIA_B_PRA) as u8 & (BUSY | POUT | SEL)
}

#[test]
fn every_model_with_a_kickstart_rom_prints() {
    for model in Model::VARIANTS {
        // An A1000 starts from a bootstrap ROM of another size.
        if model.is_a1000() {
            continue;
        }
        let (mut session, paper) = with_printer(model);
        assert_eq!(status(&session), SEL, "{model:?}: ready, with paper");
        session.run_frames(3).expect("run");
        assert_eq!(paper.text(), SENT, "{model:?}");
    }
}

#[test]
fn a_saved_state_keeps_the_handshake_and_the_session_keeps_the_printer() {
    let (mut source, paper) = with_printer(Model::A500OcsPal);
    while paper.text().is_empty() {
        source.machine_mut().step_instruction();
    }
    assert_eq!(paper.text(), SENT[..1]);
    assert_eq!(status(&source), SEL | BUSY, "taking the first byte");
    let saved = source.machine().snapshot().expect("save");

    let (mut restored, rest) = with_printer(Model::A500OcsPal);
    restored.machine_mut().restore(&saved).expect("restore");
    assert_eq!(status(&restored), SEL | BUSY);
    assert_eq!(restored.machine().snapshot().expect("save"), saved);
    restored.run_frames(3).expect("run");
    assert_eq!(rest.text(), SENT[1..], "no byte lost or printed twice");

    // A session without a printer doesn't gain one from the save.
    let mut without = session(Model::A500OcsPal);
    without.machine_mut().restore(&saved).expect("restore");
    assert_eq!(status(&without), SEL | POUT | BUSY);

    // Nor does a save made without one take it away.
    let plain = session(Model::A500OcsPal)
        .machine()
        .snapshot()
        .expect("save");
    restored.machine_mut().restore(&plain).expect("restore");
    restored.run_frames(3).expect("run");
    assert_eq!(rest.text(), [&SENT[1..], SENT].concat());
}

#[test]
fn a_printer_survives_a_reset_and_gives_way_to_joysticks() {
    let (mut session, paper) = with_printer(Model::A1200AgaPal);
    session.run_frames(3).expect("run");
    session.machine_mut().reset(ResetKind::Hard);
    session.run_frames(3).expect("run");
    assert_eq!(paper.text(), [SENT, SENT].concat());

    session.machine_mut().set_parallel_joysticks(false);
    assert_eq!(status(&session), SEL, "still there");
    session.machine_mut().set_parallel_joysticks(true);
    assert_eq!(status(&session), SEL | POUT | BUSY);
    assert!(session.machine_mut().disconnect_printer().is_none());
}

#[test]
fn a_host_error_takes_the_printer_off_line() {
    let mut session = session(Model::A500OcsPal);
    session
        .machine_mut()
        .connect_printer(PrinterOutput::new(FullDisk));
    session.run_frames(3).expect("the machine goes on");
    assert_eq!(session.machine().printer_error(), Some("the disk is full"));
    assert_eq!(status(&session), BUSY, "busy, and not selected");
    session.machine_mut().reset(ResetKind::Hard);
    assert_eq!(status(&session), BUSY, "a reset doesn't empty the disk");
}

#[test]
fn a_save_holds_a_printer_beside_what_else_a_model_appends() {
    type Fit = fn(&mut AmigaRuntimeKind);
    let memory_card: Fit = |runtime| {
        runtime
            .insert_memory_card(vec![0x5A; 64 * 1024], false)
            .expect("a memory card");
    };
    let compact_flash: Fit = |runtime| {
        runtime
            .insert_compact_flash(vec![0xA5; 64 * 512], true)
            .expect("a CompactFlash card");
    };
    // What each model appends, and its save version without a printer.
    let cases: [(Model, Fit, u8); 6] = [
        (Model::A1000OcsPal, |_| {}, 87),
        (Model::A600EcsPal, |_| {}, 86),
        (Model::A600EcsPal, memory_card, 89),
        (Model::A600EcsPal, compact_flash, 90),
        (Model::A1200AgaPal, memory_card, 89),
        (Model::A1200AgaPal, compact_flash, 90),
    ];
    for (model, fit, plain) in cases {
        let with_printer = || {
            let mut runtime = AmigaRuntimeKind::blank(model);
            runtime.connect_printer(PrinterOutput::new(Paper::default()));
            runtime
        };
        let mut source = with_printer();
        fit(&mut source);
        let saved = source.snapshot().expect("save");
        assert_eq!(saved[0], 91, "{model:?}");
        // The card comes from the save: the new machine has an empty slot.
        let mut restored = with_printer();
        restored.restore(&saved).expect("restore");
        assert_eq!(restored.snapshot().expect("save"), saved, "{model:?}");

        // Without a printer the save is the one each model had before.
        source.disconnect_printer().expect("a printer");
        let saved = source.snapshot().expect("save");
        assert_eq!(saved[0], plain, "{model:?}");
        restored.restore(&saved).expect("restore");
        restored.disconnect_printer().expect("a printer");
        assert_eq!(restored.snapshot().expect("save"), saved, "{model:?}");
    }
}

#[test]
fn a_refused_model_switch_leaves_the_printer_alone() {
    let (mut session, paper) = with_printer(Model::A500OcsPal);
    AmigaRuntimeKind::set_machine(&mut session, "no such model").expect_err("unknown");
    session.run_frames(3).expect("run");
    assert_eq!(paper.text(), SENT);
}
