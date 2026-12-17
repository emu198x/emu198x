//! STOP on the MC68000.
//!
//! STOP is not an idle state. Its microcode makes no bus access and returns to
//! instruction dispatch, where STOP is still in the instruction register, so
//! it runs again until an exception ends it (US patent 4,325,121, columns
//! 177-178, `stop1`). Each pass takes four clocks, STOP's execution time in
//! the MC68000 User's Manual. Dirk W. Hoffmann's A500 photographs of vAmigaTS
//! `CPU/CpuCol/cpucol` and `CPU/Timing/STOP/stop1` to `stop5` show the timing
//! and which bits of the loaded status register count.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, FunctionCode, interrupt_acknowledge_level};
use motorola_68000::cpu::State;

const CODE: u32 = 0x4000;
const STACK: u32 = 0x8000;
const NOP: u16 = 0x4E71;
const RTE: u16 = 0x4E73;
const STOP: u16 = 0x4E72;

const PRIVILEGE: u32 = 8;
const TRACE: u32 = 9;
const AUTOVECTOR_3: u32 = 27;

/// Each vector points at its own handler, so the handler reached names the
/// exception taken. Handlers hold one NOP, then RTE.
fn handler(vector: u32) -> u32 {
    0x10000 + vector * 0x10
}

struct Machine {
    cpu: Cpu68000,
    mem: HashMap<u32, u16>,
    clocks: u32,
    first_write: Option<u32>,
}

impl Machine {
    /// A machine about to execute `code` at [`CODE`] with status `sr`.
    fn new(sr: u16, code: &[u16]) -> Self {
        let mut mem = HashMap::new();
        for vector in 0..256 {
            mem.insert(vector * 4, (handler(vector) >> 16) as u16);
            mem.insert(vector * 4 + 2, handler(vector) as u16);
            mem.insert(handler(vector), NOP);
            mem.insert(handler(vector) + 2, RTE);
        }
        for (i, &word) in code.iter().enumerate() {
            mem.insert(CODE + i as u32 * 2, word);
        }
        let mut cpu = Cpu68000::new();
        cpu.regs.sr = sr;
        cpu.regs.ssp = STACK;
        cpu.regs.usp = 0x6000;
        cpu.regs.pc = CODE + 4;
        cpu.setup_prefetch(code[0], code[1]);
        Self {
            cpu,
            mem,
            clocks: 0,
            first_write: None,
        }
    }

    fn tick(&mut self) {
        self.cpu.bus_status = BusStatus::Wait;
        if let State::BusCycle {
            addr,
            fc,
            is_read,
            data,
            cycle_count,
            ..
        } = self.cpu.state
        {
            if !is_read {
                self.first_write.get_or_insert(self.clocks);
            }
            if cycle_count >= 3 {
                self.cpu.bus_status = BusStatus::Ready(if fc == FunctionCode::InterruptAck {
                    24 + u16::from(interrupt_acknowledge_level(addr))
                } else if is_read {
                    *self.mem.get(&addr).unwrap_or(&NOP)
                } else {
                    self.mem.insert(addr, data.unwrap_or(0));
                    0
                });
            }
        }
        self.cpu.tick();
        self.clocks += 1;
    }

    /// Run to the start of the next instruction and return its address.
    fn next_instruction(&mut self) -> u32 {
        let start = self.cpu.instruction_starts;
        for _ in 0..1000 {
            self.tick();
            if self.cpu.instruction_starts > start {
                return self.cpu.instr_start_pc;
            }
        }
        panic!("no instruction started within 1000 clocks");
    }

    /// The SR and PC of the newest exception frame.
    fn frame(&self) -> (u16, u32) {
        let sp = self.cpu.regs.ssp;
        let word = |a: u32| *self.mem.get(&a).unwrap_or(&0);
        (
            word(sp),
            (u32::from(word(sp + 2)) << 16) | u32::from(word(sp + 4)),
        )
    }

    /// Run for a while and assert that the CPU does nothing but wait.
    fn assert_stays_stopped(&mut self) {
        let instructions = self.cpu.instruction_starts;
        for _ in 0..1000 {
            self.tick();
            assert!(!matches!(self.cpu.state, State::BusCycle { .. }));
        }
        assert!(matches!(self.cpu.state, State::Stopped));
        assert_eq!(self.cpu.instruction_starts, instructions);
    }
}

#[test]
fn a_supervisor_stop_waits_without_using_the_bus() {
    let mut machine = Machine::new(0x2700, &[STOP, 0x2000, NOP]);
    machine.assert_stays_stopped();
    assert_eq!(machine.cpu.regs.sr, 0x2000);
}

/// STOP is privileged: in user mode it faults before it loads the status
/// register, and the frame holds its own address.
#[test]
fn a_user_mode_stop_is_a_privilege_violation() {
    let mut machine = Machine::new(0x0000, &[STOP, 0x2700, NOP]);
    assert_eq!(machine.next_instruction(), handler(PRIVILEGE));
    assert_eq!(machine.frame(), (0x0000, CODE));
}

/// An immediate that clears S faults too, but on the second pass, when STOP
/// itself has loaded the status register. The frame holds the new status
/// register and the address of the next instruction. vAmigaTS `stop3`.
#[test]
fn loading_sr_without_s_is_a_privilege_violation_after_stop() {
    let mut machine = Machine::new(0x2700, &[STOP, 0x0000, NOP, NOP]);
    assert_eq!(machine.next_instruction(), handler(PRIVILEGE));
    assert_eq!(machine.frame(), (0x0000, CODE + 4));

    // The handler returns to user mode after STOP, and the program goes on.
    assert_eq!(machine.next_instruction(), handler(PRIVILEGE) + 2);
    assert_eq!(machine.next_instruction(), CODE + 4);
    assert_eq!(machine.next_instruction(), CODE + 6);
    assert_eq!(machine.cpu.regs.sr, 0x0000);
}

/// In `stop3` the instruction after STOP is an RTE. It faults in user mode
/// every time the handler returns to it, so the exceptions never end.
#[test]
fn a_privileged_instruction_after_stop_faults_each_time() {
    let mut machine = Machine::new(0x2700, &[STOP, 0x0000, RTE, NOP]);
    assert_eq!(machine.next_instruction(), handler(PRIVILEGE));
    for _ in 0..3 {
        assert_eq!(machine.next_instruction(), handler(PRIVILEGE) + 2);
        assert_eq!(machine.next_instruction(), CODE + 4);
        assert_eq!(machine.next_instruction(), handler(PRIVILEGE));
        assert_eq!(machine.frame(), (0x0000, CODE + 4));
    }
}

/// It comes two four-clock passes later than a user-mode STOP's fault, which
/// replaces the first pass.
#[test]
fn the_privilege_violation_comes_after_two_passes() {
    let mut faulting = Machine::new(0x0000, &[STOP, 0x2700]);
    faulting.next_instruction();
    let mut loading = Machine::new(0x2700, &[STOP, 0x0000, NOP]);
    loading.next_instruction();
    assert_eq!(
        loading.first_write.expect("a frame") - faulting.first_write.expect("a frame"),
        8
    );
}

/// "A trace exception occurs if instruction tracing is enabled when the STOP
/// instruction begins execution" (M68000 Programmer's Reference Manual).
/// Loading T1 is not enough. vAmigaTS `stop5`.
#[test]
fn loading_sr_with_t1_stays_stopped() {
    let mut machine = Machine::new(0x2700, &[STOP, 0xA000, NOP, NOP]);
    machine.assert_stays_stopped();
    assert_eq!(machine.cpu.regs.sr, 0xA000);

    // An interrupt stacks the loaded T1, so tracing starts with the
    // instruction the handler returns to.
    machine.cpu.ipl = 3;
    assert_eq!(machine.next_instruction(), handler(AUTOVECTOR_3));
    assert_eq!(machine.frame(), (0xA000, CODE + 4));
    machine.cpu.ipl = 0;
    assert_eq!(machine.next_instruction(), handler(AUTOVECTOR_3) + 2);
    assert_eq!(machine.next_instruction(), CODE + 4);
    assert_eq!(machine.next_instruction(), CODE + 6);
    assert_eq!(machine.next_instruction(), handler(TRACE));
    assert_eq!(machine.frame(), (0xA000, CODE + 6));
}

/// With T1 set on entry and S clear in the immediate, trace ends the first
/// pass, so the privilege violation never happens. vAmigaTS `stop4`.
#[test]
fn trace_comes_before_the_privilege_violation() {
    let mut machine = Machine::new(0xA700, &[STOP, 0x0000, NOP, NOP]);
    assert_eq!(machine.next_instruction(), handler(TRACE));
    assert_eq!(machine.frame(), (0x0000, CODE + 4));
    assert_eq!(machine.next_instruction(), handler(TRACE) + 2);
    assert_eq!(machine.next_instruction(), CODE + 4);
    assert_eq!(machine.next_instruction(), CODE + 6);
}

/// The clock of the first stack write for a level-3 request that reaches the
/// pins `delay` clocks after the program starts.
fn first_write_for_request_at(delay: u32, code: &[u16]) -> u32 {
    let mut machine = Machine::new(0x2000, code);
    for clock in 0..200 {
        if clock == delay {
            machine.cpu.ipl = 3;
        }
        machine.tick();
        if let Some(write) = machine.first_write {
            return write;
        }
    }
    panic!("the request at clock {delay} was never taken");
}

/// A pass of STOP latches the interrupt level as it begins and ends four
/// clocks later, exactly as a NOP does with its one prefetch. So whatever the
/// phase of the request, a stopped CPU answers it on the same clock as one
/// running NOPs. vAmigaTS `cpucol` photographs show the phase mattering.
#[test]
fn stop_answers_an_interrupt_when_a_stream_of_nops_would() {
    let stopped: Vec<u32> = (20..32)
        .map(|delay| first_write_for_request_at(delay, &[STOP, 0x2000, NOP]))
        .collect();
    let running: Vec<u32> = (20..32)
        .map(|delay| first_write_for_request_at(delay, &[NOP; 60]))
        .collect();
    assert_eq!(stopped, running);
    // Four phases share each answer.
    for pass in stopped.chunks(4).collect::<Vec<_>>().windows(2) {
        assert_eq!(pass[1][3], pass[0][3] + 4);
    }
    let mut answers = stopped.clone();
    answers.dedup();
    assert!(answers.windows(2).all(|pair| pair[1] == pair[0] + 4));
}

/// The mask STOP loads counts from its second pass: the first latches the
/// level with the old mask. The request arrives too late for the NOP before
/// STOP and in time for STOP's first pass.
#[test]
fn the_loaded_mask_counts_from_the_second_pass() {
    let first_write = |sr| {
        let mut machine = Machine::new(sr, &[NOP, STOP, 0x2000, NOP]);
        machine.cpu.ipl = 3;
        assert_eq!(machine.next_instruction(), CODE + 2);
        assert_eq!(machine.next_instruction(), handler(AUTOVECTOR_3));
        assert_eq!(machine.frame(), (0x2000, CODE + 6));
        machine.first_write.expect("a frame")
    };
    assert_eq!(first_write(0x2700), first_write(0x2000) + 4);
}

#[test]
fn a_stopped_cpu_resumes_from_a_snapshot_on_the_same_clock() {
    let straight = first_write_for_request_at(22, &[STOP, 0x2000, NOP]);
    for saved_at in 12..24 {
        let mut machine = Machine::new(0x2000, &[STOP, 0x2000, NOP]);
        while machine.first_write.is_none() {
            if machine.clocks == saved_at {
                let saved = serde_json::to_vec(&machine.cpu).expect("serialize stopped CPU");
                machine.cpu = serde_json::from_slice(&saved).expect("restore stopped CPU");
            }
            if machine.clocks == 22 {
                machine.cpu.ipl = 3;
            }
            machine.tick();
        }
        assert_eq!(machine.first_write, Some(straight), "saved at {saved_at}");
    }
}
