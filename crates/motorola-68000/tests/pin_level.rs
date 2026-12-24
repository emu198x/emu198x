//! Pin-level test harness for the Motorola 68000.
//!
//! Replaces the archive's `M68kBus`-based test harness with one
//! that drives the CPU through its pin fields, matching how the
//! Amiga machine layer will work.
//!
//! The pattern: after each `tick()`, inspect the CPU's `State` to
//! see if it's in `BusCycle`. If so, read the addr/fc/rw/data from
//! the state, perform the memory operation, write `bus_status` with
//! the result, then tick again.

#![allow(clippy::unnecessary_cast)]

use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, interrupt_acknowledge_level};

/// 64 KiB test memory with big-endian word access.
struct TestMem {
    mem: Vec<u8>,
}

impl TestMem {
    fn new(size: usize) -> Self {
        Self {
            mem: vec![0u8; size],
        }
    }

    fn read_word(&self, addr: u32) -> u16 {
        let a = (addr as usize) & !1;
        if a + 1 >= self.mem.len() {
            return 0;
        }
        (u16::from(self.mem[a]) << 8) | u16::from(self.mem[a + 1])
    }

    fn read_byte(&self, addr: u32) -> u8 {
        let a = addr as usize;
        if a >= self.mem.len() {
            return 0;
        }
        self.mem[a]
    }

    fn write_word(&mut self, addr: u32, val: u16) {
        let a = (addr as usize) & !1;
        if a + 1 >= self.mem.len() {
            return;
        }
        self.mem[a] = (val >> 8) as u8;
        self.mem[a + 1] = val as u8;
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        let a = addr as usize;
        if a < self.mem.len() {
            self.mem[a] = val;
        }
    }

    fn write_long(&mut self, addr: u32, val: u32) {
        self.write_word(addr, (val >> 16) as u16);
        self.write_word(addr + 2, val as u16);
    }
}

/// Run the CPU for up to `max_ticks` CPU clock periods, servicing bus requests
/// from `mem`. The CPU's `ipl` field is set to `ipl_level` before each tick.
///
/// Returns when the CPU enters a BRA.S * (opcode $60FE) tight loop
/// or when `max_ticks` is exhausted.
fn run_until_idle(cpu: &mut Cpu68000, mem: &mut TestMem, ipl_level: u8, max_ticks: u32) {
    for _ in 0..max_ticks {
        // Set interrupt priority level.
        cpu.ipl = ipl_level;

        // Service any pending bus cycle by inspecting state.
        // The State enum isn't public, so we use a different approach:
        // just set bus_status = Ready with the right data based on
        // the BusCycle's stored addr/rw. But we can't read State
        // fields directly...
        //
        // The pin-level approach: the CPU exposes its bus request
        // through its state. Since State is pub, we can match on it.
        service_bus(cpu, mem);

        cpu.tick();

        // Check for BRA.S * (tight loop) — IR = $60FE.
        if cpu.ir == 0x60FE {
            // Run a few more ticks to let the pipeline settle.
            for _ in 0..20 {
                cpu.ipl = ipl_level;
                service_bus(cpu, mem);
                cpu.tick();
            }
            return;
        }
    }
}

/// Inspect the CPU's state and service any pending bus cycle.
fn service_bus(cpu: &mut Cpu68000, mem: &mut TestMem) {
    // We need to check if the CPU is in a BusCycle or TableWalk
    // state and provide the bus response. The CPU reads bus_status
    // during tick() when cycle_count >= min_bus.
    //
    // Since the State enum variants store the bus request details
    // (addr, fc, is_read, is_word, data), we match on the state
    // and set bus_status accordingly.
    use motorola_68000::cpu::State;

    match &cpu.state {
        State::BusCycle {
            addr,
            fc,
            is_read,
            is_word,
            data,
            cycle_count,
            ..
        } if *cycle_count >= 3 => {
            if *fc == motorola_68000::bus::FunctionCode::InterruptAck {
                let acknowledged_level = interrupt_acknowledge_level(*addr);
                cpu.bus_status = BusStatus::Ready(24 + u16::from(acknowledged_level));
            } else if *is_read {
                let val = if *is_word {
                    mem.read_word(*addr)
                } else {
                    u16::from(mem.read_byte(*addr))
                };
                cpu.bus_status = BusStatus::Ready(val);
            } else {
                let val = data.unwrap_or(0);
                if *is_word {
                    mem.write_word(*addr, val);
                } else {
                    mem.write_byte(*addr, val as u8);
                }
                cpu.bus_status = BusStatus::Ready(0);
            }
        }
        _ => {
            cpu.bus_status = BusStatus::Wait;
        }
    }
}

/// Set up a CPU with the reset vector pointing at `entry_pc` and
/// SSP at `ssp`. Runs the reset sequence (reads vectors from
/// $000000-$000007).
fn setup_cpu(mem: &mut TestMem, ssp: u32, entry_pc: u32) -> Cpu68000 {
    // Write initial SSP and PC vectors.
    mem.write_long(0, ssp);
    mem.write_long(4, entry_pc);

    let mut cpu = Cpu68000::new();
    // The 68000 reset sequence: read SSP from $0, PC from $4.
    // We need to drive the CPU through that by ticking until it
    // reaches the entry PC.
    //
    // The archive CPU starts in Idle with an empty micro-op queue.
    // The first tick will queue PromoteIRC which tries to promote
    // the (empty) pipeline. For a proper reset, we need to seed
    // the prefetch:
    cpu.regs.pc = entry_pc;
    cpu.regs.set_active_sp(ssp);
    cpu.regs.sr = 0x2700; // supervisor, IPL mask = 7
    cpu.next_fetch_addr = entry_pc;
    cpu.irc = mem.read_word(entry_pc);
    cpu.irc_addr = entry_pc;
    cpu.next_fetch_addr = entry_pc.wrapping_add(2);

    cpu
}

// ─── Tests ─────────────────────────────────────────────────────────

#[test]
fn moveq_sets_register_and_flags() {
    let mut mem = TestMem::new(0x10000);
    // MOVEQ #$42,D0; BRA.S *
    mem.write_word(0x1000, 0x7042); // MOVEQ #$42,D0
    mem.write_word(0x1002, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 200);
    assert_eq!(cpu.regs.d[0], 0x42, "D0 should be $42");
    assert_eq!(cpu.regs.sr & 0x0F, 0, "no flags should be set");
}

#[test]
fn move_word_between_registers() {
    let mut mem = TestMem::new(0x10000);
    // MOVEQ #$55,D0; MOVE.W D0,D1; BRA.S *
    mem.write_word(0x1000, 0x7055); // MOVEQ #$55,D0
    mem.write_word(0x1002, 0x3200); // MOVE.W D0,D1
    mem.write_word(0x1004, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 500);
    assert_eq!(cpu.regs.d[0] & 0xFFFF, 0x55);
    assert_eq!(cpu.regs.d[1] & 0xFFFF, 0x55);
}

#[test]
fn add_word_registers() {
    let mut mem = TestMem::new(0x10000);
    // MOVEQ #10,D0; MOVEQ #20,D1; ADD.W D0,D1; BRA.S *
    mem.write_word(0x1000, 0x700A); // MOVEQ #10,D0
    mem.write_word(0x1002, 0x720A + 4); // MOVEQ #20,D1 ($7214)
    mem.write_word(0x1002, 0x7214); // MOVEQ #20,D1
    mem.write_word(0x1004, 0xD240); // ADD.W D0,D1
    mem.write_word(0x1006, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 500);
    assert_eq!(cpu.regs.d[0], 10);
    assert_eq!(cpu.regs.d[1] & 0xFFFF, 30);
}

#[test]
fn jsr_and_rts() {
    let mut mem = TestMem::new(0x10000);
    // $1000: JSR $1010; BRA.S *
    // $1010: MOVEQ #$99,D0; RTS
    mem.write_word(0x1000, 0x4EB9); // JSR abs.l
    mem.write_long(0x1002, 0x0000_1010);
    mem.write_word(0x1006, 0x60FE); // BRA.S * (return point)

    mem.write_word(0x1010, 0x7099u16.wrapping_add(0) as u16); // MOVEQ #-103,D0
    // Actually MOVEQ #imm is 0x70xx where xx is the signed byte.
    // $99 = -103 signed → MOVEQ would be 0x7099
    mem.write_word(0x1010, 0x7099); // MOVEQ #-103,D0
    mem.write_word(0x1012, 0x4E75); // RTS
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 1000);
    // After JSR→MOVEQ→RTS, D0 = sign-extended -103 = 0xFFFFFF99
    assert_eq!(cpu.regs.d[0], 0xFFFF_FF99);
    // PC should be at the BRA.S * after JSR
    assert_eq!(cpu.ir, 0x60FE);
}

#[test]
fn memory_write_and_read() {
    let mut mem = TestMem::new(0x10000);
    // MOVE.L #$2000,A0; MOVE.W #$1234,(A0); MOVE.W (A0),D0; BRA.S *
    mem.write_word(0x1000, 0x207C); // MOVEA.L #imm,A0
    mem.write_long(0x1002, 0x0000_2000);
    mem.write_word(0x1006, 0x30FC); // MOVE.W #imm,(A0)+  — actually wrong
    // Let me use a simpler sequence:
    // MOVEQ #$12,D0; MOVE.L #$2000,A0; MOVE.B D0,(A0); MOVE.B (A0),D1; BRA.S *
    mem.write_word(0x1000, 0x7012); // MOVEQ #$12,D0
    mem.write_word(0x1002, 0x207C); // MOVEA.L #imm,A0
    mem.write_long(0x1004, 0x0000_2000);
    mem.write_word(0x1008, 0x1080); // MOVE.B D0,(A0)
    mem.write_word(0x100A, 0x1210); // MOVE.B (A0),D1
    mem.write_word(0x100C, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 1000);
    assert_eq!(mem.read_byte(0x2000), 0x12, "memory should contain $12");
    assert_eq!(cpu.regs.d[1] & 0xFF, 0x12, "D1 should contain $12");
}

#[test]
fn dbra_loop_counts_down() {
    let mut mem = TestMem::new(0x10000);
    // MOVEQ #0,D0; MOVEQ #3,D1
    // loop: ADDQ.W #1,D0; DBRA D1,loop; NOP; BRA.S *
    mem.write_word(0x1000, 0x7000); // MOVEQ #0,D0
    mem.write_word(0x1002, 0x7203); // MOVEQ #3,D1
    mem.write_word(0x1004, 0x5240); // ADDQ.W #1,D0
    mem.write_word(0x1006, 0x51C9); // DBRA D1,..
    mem.write_word(0x1008, 0xFFFC); // displacement = -4 (back to $1004)
    mem.write_word(0x100A, 0x4E71); // NOP (padding so IR doesn't alias $60FE)
    mem.write_word(0x100C, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    run_until_idle(&mut cpu, &mut mem, 0, 5000);
    // DBRA decrements D1 and branches until D1 goes from 0 to -1.
    // Iterations: D1=3→2→1→0→-1 = 4 iterations.
    assert_eq!(
        cpu.regs.d[0] & 0xFFFF,
        4,
        "D0 should be 4 after 4 iterations"
    );
    assert_eq!(
        cpu.regs.d[1] & 0xFFFF,
        0xFFFF,
        "D1 should be $FFFF after DBRA exit"
    );
}

#[test]
fn supervisor_mode_on_reset() {
    let mut mem = TestMem::new(0x10000);
    mem.write_word(0x1000, 0x60FE); // BRA.S *
    let cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    assert!(
        cpu.regs.is_supervisor(),
        "CPU should start in supervisor mode"
    );
    assert_eq!(
        cpu.regs.interrupt_mask(),
        7,
        "interrupt mask should be 7 on reset"
    );
}

// ─── Interrupt and exception tests (critical for Kickstart) ───────

/// Helper: set up CPU via reset_to (queues FetchIRC+PromoteIRC) and
/// run until the pipeline is primed.
fn setup_cpu_reset_to(mem: &mut TestMem, ssp: u32, entry_pc: u32) -> Cpu68000 {
    mem.write_long(0, ssp);
    mem.write_long(4, entry_pc);
    let mut cpu = Cpu68000::new();
    cpu.reset_to(ssp, entry_pc);
    // Run a few ticks to prime the prefetch pipeline.
    for _ in 0..20 {
        cpu.ipl = 0;
        service_bus(&mut cpu, mem);
        cpu.tick();
    }
    cpu
}

#[test]
fn interrupt_from_tight_branch_loop() {
    // Port of archive's `interrupt_is_taken_from_tight_branch_loop_at_instruction_boundary`.
    // Program at $0100: MOVE.W #$2000,SR; BRA.S *
    // Handler at $0120: MOVEQ #$42,D0; BRA.S *
    // Level-3 autovector (vector 27) → $0120
    let mut mem = TestMem::new(0x2000);

    // Level-3 autovector at vector 27 (offset $6C)
    mem.write_long(27 * 4, 0x0000_0120);

    // $0100: MOVE.W #$2000,SR ; lower IPL mask to 0
    mem.write_word(0x0100, 0x46FC);
    mem.write_word(0x0102, 0x2000);
    // $0104: BRA.S * (tight loop)
    mem.write_word(0x0104, 0x60FE);

    // $0120: MOVEQ #$42,D0; BRA.S *
    mem.write_word(0x0120, 0x7042);
    mem.write_word(0x0122, 0x60FE);

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x0800, 0x0100);

    // Phase 1: Run with no interrupts until CPU reaches the BRA.S * loop.
    let mut in_loop = false;
    for _ in 0..2000 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.interrupt_mask() == 0 && cpu.ir == 0x60FE {
            in_loop = true;
            break;
        }
    }
    assert!(
        in_loop,
        "CPU should reach BRA.S * with IPL mask 0 (pc={:06X} sr={:04X})",
        cpu.regs.pc, cpu.regs.sr
    );

    // Phase 2: Assert IPL=3 and wait for the interrupt handler.
    let mut entered_handler = false;
    for _ in 0..10_000 {
        cpu.ipl = 3;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if (cpu.regs.d[0] & 0xFF) == 0x42 {
            entered_handler = true;
            break;
        }
    }
    assert!(
        entered_handler,
        "CPU should service level-3 interrupt (pc={:06X} d0={:08X})",
        cpu.regs.pc, cpu.regs.d[0]
    );
    assert_eq!(
        cpu.regs.interrupt_mask(),
        3,
        "SR mask should be 3 in handler"
    );
}

/// An autovectored 68000 interrupt follows MC68000 User's Manual Table 8-14
/// and Moira's execInterrupt: six idle clocks, the PC's low word, the
/// four-clock acknowledge, four idle clocks, SR and the PC's high word, the
/// vector, then the handler's two prefetches with two clocks between. That
/// is 44 clocks from the boundary to the handler's first instruction. The
/// boundary follows the interrupted instruction's predecessor's final
/// prefetch, which latched the request.
#[test]
fn autovectored_interrupt_takes_44_clocks_in_the_manuals_order() {
    use motorola_68000::bus::FunctionCode;
    use motorola_68000::cpu::State;

    let mut mem = TestMem::new(0x2000);
    mem.write_long(27 * 4, 0x0000_0120);
    mem.write_word(0x0100, 0x4E71);
    mem.write_word(0x0102, 0x4E71);
    mem.write_word(0x0120, 0x4E71);
    let mut cpu = setup_cpu(&mut mem, 0x0800, 0x0100);
    cpu.regs.sr = 0x2000;

    // One entry per clock from the boundary: the access in progress as the
    // clock began.
    let mut clocks: Vec<Option<(char, u32)>> = Vec::new();
    let start = cpu.instruction_starts;
    let taken = cpu.interrupts_taken;
    for _ in 0..200 {
        cpu.ipl = 3;
        let access = match &cpu.state {
            State::BusCycle {
                addr, fc, is_read, ..
            } => Some((
                if *fc == FunctionCode::InterruptAck {
                    'i'
                } else if *is_read {
                    'r'
                } else {
                    'w'
                },
                *addr & 0x00FF_FFFF,
            )),
            _ => None,
        };
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.interrupts_taken == taken {
            continue;
        }
        clocks.push(access);
        if cpu.instruction_starts > start
            && cpu.instr_start_pc == 0x0120
            && cpu.irc_addr == 0x0122
            && matches!(cpu.state, State::Idle)
        {
            break;
        }
    }

    // An access is the clock that dispatched it and the run after it.
    let mut sequence = Vec::new();
    let mut i = 0;
    for s in
        (0..clocks.len()).filter(|&s| clocks[s].is_some() && (s == 0 || clocks[s - 1].is_none()))
    {
        let begin = s.saturating_sub(1);
        if begin > i {
            sequence.push(format!("n{}", begin - i));
        }
        let (kind, addr) = clocks[s].expect("access clock");
        sequence.push(if kind == 'i' {
            "iack".to_string()
        } else {
            format!("{kind}{addr:04X}")
        });
        i = begin + 4;
    }
    assert_eq!(
        sequence.join(" "),
        "n6 w07FE iack n4 w07FA w07FC r006C r006E r0120 n2 r0122"
    );
    assert_eq!(clocks.len(), 44);
    // The frame: SR as it was, then the interrupted instruction's address.
    assert_eq!(mem.read_word(0x07FA), 0x2000);
    assert_eq!(mem.read_word(0x07FC), 0x0000);
    assert_eq!(mem.read_word(0x07FE), 0x0102);
    assert_eq!(cpu.regs.interrupt_mask(), 3);
}

#[test]
fn interrupt_acknowledge_preserves_the_level_accepted_at_the_boundary() {
    let mut mem = TestMem::new(0x2000);

    // The accepted level-3 autovector leads to the expected handler.
    mem.write_long(27 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x7033); // MOVEQ #$33,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *

    // A live-pin-derived level-0 response would use vector 24 instead.
    mem.write_long(24 * 4, 0x0000_0140);
    mem.write_word(0x0140, 0x7077); // MOVEQ #$77,D0
    mem.write_word(0x0142, 0x60FE); // BRA.S *

    // Lower the interrupt mask, then wait at an instruction boundary.
    mem.write_word(0x0100, 0x46FC); // MOVE.W #$2000,SR
    mem.write_word(0x0102, 0x2000);
    mem.write_word(0x0104, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x0800, 0x0100);

    for _ in 0..2_000 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.interrupt_mask() == 0 && cpu.ir == 0x60FE {
            break;
        }
    }
    assert_eq!(cpu.regs.interrupt_mask(), 0);

    let mut accepted = false;
    let mut iack_address = None;
    for _ in 0..10_000 {
        // Withdraw the request as soon as the CPU has accepted level 3.
        // The subsequent acknowledge cycle must still describe level 3.
        cpu.ipl = if accepted { 0 } else { 3 };

        if let motorola_68000::cpu::State::BusCycle { addr, fc, .. } = &cpu.state
            && *fc == motorola_68000::bus::FunctionCode::InterruptAck
        {
            assert_eq!(
                cpu.ipl, 0,
                "the live request should already be withdrawn before IACK"
            );
            iack_address = Some(*addr);
        }

        service_bus(&mut cpu, &mut mem);
        cpu.tick();

        if !accepted && cpu.interrupts_taken == 1 {
            accepted = true;
            assert_eq!(cpu.target_ipl, 3);
            assert_eq!(
                cpu.regs.interrupt_mask(),
                3,
                "the active SR mask changes when level 3 is accepted"
            );
        }

        if cpu.regs.d[0] == 0x33 {
            break;
        }
    }

    assert!(accepted, "the CPU should accept the asserted level 3");
    assert_eq!(
        iack_address,
        Some(0x00FF_FFF7),
        "A3-A1 must carry the accepted level while all other address lines are high"
    );
    assert_eq!(
        cpu.regs.d[0], 0x33,
        "the acknowledge response must select the accepted level-3 autovector"
    );
    assert_eq!(cpu.regs.interrupt_mask(), 3);
}

#[test]
fn device_vector_15_during_interrupt_acknowledge_selects_uninitialized_interrupt() {
    let mut mem = TestMem::new(0x2000);

    mem.write_long(15 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x700F); // MOVEQ #15,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *

    // Keep sentinels at the spurious and level-3 autovector entries.
    mem.write_long(24 * 4, 0x0000_0140);
    mem.write_word(0x0140, 0x7018); // MOVEQ #24,D0
    mem.write_word(0x0142, 0x60FE); // BRA.S *
    mem.write_long(27 * 4, 0x0000_0160);
    mem.write_word(0x0160, 0x701B); // MOVEQ #27,D0
    mem.write_word(0x0162, 0x60FE); // BRA.S *

    mem.write_word(0x0100, 0x46FC); // MOVE.W #$2000,SR
    mem.write_word(0x0102, 0x2000);
    mem.write_word(0x0104, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x0800, 0x0100);
    for _ in 0..2_000 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.interrupt_mask() == 0 && cpu.ir == 0x60FE {
            break;
        }
    }
    assert_eq!(cpu.regs.interrupt_mask(), 0);

    let mut accepted = false;
    let mut supplied_device_vector = false;
    for _ in 0..10_000 {
        cpu.ipl = if accepted { 0 } else { 3 };

        let mut service_normally = true;
        if let motorola_68000::cpu::State::BusCycle {
            addr,
            fc,
            cycle_count,
            ..
        } = &cpu.state
            && *fc == motorola_68000::bus::FunctionCode::InterruptAck
        {
            assert_eq!(*addr, 0x00FF_FFF7);
            service_normally = false;
            if *cycle_count >= 3 {
                cpu.bus_status = BusStatus::Ready(15);
                supplied_device_vector = true;
            } else {
                cpu.bus_status = BusStatus::Wait;
            }
        }
        if service_normally {
            service_bus(&mut cpu, &mut mem);
        }

        cpu.tick();

        if !accepted && cpu.interrupts_taken == 1 {
            accepted = true;
        }
        if matches!(cpu.regs.d[0], 15 | 24 | 27) {
            break;
        }
    }

    assert!(accepted);
    assert!(
        supplied_device_vector,
        "the test must complete acknowledge with device vector 15"
    );
    assert_eq!(
        cpu.regs.d[0], 15,
        "device vector 15 selects the uninitialized-interrupt entry"
    );
    assert_eq!(cpu.interrupts_taken, 1);
    assert_eq!(cpu.regs.active_sp(), 0x07FA);
    assert_eq!(mem.read_word(0x07FA), 0x2000);
    assert_eq!(cpu.target_ipl, 3);
    assert_eq!(cpu.regs.interrupt_mask(), 3);
}

#[test]
fn held_level_7_request_does_not_repeat_while_mask_stays_7() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x7001); // MOVEQ #1,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    for _ in 0..5_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }

    assert_eq!(
        cpu.interrupts_taken, 1,
        "a held level 7 is one transition, not a new interrupt at every boundary"
    );
    assert_eq!(cpu.regs.d[0], 1);
    assert_eq!(cpu.regs.active_sp(), 0x1FFA);
    assert_eq!(cpu.target_ipl, 7);
    assert_eq!(cpu.regs.interrupt_mask(), 7);
}

#[test]
fn lower_to_level_7_transition_during_a_bus_cycle_retriggers_while_masked() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x5240); // ADDQ.W #1,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 1 && cpu.interrupts_taken == 1 {
            break;
        }
    }
    assert_eq!(cpu.regs.d[0], 1);
    assert_eq!(cpu.interrupts_taken, 1);
    assert_eq!(cpu.regs.interrupt_mask(), 7);

    let mut found_early_bus_cycle = false;
    for _ in 0..2_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if matches!(
            &cpu.state,
            motorola_68000::cpu::State::BusCycle {
                fc,
                cycle_count: 1,
                ..
            } if *fc != motorola_68000::bus::FunctionCode::InterruptAck
        ) {
            found_early_bus_cycle = true;
            break;
        }
    }
    assert!(
        found_early_bus_cycle,
        "the test must change IPL while an ordinary bus cycle is active"
    );

    cpu.ipl = 6;
    service_bus(&mut cpu, &mut mem);
    cpu.tick();
    assert_eq!(
        cpu.interrupts_taken, 1,
        "falling from level 7 must not generate an interrupt"
    );
    assert!(matches!(
        &cpu.state,
        motorola_68000::cpu::State::BusCycle { cycle_count: 2, .. }
    ));

    cpu.ipl = 7;
    service_bus(&mut cpu, &mut mem);
    cpu.tick();
    assert_eq!(
        cpu.interrupts_taken, 1,
        "the rising transition occurs before the next instruction boundary"
    );
    assert!(matches!(
        &cpu.state,
        motorola_68000::cpu::State::BusCycle { cycle_count: 3, .. }
    ));

    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 2 {
            break;
        }
    }

    assert_eq!(
        cpu.regs.d[0], 2,
        "the lower-to-level-7 transition must remain pending until the boundary"
    );
    assert_eq!(cpu.interrupts_taken, 2);
    assert_eq!(cpu.regs.active_sp(), 0x1FF4);
    assert_eq!(cpu.regs.interrupt_mask(), 7);
}

#[test]
fn held_level_7_is_accepted_after_an_instruction_lowers_the_mask() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x46FC); // MOVE.W #$2000,SR
    mem.write_word(0x0122, 0x2000);
    mem.write_word(0x0124, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.interrupts_taken == 2 {
            break;
        }
    }
    assert_eq!(
        cpu.interrupts_taken, 2,
        "a held level 7 becomes eligible through ordinary comparison after MOVE to SR"
    );

    let mut second_frame_written = false;
    for _ in 0..10_000 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.active_sp() == 0x1FF4 && mem.read_word(0x1FF4) != 0 {
            second_frame_written = true;
            break;
        }
    }

    assert!(
        second_frame_written,
        "the second level-7 exception frame must complete"
    );
    assert_eq!(
        mem.read_word(0x1FFA),
        0x2700,
        "the first frame records the initial mask of 7"
    );
    assert_eq!(
        mem.read_word(0x1FF4),
        0x2000,
        "the second entry must occur after the handler instruction lowers the mask"
    );
    assert_eq!(cpu.regs.interrupt_mask(), 7);
}

#[test]
fn level_7_transition_wakes_stop_with_mask_7() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x7055); // MOVEQ #$55,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x4E72); // STOP
    mem.write_word(0x0102, 0x2700); // supervisor, mask 7
    mem.write_word(0x0104, 0x7277); // MOVEQ #$77,D1
    mem.write_word(0x0106, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    let mut stopped = false;
    for _ in 0..2_000 {
        cpu.ipl = 6;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if matches!(cpu.state, motorola_68000::cpu::State::Stopped) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "STOP #$2700 must enter the stopped state");
    assert_eq!(cpu.regs.interrupt_mask(), 7);
    assert_eq!(cpu.regs.d[1], 0);

    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 0x55 {
            break;
        }
    }

    assert_eq!(
        cpu.regs.d[0], 0x55,
        "a lower-to-level-7 transition must wake STOP despite mask 7"
    );
    assert_eq!(cpu.interrupts_taken, 1);
    assert_eq!(cpu.regs.active_sp(), 0x1FFA);
    assert_eq!(cpu.regs.interrupt_mask(), 7);
    assert_eq!(
        cpu.regs.d[1], 0,
        "the instruction after STOP must not execute before the handler"
    );
}

#[test]
fn serde_preserves_that_level_7_is_already_held() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x5240); // ADDQ.W #1,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 1 && cpu.interrupts_taken == 1 {
            break;
        }
    }
    assert_eq!(cpu.regs.d[0], 1);
    assert_eq!(cpu.regs.active_sp(), 0x1FFA);

    let serialized = serde_json::to_vec(&cpu).expect("serialize held level-7 state");
    let mut restored: Cpu68000 =
        serde_json::from_slice(&serialized).expect("deserialize held level-7 state");
    let instruction_starts = restored.instruction_starts;

    for _ in 0..5_000 {
        restored.ipl = 7;
        service_bus(&mut restored, &mut mem);
        restored.tick();
    }

    assert!(
        restored.instruction_starts > instruction_starts,
        "the restored handler loop must continue executing instructions"
    );
    assert_eq!(
        restored.regs.d[0], 1,
        "restoring a held level 7 must not invent a new transition"
    );
    assert_eq!(restored.regs.active_sp(), 0x1FFA);
    assert_eq!(restored.regs.interrupt_mask(), 7);
}

#[test]
fn pending_level_7_transition_survives_serde() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(31 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x5240); // ADDQ.W #1,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *
    mem.write_word(0x0100, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x2000, 0x0100);
    for _ in 0..10_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 1 && cpu.interrupts_taken == 1 {
            break;
        }
    }
    assert_eq!(cpu.regs.d[0], 1);
    assert_eq!(cpu.regs.active_sp(), 0x1FFA);

    let mut found_early_bus_cycle = false;
    for _ in 0..2_000 {
        cpu.ipl = 7;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if matches!(
            &cpu.state,
            motorola_68000::cpu::State::BusCycle {
                fc,
                cycle_count: 1,
                ..
            } if *fc != motorola_68000::bus::FunctionCode::InterruptAck
        ) {
            found_early_bus_cycle = true;
            break;
        }
    }
    assert!(
        found_early_bus_cycle,
        "the test must create the transition during an active bus cycle"
    );

    cpu.ipl = 6;
    service_bus(&mut cpu, &mut mem);
    cpu.tick();
    cpu.ipl = 7;
    service_bus(&mut cpu, &mut mem);
    cpu.tick();
    assert!(matches!(
        &cpu.state,
        motorola_68000::cpu::State::BusCycle { cycle_count: 3, .. }
    ));

    let serialized = serde_json::to_vec(&cpu).expect("serialize pending level-7 transition");
    let mut restored: Cpu68000 =
        serde_json::from_slice(&serialized).expect("deserialize pending level-7 transition");

    for _ in 0..10_000 {
        restored.ipl = 7;
        service_bus(&mut restored, &mut mem);
        restored.tick();
        if restored.regs.d[0] == 2 {
            break;
        }
    }

    assert_eq!(
        restored.regs.d[0], 2,
        "the restored transition must remain pending until the next boundary"
    );
    assert_eq!(restored.regs.active_sp(), 0x1FF4);
    assert_eq!(restored.regs.interrupt_mask(), 7);
}

#[test]
fn bus_error_during_interrupt_acknowledge_selects_the_spurious_vector() {
    let mut mem = TestMem::new(0x2000);

    mem.write_long(24 * 4, 0x0000_0120);
    mem.write_word(0x0120, 0x7018); // MOVEQ #24,D0
    mem.write_word(0x0122, 0x60FE); // BRA.S *

    // Ordinary bus-error handling would select vector 2 and build a
    // group-0 frame. Keep a sentinel there to distinguish that path.
    mem.write_long(2 * 4, 0x0000_0140);
    mem.write_word(0x0140, 0x7002); // MOVEQ #2,D0
    mem.write_word(0x0142, 0x60FE); // BRA.S *

    mem.write_word(0x0100, 0x46FC); // MOVE.W #$2000,SR
    mem.write_word(0x0102, 0x2000);
    mem.write_word(0x0104, 0x60FE); // BRA.S *
    mem.write_word(0x07F8, 0xA55A); // Below the six-byte interrupt frame.

    let mut cpu = setup_cpu_reset_to(&mut mem, 0x0800, 0x0100);
    for _ in 0..2_000 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.interrupt_mask() == 0 && cpu.ir == 0x60FE {
            break;
        }
    }
    assert_eq!(cpu.regs.interrupt_mask(), 0);

    let mut accepted = false;
    let mut injected_iack_error = false;
    for _ in 0..10_000 {
        cpu.ipl = if accepted { 0 } else { 3 };

        let mut service_normally = true;
        if let motorola_68000::cpu::State::BusCycle {
            addr,
            fc,
            cycle_count,
            ..
        } = &cpu.state
            && *fc == motorola_68000::bus::FunctionCode::InterruptAck
        {
            assert_eq!(*addr, 0x00FF_FFF7);
            service_normally = false;
            if *cycle_count >= 3 {
                cpu.bus_status = BusStatus::Error;
                injected_iack_error = true;
            } else {
                cpu.bus_status = BusStatus::Wait;
            }
        }
        if service_normally {
            service_bus(&mut cpu, &mut mem);
        }

        cpu.tick();

        if !accepted && cpu.interrupts_taken == 1 {
            accepted = true;
        }
        if matches!(cpu.regs.d[0], 2 | 24) {
            break;
        }
    }

    assert!(accepted);
    assert!(
        injected_iack_error,
        "the test must terminate the acknowledge cycle with BERR"
    );
    assert_eq!(
        cpu.regs.d[0], 24,
        "BERR during IACK selects spurious vector 24, not bus-error vector 2"
    );
    assert_eq!(
        cpu.regs.active_sp(),
        0x07FA,
        "spurious interrupt retains the ordinary six-byte interrupt frame"
    );
    assert_eq!(
        mem.read_word(0x07FA),
        0x2000,
        "the frame must contain the pre-interrupt SR"
    );
    assert_eq!(mem.read_word(0x07FC), 0x0000);
    assert_eq!(
        mem.read_word(0x07FE),
        0x0104,
        "the frame must contain the interrupted program counter"
    );
    assert_eq!(
        mem.read_word(0x07F8),
        0xA55A,
        "spurious response must not push a second group-0 frame"
    );
    assert_eq!(cpu.interrupts_taken, 1);
    assert_eq!(cpu.target_ipl, 3);
    assert_eq!(cpu.regs.interrupt_mask(), 3);
}

#[test]
fn ordinary_data_read_bus_error_still_selects_vector_2_and_builds_group0_frame() {
    let mut mem = TestMem::new(0x4000);

    mem.write_long(2 * 4, 0x0000_0140);
    mem.write_word(0x0140, 0x7202); // MOVEQ #2,D1
    mem.write_word(0x0142, 0x60FE); // BRA.S *

    mem.write_word(0x0100, 0x3039); // MOVE.W ($00002000).L,D0
    mem.write_long(0x0102, 0x0000_2000);
    mem.write_word(0x0106, 0x60FE); // BRA.S *

    let mut cpu = Cpu68000::new();
    cpu.reset_to(0x0800, 0x0100);

    let mut injected_data_error = false;
    for _ in 0..10_000 {
        cpu.ipl = 0;

        let mut service_normally = true;
        if let motorola_68000::cpu::State::BusCycle {
            addr,
            fc,
            is_read,
            cycle_count,
            ..
        } = &cpu.state
            && *addr == 0x0000_2000
            && *fc == motorola_68000::bus::FunctionCode::SupervisorData
            && *is_read
        {
            service_normally = false;
            if *cycle_count >= 3 {
                cpu.bus_status = BusStatus::Error;
                injected_data_error = true;
            } else {
                cpu.bus_status = BusStatus::Wait;
            }
        }
        if service_normally {
            service_bus(&mut cpu, &mut mem);
        }

        cpu.tick();

        if cpu.regs.d[1] == 2 {
            break;
        }
    }

    assert!(
        injected_data_error,
        "the test must terminate the operand read with BERR"
    );
    assert_eq!(
        cpu.regs.d[1], 2,
        "ordinary BERR must continue to select bus-error vector 2"
    );
    assert_eq!(
        cpu.regs.active_sp(),
        0x07F2,
        "ordinary BERR must build the 68000's 14-byte group-0 frame"
    );
    assert_eq!(mem.read_word(0x07F2) & 0x001F, 0x0015);
    assert_eq!(mem.read_word(0x07F4), 0x0000);
    assert_eq!(mem.read_word(0x07F6), 0x2000);
    assert_eq!(mem.read_word(0x07F8), 0x3039);
    assert_eq!(mem.read_word(0x07FA), 0x2700);
    assert_eq!(mem.read_word(0x07FC), 0x0000);
    // Past the instruction, so that a handler's RTE steps over it.
    assert_eq!(mem.read_word(0x07FE), 0x0106);
}

#[test]
fn trap_and_rte() {
    // TRAP #0 → handler writes D0=$99, RTE → BRA.S *
    // This is the exec.library system call mechanism.
    let mut mem = TestMem::new(0x10000);

    // TRAP #0 vector (vector 32) at $80
    mem.write_long(32 * 4, 0x0000_0200);

    // Program at $1000: MOVEQ #0,D0; TRAP #0; BRA.S *
    mem.write_word(0x1000, 0x7000); // MOVEQ #0,D0
    mem.write_word(0x1002, 0x4E40); // TRAP #0
    mem.write_word(0x1004, 0x60FE); // BRA.S *

    // Handler at $0200: MOVEQ #$99,D0; RTE
    // MOVEQ #-103 (0x99 as signed = -103 → D0 = $FFFFFF99)
    mem.write_word(0x0200, 0x7099); // MOVEQ #-103,D0
    mem.write_word(0x0202, 0x4E73); // RTE

    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    run_until_idle(&mut cpu, &mut mem, 0, 2000);

    assert_eq!(
        cpu.regs.d[0], 0xFFFF_FF99,
        "D0 should be set by TRAP handler"
    );
    // After RTE, CPU should be at $1004 (BRA.S *)
    assert_eq!(cpu.ir, 0x60FE, "should be in idle loop after RTE");
}

#[test]
fn divide_by_zero_returns_to_the_next_instruction() {
    // fx68k's microcode stacks the address after the whole instruction, for
    // every operand size. TOS relies on it: its handler is a bare RTE.
    let forms: [(&str, &[u16]); 6] = [
        ("DIVU D1,D2", &[0x84C1]),
        ("DIVS D1,D2", &[0x85C1]),
        ("DIVU #0,D2", &[0x84FC, 0x0000]),
        ("DIVS #0,D2", &[0x85FC, 0x0000]),
        ("DIVU $3000.L,D2", &[0x84F9, 0x0000, 0x3000]),
        ("DIVS $3000.L,D2", &[0x85F9, 0x0000, 0x3000]),
    ];
    for (name, words) in forms {
        let mut mem = TestMem::new(0x10000);
        mem.write_long(5 * 4, 0x0000_0200);
        mem.write_word(0x0200, 0x4E73); // RTE
        mem.write_word(0x1000, 0x7200); // MOVEQ #0,D1
        let mut next = 0x1002;
        for &word in words {
            mem.write_word(next, word);
            next += 2;
        }
        mem.write_word(next, 0x7642); // MOVEQ #$42,D3
        mem.write_word(next + 2, 0x60FE); // BRA.S *

        let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
        run_until_idle(&mut cpu, &mut mem, 0, 2000);

        assert_eq!(mem.read_word(0x7FFC), 0, "{name}: stacked PC, high word");
        assert_eq!(u32::from(mem.read_word(0x7FFE)), next, "{name}: stacked PC");
        assert_eq!(cpu.regs.d[3], 0x42, "{name}: runs on after the RTE");
    }
}

#[test]
fn movem_push_pop_all_registers() {
    // MOVEM.L D0-D7/A0-A6,-(A7); clear regs; MOVEM.L (A7)+,D0-D7/A0-A6; BRA.S *
    // This is the exact pattern exec uses for context switch.
    let mut mem = TestMem::new(0x10000);

    // Program at $1000:
    // MOVEQ #$11,D0; MOVEQ #$22,D1; ...set recognisable values...
    // MOVEM.L D0-D7/A0-A6,-(A7)  = 48E7 FFFE
    // CLR.L D0                     = 4280
    // CLR.L D1                     = 4281
    // MOVEM.L (A7)+,D0-D7/A0-A6  = 4CDF 7FFF
    // BRA.S *                      = 60FE
    let mut pc = 0x1000u32;
    // Set D0=$11, D1=$22
    mem.write_word(pc, 0x7011);
    pc += 2; // MOVEQ #$11,D0
    mem.write_word(pc, 0x7222);
    pc += 2; // MOVEQ #$22,D1

    // MOVEM.L D0-D7/A0-A6,-(A7) — register mask $FFFE (all except A7)
    mem.write_word(pc, 0x48E7);
    pc += 2;
    mem.write_word(pc, 0xFFFE);
    pc += 2;

    // Clear D0 and D1 to prove MOVEM restores them
    mem.write_word(pc, 0x4280);
    pc += 2; // CLR.L D0
    mem.write_word(pc, 0x4281);
    pc += 2; // CLR.L D1

    // MOVEM.L (A7)+,D0-D7/A0-A6 — register mask $7FFF (all except A7)
    mem.write_word(pc, 0x4CDF);
    pc += 2;
    mem.write_word(pc, 0x7FFF);
    pc += 2;

    mem.write_word(pc, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    run_until_idle(&mut cpu, &mut mem, 0, 5000);

    assert_eq!(cpu.regs.d[0], 0x11, "D0 should be restored by MOVEM");
    assert_eq!(cpu.regs.d[1], 0x22, "D1 should be restored by MOVEM");
}

#[test]
fn stop_resumes_on_interrupt() {
    // The exact pattern Kickstart uses: STOP #$2000; BRA.S * (loop)
    // VERTB interrupt should wake the CPU from STOP.
    let mut mem = TestMem::new(0x10000);

    // Level-3 autovector (vector 27) → handler at $0200
    mem.write_long(27 * 4, 0x0000_0200);

    // Program at $1000: STOP #$2000; MOVEQ #$77,D1; BRA.S *
    mem.write_word(0x1000, 0x4E72); // STOP
    mem.write_word(0x1002, 0x2000); // #$2000 (supervisor, mask=0)
    mem.write_word(0x1004, 0x7277); // MOVEQ #$77,D1
    mem.write_word(0x1006, 0x60FE); // BRA.S *

    // Handler at $0200: MOVEQ #$55,D0; RTE
    mem.write_word(0x0200, 0x7055); // MOVEQ #$55,D0
    mem.write_word(0x0202, 0x4E73); // RTE

    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);

    // Run until STOP is reached (CPU halts with SR=$2000).
    for _ in 0..200 {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }

    // Now assert IPL=3 to wake from STOP.
    let mut woke = false;
    for _ in 0..10_000 {
        cpu.ipl = 3;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
        if cpu.regs.d[0] == 0x55 {
            woke = true;
            break;
        }
    }
    assert!(
        woke,
        "CPU should wake from STOP and enter handler (pc={:06X} d0={:08X})",
        cpu.regs.pc, cpu.regs.d[0]
    );

    // After RTE, should continue after STOP → MOVEQ #$77,D1 → BRA.S *
    run_until_idle(&mut cpu, &mut mem, 0, 2000);
    assert_eq!(
        cpu.regs.d[1] & 0xFF,
        0x77,
        "D1 should be set after STOP+RTE resumes"
    );
}

#[test]
fn move_usp_save_restore() {
    // MOVE USP,An / MOVE An,USP — used by exec for context switch.
    // Supervisor-mode instruction that swaps user stack pointer.
    let mut mem = TestMem::new(0x10000);

    // $1000: MOVE.L #$4000,A0; MOVE A0,USP; MOVE USP,A1; BRA.S *
    let mut pc = 0x1000u32;
    mem.write_word(pc, 0x207C);
    pc += 2; // MOVEA.L #imm,A0
    mem.write_long(pc, 0x0000_4000);
    pc += 4;
    mem.write_word(pc, 0x4E60);
    pc += 2; // MOVE A0,USP
    mem.write_word(pc, 0x4E69);
    pc += 2; // MOVE USP,A1
    mem.write_word(pc, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    run_until_idle(&mut cpu, &mut mem, 0, 2000);

    assert_eq!(cpu.regs.a[1], 0x4000, "A1 should contain USP value");
}

#[test]
fn lea_and_pea() {
    // LEA and PEA are used extensively in Kickstart for stack frame setup.
    let mut mem = TestMem::new(0x10000);

    // $1000: LEA $2000.L,A2; PEA (A2); MOVE.L (A7)+,D0; BRA.S *
    let mut pc = 0x1000u32;
    mem.write_word(pc, 0x45F9);
    pc += 2; // LEA abs.L,A2
    mem.write_long(pc, 0x0000_2000);
    pc += 4;
    mem.write_word(pc, 0x4852);
    pc += 2; // PEA (A2)
    mem.write_word(pc, 0x201F);
    pc += 2; // MOVE.L (A7)+,D0
    mem.write_word(pc, 0x60FE); // BRA.S *

    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    run_until_idle(&mut cpu, &mut mem, 0, 2000);

    assert_eq!(cpu.regs.a[2], 0x2000, "A2 should be $2000 from LEA");
    assert_eq!(
        cpu.regs.d[0], 0x2000,
        "D0 should be $2000 popped from PEA result"
    );
}

// ─── Interrupt sample point ────────────────────────────────────────

/// Run `MOVE.W #$8004,<dst>` then `MOVEQ #1,D0`, `MOVEQ #2,D0`,
/// `MOVEQ #3,D0`, with D0 cleared, and raise level 1 on the IPL pins
/// `delay` clocks after the MOVE's write begins, as a device that sees the
/// write raises its request. The level-1 handler leaves D0 alone, so D0
/// counts the instructions that ran after the MOVE before the interrupt.
fn instructions_after_write(predecrement: bool, delay: u32) -> u32 {
    use motorola_68000::cpu::State;

    let mut mem = TestMem::new(0x2000);
    mem.write_long(25 * 4, 0x0000_0400);
    mem.write_word(0x0400, 0x60FE); // BRA.S *
    let mut program = if predecrement {
        vec![0x373C, 0x8004] // MOVE.W #$8004,-(A3)
    } else {
        vec![0x3D7C, 0x8004, 0x0010] // MOVE.W #$8004,$10(A6)
    };
    program.extend([0x7001, 0x7002, 0x7003, 0x60FE]);
    for (i, word) in program.iter().enumerate() {
        mem.write_word(0x0100 + 2 * i as u32, *word);
    }
    let mut cpu = setup_cpu(&mut mem, 0x0800, 0x0100);
    cpu.regs.sr = 0x2000;
    cpu.regs.a[6] = 0x1000;
    cpu.regs.a[3] = 0x1012;

    let mut write_began = None;
    for clock in 0..200 {
        if write_began.is_none()
            && let State::BusCycle {
                addr: 0x1010,
                is_read: false,
                ..
            } = cpu.state
        {
            write_began = Some(clock);
        }
        cpu.ipl = match write_began {
            Some(began) if clock >= began + delay => 1,
            _ => 0,
        };
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }
    assert_eq!(cpu.interrupts_taken, 1, "level 1 must be taken once");
    cpu.regs.d[0]
}

/// An instruction takes an interrupt on the level synchronized when its
/// final prefetch began. `MOVE.W #imm,(d16,An)` makes that prefetch after
/// its write; `MOVE.W #imm,-(An)` makes it before (SingleStepTests), so a
/// request raised by the write is seen one instruction later after `-(An)`.
/// On an A500 the INTREQ write costs one further instruction after
/// `(d16,An)` and two after `-(An)` (vAmigaTS `inttim1`, A500 photos).
///
/// The table is indexed by the clocks from the write's first clock to the
/// level reaching the pins. The (d16,An) MOVE's final prefetch begins four
/// clocks after its write, and a level must reach the pins a clock before a
/// prefetch to be synchronized when it begins; each MOVEQ is one prefetch.
#[test]
fn interrupt_is_sampled_at_the_final_prefetch() {
    let d16: Vec<u32> = (0..=10)
        .map(|delay| instructions_after_write(false, delay))
        .collect();
    let predecrement: Vec<u32> = (0..=10)
        .map(|delay| instructions_after_write(true, delay))
        .collect();
    assert_eq!(d16, [0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2], "(d16,An)");
    assert_eq!(predecrement, [1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3], "-(An)");
    // The A500 case: one and two further instructions, from the same delay.
    assert_eq!((d16[3], predecrement[3]), (1, 2));
}

/// The clock of the first stack write for a level-3 request that reaches the
/// pins `phase` clocks into a pass of STOP, counted from the request.
fn first_write_from_stop(phase: u32) -> u32 {
    use motorola_68000::cpu::State;

    let mut mem = TestMem::new(0x10000);
    mem.write_long(27 * 4, 0x0000_0200);
    mem.write_word(0x1000, 0x4E72); // STOP
    mem.write_word(0x1002, 0x2000); // #$2000
    mem.write_word(0x0200, 0x60FE); // BRA.S *
    let mut cpu = setup_cpu(&mut mem, 0x8000, 0x1000);
    while !matches!(cpu.state, State::Stopped) {
        cpu.ipl = 0;
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }
    // That was the first clock of a four-clock pass.
    for _ in 0..39 + phase {
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }

    for clock in 0..40 {
        cpu.ipl = 3;
        if let State::BusCycle { is_read: false, .. } = cpu.state {
            return clock;
        }
        service_bus(&mut cpu, &mut mem);
        cpu.tick();
    }
    panic!("the interrupt was never taken");
}

/// STOP runs in four-clock passes and latches the synchronized level as each
/// begins. A level reaching the pins at one clock is valid internally at the
/// next (MC68000 User's Manual 5.3), so one that arrives on the last clock of
/// a pass is latched at once and one that arrives on the first waits longest.
/// Exception processing begins as the latching pass ends, with its six idle
/// clocks (Table 8-14) before the first stack write.
#[test]
fn stop_recognises_a_request_at_the_start_of_its_next_pass() {
    let first_writes: Vec<u32> = (0..4).map(first_write_from_stop).collect();
    assert_eq!(first_writes, [15, 14, 13, 12]);
}
