# Spectrum contention and the floating bus are co-tuned

**Status:** Open. The `MREQT23` memory-contention fix is written, evidenced,
and *deliberately not enabled* pending a floating-bus derivation.

I/O contention is a separate matter and is now **fixed and enabled** — the
gate charges FUSE's lookup counts and `io_contention_oracle` scores zero of
297,222. That landing falsified this record's claim that I/O contention was
ruled out as a floating-bus factor: it moves both floating-bus probes by a
T-state. The two remaining floating-bus divergences are recorded under
"Ruled out" below and are the live question here. 2026-08-12.

## The short version

Three constants in the Spectrum path had been calibrated against each
other while at least one of them was wrong:

1. the ULA contention gate,
2. the floating-bus sample lead (`SAMPLE_LEAD`),
3. the floating-bus byte pattern (`floating_bus_byte` / `FLOAT_START`).

Together they produced a machine that passed its floating-bus oracles.
Fixing (1) on its own — correctly, with the reference behind it — broke
the floating bus, and no value of (2) recovers both oracles. So the fix
is committed but unwired, and this record exists so the next attempt
starts from the evidence rather than from the symptom.

## What is definitely true

**The contention gate has a real defect.** It re-arms after a memory
access has committed, because it keys off `MREQ` being inactive *now*,
which is also true in the trailing T-state while the contended address is
still on the bus. Every M-cycle past `M1` is charged a second full
8-T-state rotation. `M1` escapes only because the cycle following its
access is the refresh, whose address is uncontended — which is exactly
why single-M-cycle instructions measured perfect and everything else
drifted.

Smith Chapter 18 (pp. 192-193, 197) gives the missing term: `MREQT23` is
`/MREQ` delayed until the clock rises at the end of `T1`, high for `T2`
and `T3` and **low for `T1`**, and Figure 18-15 draws the latch inside
the contention handler. It is ULA-internal, so no new pin is needed.

**The fix works on its own terms.** Wiring the latch in takes every case
of the per-instruction oracle to exact and the ZXSpectrum4.net timing
survey from **34/70 to 37/70**.

**The IO cycle and `IN` timing are correct.** Traced: four T-states, IORQ
across `T2` and the automatic wait state, released at `T3`. Scored
against the canonical model with the IO M-cycle correctly uncontended
(port `$FF`, address `$FFFF`, odd port outside the contended page):
5612 expected against 5611 measured — one instruction, the frame-boundary
straddler.

## What breaks, and why the sample lead cannot fix it

Enabling the latch makes floatspy fail: `IN() BYTE` reads 55 where it
should read 0, and the self-test stalls at `BURST_READ 37`. That is the
test program's own verdict on our machine, not a pixel comparison.

`SAMPLE_LEAD` was 3, and most of that was compensation rather than
hardware: a genuine hardware property would not move when an unrelated
bug is fixed. Sweeping it after the fix:

| lead | floatspy self-test | Float48K vs hardware 14338 |
|---|---|---|
| 0 | **pass** | 14340 — 2 late |
| 2 | fail (881px) | **14338 — exact** |
| 3 | fail (948px) | 14337 — 1 early |

No value satisfies both, and the best floating-bus outcome available
(lead 0) is *worse on Float48K than before the contention fix*. Something
else in the path is being masked.

## What the sample point should be, on the evidence

Four independent lines agree on **2**:

- **Z80 cycle structure** — data is latched at the edge ending `TW`;
  our `bus_request` resolves on the IORQ rising edge, two T-states earlier.
- **Float48K** reads 14338 at lead 2, which is Woody's measurement on
  real 48K hardware.
- **FUSE** — `readport` does `contend_early` (+1), `contend_late` (+2),
  then samples, i.e. IO-cycle start + 3, against our start + 1.
- **SpecIde** — samples at `ST_IORD_T3L_DATARD`, the 4th T-state of
  `T1 → T2 → TW → T3`.

Against that, floatspy and Spectron want 0. Note FUSE's own comment: it
deliberately uses 14338 rather than **Ramsoft's 14347**, because real
software (Arkanoid, Sidewize) only works with the former — and floatspy
*is* a Ramsoft program printing Ramsoft's convention. That does not make
floatspy worthless; its burst-read self-test is a genuine check. It does
mean this repository's designation of floatspy as *the* authoritative
floating-bus oracle deserves revisiting.

> **AMENDED 2026-08-12 — that last sentence is withdrawn. FUSE and floatspy
> agree with each other; we disagree with both.**
>
> The argument above pits FUSE against floatspy on the strength of FUSE's
> `14338` versus Ramsoft's `14347` convention. Both programs have now been
> *run under FUSE 1.7* — the Cocoa build at `/Applications/Fuse.app`, 48K,
> the same tapes the oracles use — and FUSE prints:
>
> | probe | hardware | FUSE | this engine |
> |---|---|---|---|
> | `Float48K` first non-`$FF` | 14338 | **14338** | 14336 |
> | floatspy `IN() BYTE` | 0 | **0** | 54 |
>
> So there is no FUSE-versus-Ramsoft precedence question to settle. FUSE
> reaches the hardware answer on both, which means its port model, its
> floating bus and its frame origin are self-consistent in a way ours are
> not, and floatspy's designation as an authoritative oracle is *supported*
> rather than in doubt. The two probes are not in tension with
> [`fuse-governs-the-contended-window.md`](fuse-governs-the-contended-window.md);
> nothing here requires choosing between them.
>
> FUSE's Float48K output also shows the shape, which the single printed
> number hides: non-`$FF` at 14338-14341, `255` at 14342-14345, non-`$FF`
> again at 14346-14349 — the four-on, four-off fetch pattern, so the
> disagreement is a phase error against a pattern we reproduce, not a
> missing pattern.
>
> **One defect found on the way, and it is not the one that moved the
> probes.** `the_in_path_samples_the_bus_where_fuse_does_under_contention`
> scores a contended-page odd port and reports 1,537 of 57,602 arrivals
> wrong, exact at lead +1, +2 and +3. Our sample instant is the `/IORQ`
> assertion plus `IO_READ_DATA_LATCH_LEAD_TSTATES`, which is right as *CPU*
> time and blind to the raster T-states a contention stall inserts between
> the two edges; FUSE's `readport` charges `contend_port_early` and
> `contend_port_late` *before* `readport_internal`, so its delays are
> already spent when it samples. Running the same harness against
> `d7afe4a7` gives the identical 1,537, so this predates #880 and #880 does
> not affect it — that PR left the contended-odd class charging the same four
> lookups on the same four falling half-cycles. The fix is to sample where
> the CPU latches rather than compute the latch from a constant.

## Ruled out

- **Pattern phase.** Our data slots sit at group offsets 0-3 where FUSE's
  sit at 2-5, but the origins differ (`frame_tstate - float_start` versus
  a line start with `left_border` adjustments), so the relative structure
  is identical — four data slots in `data, attr, data+1, attr+1` order
  then four idle. Re-phasing it anyway shifted Float48K by one and made
  floatspy worse at *every* lead. Not the cause.
- **`IN` instruction timing.** Exact, as above.
- **Contention parity and the `MREQT23` clearing edge.** Both measured
  and eliminated; see `spectrum-accuracy-closure-campaign.md`.
- ~~**I/O contention.** Derived against FUSE frame-wide and ruled out *for
  the floating bus specifically* — floatspy reads port `$00FF`, which FUSE
  does not contend at all.~~ **Falsified 2026-08-12.** The port under test
  being uncontended does not make the program measuring it unaffected.
  floatspy reaches its `IN A,($FF)` through an `IN A,(254)` — an even port
  — and Float48K's probe does the same, so both ride on the even-port
  class. Fixing I/O contention to FUSE's lookup counts
  ([`io-contention-is-a-count-not-a-level.md`](io-contention-is-a-count-not-a-level.md))
  moved `Float48K` from 14337 to 14336 against hardware's 14338, and
  floatspy's `IN() BYTE` from 0 to 54. `btime` and `ptime` did not move —
  `btime` still reports `14112 + 224 = 14336` byte for byte — so this is
  specific to the floating-bus path, not a general timing shift.

## Why the fix is committed but unwired

The step-3 working contract says revert unless a change strictly
improves. Enabling the latch improves the timing survey and regresses a
floating-bus oracle: that is a trade, not an improvement. The latch is
therefore computed and maintained but not consulted by the gate, so
re-landing is a one-line change in each of the three contending ULAs
(`ferranti-ula-6c001e`, `sinclair-ula-7k010e`, `timex-scld`) rather than
a re-excavation. The differential regression tests are `#[ignore]`d with
a pointer here.

That ignore is itself a compromise worth naming, given this repository
already holds `a-gate-nobody-runs-is-a-silent-gate.md`. It is preferred
to deletion only because it keeps the re-landing path trivial, and it is
listed below so it is not forgotten.

## How this was allowed to happen

None of the gates in routine use could see it. The timing survey
improved, the catalogue passed 103/103, every unit test passed, and the
per-instruction oracle went exact. The floating-bus oracles were
`#[ignore]`d and absent from the nightly matrix, so floatspy only ran
because someone went looking for something unrelated. Two further gates
turned out to be unable to fail at all: Float48K's strict assertion was a
substring search over a transcript that prints every swept T-state, and
the catalogue's 103/103 was a re-capture verified against the same faulty
build — consistency, not correctness.

Fixed since: the floating-bus oracles now run nightly (`d7dec6c6`, needs
the `spectrum-system-tests` corpus uploaded) and the Float48K assertion
parses the probe's answer (`26e87d60`).

## Later the same day: two hypotheses closed, one contradiction opened

**`ORIGIN` is correct.** The `ad0e8c53` commit message guessed the stray
T-state lived there. It does not. Our first display fetch is scan 0,
pixel 4 — our-T 2 with two pixels per T-state — which maps to FUSE-T
14338, exactly FUSE's first floating-bus byte. The origin checks out
against our own geometry, so that lead is closed.

Float48K's 14337 against Woody's 14338 is therefore what
`FLOAT48K_EXPECTED_TSTATE` said before any of this: the probe detects the
first non-`$FF` **edge**, while Woody's figure is the **byte-on-bus**
instant. Different measurements, ±1 expected, not an error.

**The pattern phase was not what blocked the contention fix.** With the
pattern corrected against FUSE and the lead at 2, re-wiring the latch
still fails floatspy by the same 948 pixels. The two defects were
independent; fixing one did not unblock the other. Survey with the latch
re-wired re-confirmed at 37/70.

**And that leaves a contradiction worth stating sharply**, because it is
the next thing to explain rather than a vague disagreement:

- Spectron contends with a **T-state-indexed delay table**
  (`ContentionProvider.BuildContentionTable`, pattern `[6,5,4,3,2,1,0,0]`
  applied once per access). That is the canonical per-access model and it
  structurally cannot re-arm, so Spectron does **not** share our bug.
- With the latch **on**, our per-instruction oracle shows every case
  matching that same canonical model exactly.
- Yet floatspy matches us only with the latch **off** — only when we
  over-contend.

Two implementations of the same canonical model should agree. They do
not, which means something in how contention reaches the floating-bus
sample is still not understood. That is the question to answer, and it is
now well posed.

## RETRACTED: "the third error" (see the correction below)

**The 48K contention window opens three T-states late.**

FUSE's `spectrum_contend_delay_65432100` starts contending at frame
T-state **14335**. Our Ferranti gates contention on `e.video`, which
opens at `fetch_start` — scan 0, pixel 4 — i.e. our-T 2, which is
FUSE-T **14338**.

The confirmation is already in this tree. `sinclair-ula-7k010e` carries
the comment: *"Contention follows /Border rather than the later
video-fetch window: on the 128K it begins at T=14361, while the floating
bus does not expose the first fetch until T=14364."* That is the same
three-T-state gap. **The 128K models it; the 48K does not**, because the
Ferranti keys contention and the video fetch off the same flag.

**Why nothing caught it.** The contended window is 128 T-states, exactly
sixteen complete 8-T-state groups, so rotating its phase leaves the total
delay per line unchanged. The per-instruction oracle scores whole-frame
instruction counts and is therefore *structurally blind* to a window
phase error. It reported "exact" with the reference at 14336 and again at
14335 — two different models, same verdict.

The oracle's own reference was also wrong: `delay_at` started at 14336
and disagreed with FUSE at 21,504 of 69,888 T-states in a clean
one-T-state lag. Pinned to FUSE now by
`matches_fuse_contention_across_the_whole_frame`.

**Why this is the strong candidate for the contention / floating-bus
conflict.** A window-phase error changes precisely when contention bites
relative to the beam, which is what a cycle-exact `IN` probe like floatspy
measures, while leaving bulk instruction throughput — the timing survey —
untouched. That is the observed signature: survey improves with the latch
on, floatspy breaks, and no sample lead reconciles them.

**Next action.** ~~Give the 48K a contention window that opens three
T-states before the fetch window.~~ **Done, measured, and wrong — see
below.**

## Correction: the window was already right

The section above is retracted. The 48K contention window is **not** three
T-states late, and the evidence against it was already in hand when the
claim was made.

Re-scoring the engine against the FUSE-pinned canonical, with the
*existing* window and the latch on, produced exact agreement on `NOP`,
`INC BC`, `LD A,(HL)` and `LD BC,(nn)`. That is a direct measurement
saying the engine's window already matches FUSE. The "three T-states
late" claim came instead from mapping pixels to FUSE T-states by hand —
our-T 2 for the first fetch, therefore FUSE-T 14338 — and was acted on
despite the measurement contradicting it.

Implementing it made things worse, which is the appropriate outcome:

| state | survey | floatspy |
|---|---|---|
| latch off, existing window (committed) | 34/70 | pass |
| latch on, existing window | **37/70** | fail |
| latch on, border-based window | **35/70** | fail |

The window change cost two survey cases and shifted `LD BC,(nn)` from
exact to 0.7% out, while not helping floatspy at all. Reverted.

**What survives from that work:** the oracle's canonical reference *was*
wrong — `delay_at` opened at 14336 against FUSE's 14335, disagreeing at
21,504 T-states — and is now pinned frame-wide by
`matches_fuse_contention_across_the_whole_frame`. That is a real
improvement to the measuring instrument, and it is what allowed the
window claim to be tested and killed quickly.

**And the contradiction is now sharper.** With the latch on, our memory
contention matches FUSE's canonical model exactly for every instruction
tested. Spectron implements that same canonical model. Yet floatspy
passes on Spectron and fails on us. Memory contention is therefore
unlikely to be where the disagreement lives.

**The untested half is I/O contention.** `io_contention` still uses
`cpu_iorq || e.z80_iorq_prev` — the same one-half-cycle approximation
that was proved wrong for `MREQ`. Smith's Figure 18-15 draws *two* gated
D-latches, `MREQT23` and `IOREQTW3`; we approximate both. floatspy is an
I/O test hammering `IN A,(0FFh)`. That is the next thing to derive, and
it should be derived against FUSE's `ula_contend_port_early/late` the way
the floating-bus pattern was — not adjusted and re-measured.

## The I/O path, derived — and the lead it closes

The untested half is now tested. `io_contention_oracle.rs` transcribes
FUSE's `ula_contend_port_early`/`_late` whole, and scores the engine's
measured `IN A,(C)` cost against it at every arrival T-state in the frame,
for five port classes sharing one origin offset.

**I/O contention is not what breaks floatspy.** floatspy contains exactly
one I/O instruction. Disassembled from `floatspy.tap` at offset 5580:

```asm
01 FF 00    LD BC,$00FF
78          LD A,B        ; A = $00
DB FF       IN A,($FF)    ; port = $00FF
C9          RET
```

`IN A,(n)` takes the port's high byte from `A`, so the address is `$00FF` —
the ROM page, uncontended, odd. That is FUSE's `N:4` class: **no I/O
contention at all**, at any T-state. The engine already matches it exactly,
0 of 63,744 samples, and still matches exactly with the `MREQT23` latch
wired in. No change to the I/O gate can move floatspy's `IN` by one
T-state, because there is nothing there to change. (The tape's only other
`IN`-shaped bytes, `ED 40` at offset 2089, sit inside the ASCII string
`*** SELF TEST ***` and are never executed.)

So the `IOREQTW3` lead is closed for the floating bus. It was the strongest
remaining candidate and it is wrong, for a reason that could have been
established at any point by reading the test program's port.

**I/O contention is separately, genuinely broken.** At HEAD, against FUSE:

| port class | FUSE shape | wrong | engine mean | FUSE mean |
|---|---|---|---|---|
| `$40FE` contended, ULA | `C:1 C:3` | 8,769 / 52,692 | 34.39 | 22.60 |
| `$40FF` contended, odd | `C:1 C:1 C:1 C:1` | 9,684 / 52,692 | 34.39 | 27.69 |
| `$C0FE` uncontended, ULA | `N:1 C:3` | 12,288 / 57,600 | 22.67 | 21.78 |
| `$C0FF` uncontended, odd | `N:4` | 0 / 63,744 | 15.73 | 15.73 |
| `$00FF` floatspy | `N:4` | 0 / 63,744 | 15.73 | 15.73 |

The load-bearing row is stated in a form the fitted origin cannot reach.
`$40FE` and `$40FF` differ only in the bit the gate tests, and the engine
costs them the same **to within 0.00 T-states**, where FUSE separates them
by **5.10** — the ULA-port case is *cheaper*, because the ULA holds the bus
for three T-states in one go rather than contending four times. No origin
offset can create a distinction a gate does not test for.

**The page dependence the engine does show comes from the wrong place.**
`mem_contention` is `contended_addr && z80_clock_high && !cpu_mreq`. During
an I/O cycle `MREQ` is inactive and `cpu_addr` holds the *port*, so a port
in `$4000..$8000` trips **memory** contention. That is why the two
contended-page classes measure identically: the leak dominates, and the
even/odd term adds nothing on top of a gate already asserted. It is the
same defect family as the `MREQT23` bug — a gate keying on a signal being
inactive *now* rather than on the access it is meant to describe.

## Re-testing the latch, and a trap found while doing it

With `!cpu_mreq` swapped for `!e.mreq_t23`, total disagreement falls from
30,741 to 21,318 and `$C0FE` goes from 12,288 wrong to exact. That reads as
a clear improvement — and it is not safe to read it that way, because the
fitted origin moved from **+14335 to +14334** at the same time. The raster
did not move. A gate that decides one T-state later than the reference is
indistinguishable from an origin one T-state earlier, so the offset had
been quietly absorbing the change.

Held at a fixed origin (+14335, which is `FIRST_DISPLAY`, itself pinned to
FUSE), the latch reads the other way: `$C0FF` and `$00FF` go from **0
wrong to 18,432 wrong, every one of them exactly +1 T-state**. Those
classes have no I/O contention at all, so that T-state is the two contended
`M1` fetches. The latch over-charges them.

That is a mechanism for floatspy's failure that does not involve I/O
contention: every contended `M1` pair costs one T-state more, so floatspy's
`IN` lands at a different raster position and samples a different byte.

The harness therefore takes `EMU198X_IO_ORACLE_OFFSET` to pin the origin.
Any comparison between two gate configurations must use it. This is the
third time on this problem that a free parameter has absorbed a real error
— after `SAMPLE_LEAD` and after the oracle's own `delay_at` origin — and it
is worth naming as the recurring shape rather than three separate
surprises.

The latch remains unwired. The evidence for it is now more mixed than the
survey score suggested, not less.

## The origin, settled

The offset is no longer fitted. FUSE's frame T-state 0 **is** the
interrupt: `spectrum_frame()` subtracts a frame from `tstates` and
`z80_interrupt()` runs immediately after, holding `/INT` while
`tstates < interrupt_length`. The engine raises `int_active` at its own
T-state **55553**, and 69888 − 55553 = **14335**. That is a measurement of
an edge both implementations define and neither derives from contention.

Two further readings agree at the same anchor. The engine holds `/INT` for
exactly **32** T-states, which is `interrupt_length` for
`timings_frame_ferranti_5c_6c` in libspectrum's `timings.c`. And +14335
puts engine T-state 1 at FUSE's `top_left_pixel` of 14336, one T-state
after the contention window opens — where `FIRST_DISPLAY` already had it,
arrived at independently.

That also disposes of the third candidate. The retracted window section
argued +14336 from a hand mapping of pixels to T-states; at two pixels per
T-state that mapping carries a half-T-state ambiguity the interrupt edge
does not have.

`the_frame_origin_is_pinned_by_the_interrupt` gates it, and the
differential scores against `ORIGIN` rather than a fit. The fit is still
computed and printed only when it disagrees — a divergence now means the
gate's phase has moved against its own interrupt, which is a finding.

## The I/O fork, and how the HDL resolved it

Reading Chapter 18's prose on Figure 18-15 — "`/IWAIT` and its source NOR
gate are physically gone", the handler "used `/MWAIT` alone", and "all
contention … is processed through the single Memory Contention NOR-gate
fan-in" — suggested the 6C had *no* I/O contention path, and that a ULA
port outside `$4000..$7FFF` should not contend at all. That contradicts
FUSE, which gives it `N:1 C:3`, and it is not a small disagreement:
keyboard reads are `IN A,($FE)` with the half-row in `A`, so `$FEFE`,
`$BFFE` and friends all land in the disputed class.

Chapter 18 §7 flags its own limit here — the 6C topology "needs Smith's
accompanying HDL implementation at `opencores.org/projects/zx_ula`, not the
OCR text. The text on pp. 205–207 is partial." So the HDL was acquired
rather than the fork adjudicated. It is now at
`198x/emulators/zx-spectrum/zx_ula/` (Miguel Angel Rodriguez Jodar, Univ.
Seville, from Smith's book and the Harlequin), indexed there.

**The prose reading was wrong, and the HDL says so plainly.** Both the CPLD
and FPGA variants carry the same block:

```verilog
wire ioreq_n = a[0] | iorq_n;              // IORQ *and* an even port
wire Nor1 = (~(a[14] | ~ioreq_n))
          | (~(~a[15] | ~ioreq_n))
          | (~(hc[2] | hc[3]))
          | (~Border_n | ~ioreqtw3 | ~CPUClk | ~mreqt23);
wire Nor2 = (~(hc[2] | hc[3])) | ~Border_n | ~CPUClk | ioreq_n | ~ioreqtw3;
wire CLKContention = ~Nor1 | ~Nor2;
always @(posedge CPUClk) begin
  ioreqtw3 <= ioreq_n;
  mreqt23  <= mreq_n;
end
```

Negating `Nor1` gives `(A14 | IORQ) & (/A15 | IORQ) & (C2|C3) & /Border &
ioreqtw3 & CPUClk & mreqt23`. **The `IORQ` term short-circuits the address
decode.** When the ULA answers the port, both address conditions are
satisfied whatever the page — so a ULA port contends regardless of where
its address lands. `Nor2` is a second contention path for the same case.

What `ioreqtw3` does is *cut the contention short*: it latches `ioreq_n` on
the next `CPUClk` edge, after which both paths are disarmed. That is the
"cancellation of contention during legitimate I/O cycles" the prose
describes — not the absence of an I/O path, which is what it had been read
to mean.

All four classes then fall out, and they are FUSE's:

| class | mechanism | shape |
|---|---|---|
| `$40FE` contended, ULA | address decode at `T1`, then `IORQ`, then cancelled | `C:1 C:3` |
| `$40FF` contended, odd | `ioreq_n` never asserts; address decode armed all cycle | `C:1 C:1 C:1 C:1` |
| `$C0FE` uncontended, ULA | no `T1` decode; `IORQ` short-circuits, then cancelled | `N:1 C:3` |
| `$C0FF` uncontended, odd | neither path arms | `N:4` |

So the reference emulator and the gate-level source agree completely, and
the engine is wrong against both. Implement FUSE's table, by the HDL's
mechanism.

The HDL also latches `mreqt23` on `posedge CPUClk` exactly as
`UlaEngine::mreq_t23` does, and requires it high in `Nor1` — which is
evidence *for* the latch, against the +1 T-state regression measured above.
Those two have not been reconciled and that is the open thread.

## Attempting the gate fix, and what it exposed

Two attempts, both reverted. The tree is at HEAD; this records what they
established, because the second result is the useful one.

**Attempt 1 — the HDL expression, latch sampled directly.**
`!ioreq_tw3 && z80_clock_high && (ula_io || (contended_addr && !cpu_mreq))`,
with `ioreq_tw3` latched from `ula_io` on the rising clock edge alongside
`mreq_t23`.

The load-bearing defect moved: the contended-page pair gap went from
**0.00 to −6.39** against FUSE's **−6.53**. The engine separated `$40FE`
from `$40FF` for the first time, in the right direction and nearly the
right size. But `$C0FE` stopped contending altogether — 15.73 where FUSE
wants 18.52, 18,432 samples wrong — because the latch asserted half a
T-state early and cancelled the contention `T2` is supposed to charge.
Total disagreement 39,639 against HEAD's 30,741.

**Attempt 2 — the latch delayed by a half-cycle.** `IOREQTW3` is high for
`TW` and `T3` and low for `T2`; `/IORQ` falls *mid-*`T2`, after the clock
edge the HDL samples on, while our latch runs at the end of the tick when
the pin has already moved. Taking the pre-edge value should restore the
signal its name describes.

It produced numbers **identical to HEAD, to the digit**. That is the
finding.

**Why, and it is structural rather than a polarity slip.** Our gate is
level-held: contention stalls the CPU until the delay table frees it, and
while stalled `track_z80_clock` does not run, so neither latch clocks. A
single contention event therefore spans a whole 6-of-8 window — through
`TW` and `T3` and out the other side. By the time the latch can take,
`IORQ` has gone. There is never anything left for `IOREQTW3` to cancel.

FUSE, by contrast, charges *discrete* delays at four separate points and
re-reads the table at each. `C:1 C:3` versus `C:1 C:1 C:1 C:1` is a
statement about **how many separate times** the table is consulted — and a
model that absorbs one whole window per event cannot express the
difference, whatever the cancellation term does.

So the I/O shape is not reachable by editing the gate expression. It needs
the stall model to charge per-T-state rather than per-window, which is a
change to the same machinery `MREQT23` sits on — and that is very likely
the same reason the latch measures +1 T-state per contended `M1` pair while
the HDL says it should be required. **The two open threads are probably one
thread.**

Stopped there rather than trying a third variation on the gate: two
attempts had already produced one partial fix and one no-op, which is the
shape the cadence rule says to reset on.

## Correction: the stall model was never the problem

The section above concluded that our level-held stall cannot express
`C:1 C:3`, and proposed a fork over charging per-window versus
per-T-state. **That was wrong**, and the HDL says so in four lines:

```verilog
always @(posedge clk7) begin
    if (CPUClk && !CLKContention) CPUClk <= 0;
    else CPUClk <= 1;
end
```

`CPUClk` is *held high* while contention persists. The HDL is level-held
too. Our stall model is the same kind as the silicon's, RULES.md clock
rule 3 is not in question, and no re-architecture is implied.

That reduces the question to something mechanical: given identical pin
sequences, does our gate produce the same `CPUClk` waveform as the HDL's?

## The gate-level harness, and three Z80 defects

`crates/ferranti-ula-6c001e/tests/hdl_gate_reference.rs` transcribes the
HDL's contention block and runs it as an executable model — no ROM, no CPU,
no frame, at the half-cycle resolution the disagreement lives at.

A transcription is only another reading, which is what put two failed
attempts in the tree. What makes this one usable is an **independent
acceptance test**: it must reproduce FUSE's four-way table for every
arrival phase under a *single* rotation shared by all four classes. Until
it does, a mismatch means the transcription is wrong. Four classes with
four different shapes cannot be rotated into agreement by luck.

It failed three times, and **every failure was in the Z80's pins, not in
the ULA**:

1. **The CPU advanced on one clock edge instead of two**, making every
   T-state cost two. Mine, in the harness.
2. **`/IORQ` released a T-state early** — at the end of `TW` rather than
   the end of `T3`. Ours, in `zilog-z80`. With the port address still on
   the bus, `IOREQTW3` releases early and a contended port re-arms the
   address decode for the final T-state, collapsing `C:1 C:3` toward
   `C:1 C:1 C:1 C:1`.
3. **`/IORQ` asserted half a T-state early** — on `T2`'s edge rather than
   half a clock after the address is stable, which is Zilog's own wording.
   `IOREQTW3` then latches *before* the contention it is meant to allow has
   been charged, and a ULA port outside the contended page stops contending
   at all.

Defects 2 and 3 each name `uncontended, ULA` as the failing class — exactly
the class the engine gets wrong. Defect 2 is corroborated three ways: the
acceptance test, the Zilog *Z80 CPU User Manual* (UM008011-0816), "Input or Output Cycles"
(like a memory read, wait state inserted between `T2` and `T3`), and the Z80 bus
model paired with the HDL at `zx_ula/fpga_version/ula_test_for_ise_and_isim/
cpu.v`. Defect 3 is the acceptance test plus Zilog; note that `cpu.v`
*disagrees*, driving `/IORQ` across the whole of `T2` — but it is testbench
stimulus, not an authority on Z80 pin timing.

**So the contention gate was probably never the bug.** Two attempts to fix
it failed because the defect was upstream, in the CPU's pins.

## What is still not explained

Applying the fixes and measuring, each one trades one port-class pair
against the other, and a uniform **+1 T-state** survives every
configuration:

| configuration | contended pair gap | uncontended pair gap |
|---|---|---|
| HEAD | 0.00 (want −5.10) | 6.94 (want 6.05) |
| `/IORQ` held through `T3` + HDL gate + `MREQT23` | −8.01 (want −8.24) | 0.00 (want 2.73) |
| …and `/IORQ` asserted mid-`T2` | 0.00 (want −5.83) | **6.94 (want 6.87)** |

Each configuration nails one pair and loses the other, and in every one of
them the `N:4` classes — which have no I/O contention at all and are pure
`M1` memory contention — sit exactly **+1** high whenever `MREQT23` is
wired in. That +1 is the same residual that has blocked the latch from the
start, it is a *memory*-contention effect with no I/O in it, and it is now
the single unexplained quantity. Nothing was landed; the tree is at HEAD.

## The `+1` localised, and the gate's defects named

**The reference and FUSE agree on memory contention.** Eight back-to-back
`NOP`s out of contended RAM — pure `M1`, no I/O anywhere near it — through
the HDL model against FUSE's `contend_read(pc, 4)`: exact agreement at all
eight phases, and at the same rotation `(1,1)` the four-way I/O table
settled on. So the gate-level source and the reference emulator are
consistent across both cases under one alignment. The residual is ours.

**Driving the engine with the model's own pins names it exactly.**
`the_engine_gate_against_the_hdl_model` runs `FerrantiUla::tick` through
the same synthetic pin sequences the model uses, at the same half-cycle
resolution. Because the pins are *given* rather than produced by our Z80,
any divergence is the gate's alone — which is the entanglement that sank
both earlier attempts:

| case | engine against model |
|---|---|
| `NOP` ×2 — pure `M1` | **exact** |
| `$40FF` contended, odd | **exact** |
| `$C0FF` uncontended, odd | **exact** |
| `$40FE` contended, ULA | **uniformly +6 T-states** |
| `$C0FE` uncontended, ULA | **uniformly −1 T-state** |

Memory contention is right. Both non-ULA port classes are right. **Every
defect is in the ULA-port path**, and there are exactly two: a missing
`IOREQTW3` cancellation, worth a whole contention window (+6), and an I/O
contention window one T-state short (−1).

Only every second phase is scored. A Z80 T-state is two ULA ticks, so the
CPU always enters an M-cycle on the same parity; the odd column is a state
the real machine never occupies, and the engine's flat no-contention
reading there is an artefact of driving it into one.

## `MREQT23` resolved: the latch is not needed

The harness now covers plain memory M-cycles — `LD A,(HL)` and
`LD BC,(nn)`, the two cases the re-arm bug was originally diagnosed on. The
model reproduces FUSE exactly on both, at the same rotation `(1,1)` every
other case shares; four independent case families now agree under one
alignment, which is what makes it an alignment rather than a fitted
constant.

Against that model, driven with the model's pins, **the engine is exact on
both** — with the *current* gate, `!cpu_mreq` live, no latch:

| case | engine against model |
|---|---|
| `NOP` ×2 | exact |
| `LD A,(HL)` | **exact** |
| `LD BC,(nn)` | **exact** |

The re-arm bug does not reproduce when the pins are right. And our pins are
not right: `tick_mem_read` releases `/MREQ` at the **end of `T2`**, a full
T-state early, while the contended address is still driven — which is
precisely the "`MREQ` deasserts while the contended address is still on the
bus and the gate re-arms" mechanism this record opened with. The write path
does the same half a T-state early, at `T3Rise`.

So `MREQT23` was a fix for a Z80 pin defect, applied to the ULA. That is
why it improved the timing survey (it cancels a real over-charge) *and*
cost a T-state elsewhere (it over-corrects where the pins happen to be
right), and why no amount of work on the gate ever reconciled the two. The
latch stays unwired, and this closes it — not as a trade, but because the
defect it compensates for is somewhere else.

## Everything that is actually wrong

All five are now evidenced at gate resolution, against a model that
reproduces FUSE across four case families under one alignment:

**Z80 pins** (`zilog-z80`)

1. `/IORQ` asserted half a T-state early — on `T2`'s edge, not half a clock
   after the address is stable.
2. `/IORQ` released a T-state early — end of `TW`, not end of `T3`.
3. `/MREQ` released a T-state early in memory reads — end of `T2`, not end
   of `T3`. The write path releases half a T-state early at `T3Rise`.

**ULA gate** (`ferranti-ula-6c001e`), both in the ULA-port path only

4. No `IOREQTW3` cancellation — `+6` T-states on a contended-page ULA port.
5. I/O contention window one T-state short — `−1` on an uncontended-page
   ULA port.

**Not wrong:** memory contention, both non-ULA port classes, the frame
origin, the delay table, and the stall model. And `MREQT23`, which should
stay out.

## Retraction: the engine-scoring half of the harness is unsound

The table above — `NOP` exact, `$40FE` +6, `$C0FE` −1, and everything that
followed from it — **cannot be relied on**. `driver.rs` calls `tick_ula()`
*before* `tick_cpu_and_bus()`, so the real gate always sees the pins left
by the previous CPU tick. `engine_cost` feeds it the current entry, which
shifts the comparison by a half-cycle.

That is precisely the width of the window `IOREQTW3` opens and closes in,
so the error changes the verdict on the two ULA-port classes and leaves
everything else looking right. The tell was there and was missed: with all
five pin fixes and the gate fix applied, the harness reported six of seven
cases exact while the frame-wide differential reported the contended-page
pair *over*-separated at −12.29 against a wanted −6.96. Two instruments
disagreeing is a fact about the instruments, and the frame-wide one has
been pinned to FUSE and to the interrupt; this one had not been checked
against the machine at all.

**What survives.** The model-against-FUSE tests are untouched by this —
they involve no engine, no driver and no offset. So these still stand:
the HDL model reproduces FUSE's four-way port table, its `M1` contention,
and `LD A,(HL)`/`LD BC,(nn)`, all under one shared rotation; and the five
Z80 pin defects, which were read off `bus_pin_waveform.rs` against Zilog
rather than through this harness.

**What does not.** Every claim about *where the engine differs* — the +6,
the −1, "memory contention is right", and "MREQT23 is not needed". That
last one is the costly retraction: it was the conclusion that closed a
months-old parked decision, and it rested on `NOP`, `LD A,(HL)` and
`LD BC,(nn)` measuring exact through this harness. They may or may not.

Naively lagging the pin feed is *not* the fix — tried, and it made every
case worse, because during a stall the CPU does not tick and the lag must
not accumulate. Three attempts were made on this and each was worse than
the last; nothing was landed.

## A sound instrument, at last

`machine-sinclair-zx-spectrum-48k/tests/ula_gate_vs_hdl.rs` synthesises
nothing. It runs the real machine and records what the ULA is given and
what it decides **from inside `FerrantiUla::tick`**, then replays that
recording through the HDL model. There is no tick order to get wrong,
because the recording is taken at the one point where the question has a
definite answer. The model moved into the crate (`hdl_model.rs`) so there
is exactly one transcription rather than two that can drift.

It caught its own first bug within minutes, which is the point. The
recorder initially captured `e.pixel` *after* `tick_rendering` advanced it,
while the gate indexes `DELAY_TABLE_48K` by the value *before* — a
one-pixel shift that exactly cancels the known one-pixel rotation between
our table and the HDL's `hc[2]|hc[3]`, and so reported perfect agreement
that was not there. Fixed, and the recorder now has its own gate
(`the_recorder_records_what_it_claims`).

## `MREQT23` is required, and this settles it

With the latch **unwired**, the engine diverges from the HDL at 61 of 400
half-cycles on the non-ULA port classes, and the trace says exactly why:

- where `/MREQ` is **active** (`T1`), the model contends and the engine
  does not;
- where `/MREQ` is **inactive** (`T2`/`T3`), the engine contends and the
  model does not.

Both key off "MREQ inactive", but the model keys off the *latch* and the
engine off the live pin — so the engine contends after the access instead
of at the start of it. Smith's `T1` detection is A14 high with A15 and
`MREQT23` low; keying off the live pin cannot express that.

Wiring the latch takes those two classes to **0 divergences**. Adding the
`IOREQTW3` cancellation and the folded `Nor1`/`Nor2` expression takes
**all four classes to 0** — the engine's gate matching the gate-level
source exactly, half-cycle for half-cycle, on the real machine.

The earlier retraction was right to re-open this. The claim before that —
"`MREQT23` is not needed" — was wrong, and came from the broken harness.

## And the finding that reframes the problem

**Matching the HDL costs one T-state per contended M-cycle against FUSE.**
With the gate matching the HDL exactly, the frame-wide differential — which
is pinned to FUSE and to the interrupt-derived origin — reports every class
uniformly `+1`, including the `N:4` classes that have no I/O in them at
all. Reverting the gate returns it to exact.

So the engine can match the HDL *or* FUSE, not both. The two authorities
disagree by one T-state on contended memory access, and every harness that
claimed otherwise had a free parameter absorbing it:
`the_hdl_model_reproduces_fuse_*` searches for a rotation, finds `(1,1)`,
and reports exact — a 16-way rotation search can absorb a uniform
one-T-state offset without trace. That is now the third time a fitted
alignment has hidden a real error here, after `SAMPLE_LEAD` and the
oracle's `delay_at` origin.

Confirming it: rotating `DELAY_TABLE_48K` by one pixel to match the HDL's
window takes the gate-level divergences to zero and leaves the frame-wide
numbers **byte-identical**. A one-pixel shift is invisible at T-state
resolution because `z80_clock_high` only samples alternate pixels — so that
rotation is unevidenced either way, and was reverted.

Both latches are now computed and maintained but **not consulted**, with
the wiring written out in a comment. Nothing else changed; the tree
measures identically to before at the frame level.

## Settled: FUSE contends three T-states before the HDL

Both sides anchor to the same event, and neither anchor is fitted. FUSE's
frame T-state 0 **is** the interrupt. The HDL asserts `msk_int_n` at
`vc == 248, hc == 0`, and from `vc = 248` to `vc = 0` is
`(312 − 248) × 448 = 28672` `clk7` cycles — **14336 T-states**, exactly
libspectrum's `top_left_pixel` for the Ferranti 5C/6C. The two geometries
agree about where the display sits relative to the interrupt, so the
mapping is forced rather than chosen.

Scored that way, frame-wide (`hdl_vs_fuse_anchored.rs`):

| offset applied to the HDL | mismatched T-states of 69,888 |
|---|---|
| 0 | 12,672 |
| **+3** | **0** |

They describe the **same window** — identical shape, identical duty — with
FUSE's opening exactly **three T-states earlier**. FUSE contends from
14335; the HDL's `hc[2]|hc[3]` first permits it at 14338.

**Three is not a new number.** The retracted section at the top of this
record derived it by hand — 14335 against 14338 — and was reverted because
implementing it cost two survey cases. `sinclair-ula-7k010e` carries the
same gap in a comment: the 128K contends from T=14361 while the first fetch
is at T=14364. That work was right about the gap and wrong about what to do
with it. It is now anchored rather than inferred, and gated.

So the `+1` the engine shows against FUSE when its gate matches the HDL is
not a bug in either — it is this displacement, seen through instruction
costs. **The engine cannot match both, and the question is which authority
governs**, not which code is wrong.

## Confirmed against the real Verilog

Everything above rested on a transcription, and a transcription is only a
reading. So the actual gates were simulated — Icarus Verilog against the
vendored `zx_ula`; benches and results in
`crates/ferranti-ula-6c001e/tests/verilog/`.

**The window opens at T-state 14338 after `/INT`, then every 8.** Exactly
what the transcription predicted, and exactly 3 after FUSE's 14335. The
displacement is real silicon behaviour, not a misreading of the source. The
address decode checks out alongside it: `$4000` with `/MREQ` inactive
stalls every 8 T-states, `$C000` never stalls.

**The ULA-port path exists and is even-port-only.** With `/IORQ` pulsed for
five `clk7`, `$C0FE` stalls at even pulse phases and `$C0FF` never does.
It stalls exactly *once*, which is the tell rather than a disappointment:
the pulse period is eight `CPUClk` periods, so the alignment holds only
until the first stall stretches the clock and destroys it. Enough to
confirm the path and its even-port gating; not enough for per-class costs.
Those need a bench driving real Z80 M-cycles with the CPU clocked by
`clkcpu`, so stalls feed back as they do in hardware.

A static `/IORQ` cannot test this at all — `ioreqtw3` latches low on the
first `CPUClk` rise and disarms the gate permanently, which is the
cancellation working. That trap is recorded in the bench's README because
it reads exactly like a refutation.

## Next

1. **Decided: FUSE governs.** See
   [`fuse-governs-the-contended-window.md`](fuse-governs-the-contended-window.md).
   The three-T-state divergence from the gate-level source is deliberate and
   recorded. The consequence for the work below is that **the derived gate
   change does not land at all**. Measured: with the gate in, no window
   phase of the sixteen reconciles it with FUSE — best is 44,355 disagreeing
   samples against 30,741 for the shipped gate. Window agreement is
   necessary but not sufficient; the HDL also charges contention at `T1`
   where FUSE charges at the M-cycle start, which is a structural difference
   rather than a phase. The latches stay computed and unconsulted.
2. Then land the gate, whichever way that goes. The gate change is fully
   derived and verified against the HDL; only its disagreement with FUSE
   blocks it.
3. The five Z80 pin defects are independent of all this and still stand,
   from `zilog-z80/tests/bus_pin_waveform.rs` read against Zilog. They were
   not landed because they cannot be judged until the above is settled.
4. Only then the floating bus. Still untouched — floatspy reads `$00FF`,
   which no I/O change can reach.
2. Reconcile `MREQT23` with the HDL. The HDL requires the latch; our
   measurement says wiring it costs one T-state per contended `M1` pair.
   One of the two is wrong, and the HDL now gives a gate-level model to
   diff the engine against rather than a survey score to trade off.
3. Find the third error. It is in the floating-bus path, it is not the
   sample lead, the pattern phase, or I/O contention, and it is masked by
   the contention bug. FUSE's `spectrum_unattached_port` is the reference
   implementation to derive against — read it as a whole model rather than
   comparing constants.
2. Establish whether floatspy's self-test passes on **real 48K
   hardware**. This is the single observation that would settle whether
   our burst-read failure is a defect or a convention disagreement, and
   it is worth more than further inference. An FPGA machine (Spectrum
   Next) will not answer it — the floating bus is precisely where
   reimplementations diverge.
3. Re-land the contention fix and the derived sample lead together.
4. Re-capture the Spectrum catalogue once, against code that is right on
   both axes. The 39 hashes captured on 2026-08-10 were discarded for
   exactly this reason.

## The contradiction resolved: the probe is immune, the sync is not

The record above kept treating Float48K's movement under a contention
change as impossible, because the probe's timed window touches nothing
the gate can reach. **The window really is immune. The sync is not**, and
that is where a contention change gets in.

Both halves of the claim are now measured rather than argued.

**"Runs uncontended" is true, and it is not an inference.** `Float48k.tap`
decodes to a `CODE` block at 60000 plus a BASIC-POKEd routine at `$F230`.
The POKEd routine is a run of `NOP`s, one trim instruction — `NOP`,
`RET NZ`, `INC HL` or `LD A,0` for a residual delay of 4, 5, 6 or 7 — and
a `RET`. The second ISR at `$EAC7` is `LD BC,$0251`, a 593-iteration
`DEC BC`/`LD A,B`/`OR C`/`JP NZ` loop, `LD HL,0`, `CALL $F230`, `XOR A`,
`IN A,($FF)`. Every address is `$8000`+ or ROM; the port is odd and
uncontended. Instrumenting the engine's cumulative contention-stall
counter and reading it at both ends of the window gives the same value
every iteration:

```text
INTACK pc=EAC7 t=55555 hc=222222 hc%4=2 stalls=648684 odd=19736
FLOATREAD pc=EAD9 t=69881 hc=279526 hc%4=2 stalls=648684 odd=19736
```

Zero contention events between the sync and the read.

**"Syncs on the interrupt" is false.** `hc` counts quarter-T-states
(`cpu_divisor: 4`) and the CPU is scheduled at `hc % 4 ∈ {0, 2}`, two
ticks per T-state. The sync acknowledge lands at `hc = 222224` under #880
and `hc = 222222` under `d7afe4a7` — **half a T-state apart**. A
contention stall skips scheduled CPU edges, and an *odd*-length skip
leaves the CPU on the opposite phase for good. Stall run-lengths:

| gate | run lengths | odd episodes |
|---|---|---|
| `d7afe4a7` | 1, 3, 5, 7, 9, 11 and evens | **19,736** |
| #880 | 2, 4, 6, 8, 10, 12 | **1** |

The odd episodes under `d7afe4a7` cluster at `$0xxx` (9,867) and `$7xxx`
(9,857) — the ROM's `IN A,($FE)` keyboard scans meeting the old
`(cpu_iorq || z80_iorq_prev) && ula_io` half-cycle approximation. `HALT`
quantises the interrupt to a four-T-state refetch boundary but preserves
sub-T-state phase, so a slip picked up in the BASIC interpreter and in
the probe's own contended screen paint (`$4000`/`$5800`, before the `DI`)
survives the sync intact.

**So #880 is not a regression on this probe.** Under `d7afe4a7` the
sample T-states run 69881, 69882, 69883, **69885, 69885**, 69886, 69887,
**1** — a duplicate and a skip. Engine T-state 0 is never sampled at all,
and the "14337" it prints is the iteration after the one it missed. Under
#880 the sweep advances exactly one T-state per iteration and reports
14336.

**One correction to this record falls out.** The claim above that
Float48K "rides on the even-port class" through its own `OUT ($FE)` is
wrong: that `OUT` is at `$EAA8`, before the first `HALT`. The real
coupling is the ROM's keyboard scans, which run before the sync.

> **RETRACTED.** This paragraph also claimed `floatspy_selftest_ok`
> *passes* at HEAD, and that the "FAILS 48,207 of 49,152" reading was
> stale. That was wrong, and the way it was wrong is worth keeping. The
> run behind the claim did not set `EMU198X_SPECTRON_RESULTS_DIR`, and
> `tape_smoke` skips the Spectron comparison entirely when that variable
> is unset — "Unset → that extra check is skipped". The test reported
> `ok` because it had nothing to compare against. Re-run with the
> variable set, on `origin/main` and again with the boundary-sample fix,
> it fails identically at **48,207 of 49,152** both times. So the
> original reading stands, and the failure is neither stale nor a
> regression.
>
> A test harness that silently degrades to a pass when its oracle is
> absent is the same family as `a-gate-nobody-runs-is-a-silent-gate.md`,
> and it is now the fifth instrument in this campaign to report something
> other than what it measured.

## Where the remaining two T-states are not

Not the sample instant, and now for both instruction shapes.
`the_in_path_samples_the_bus_where_fuse_does` only ever covered
`IN A,(C)` (`ED 78`), whose I/O M-cycle opens eight T-states after the
instruction arrives. Float48K reads through `IN A,(n)` (`DB FF`), which
opens at seven. `the_in_a_n_sample_instant_matches_fuse` scores that
geometry the same way and gets **0 wrong of 76,248** arrivals. With the
bus pattern already byte-exact frame-wide, the read is eliminated at both
ends and the residual is in the **arrival**.

A tempting non-fix, recorded so it is not tried again: dropping
`floating_bus_read`'s `ORIGIN` from 14336 to 14335 puts Float48K on
14337 *and* makes `floatspy_runs_to_completion` pass, with
`io_contention_oracle` untouched. In that expression `ORIGIN` and
`IO_READ_DATA_LATCH_LEAD_TSTATES` are the same arithmetic, so this is
moving the sample lead by one — which
`the_in_path_samples_the_bus_where_fuse_does` forbids, and which is the
fitted-parameter-absorbs-a-real-error shape for the fourth time on this
problem. Not landed.

## The `HALT` acknowledge, derived — and one defect found

`halt_interrupt_oracle.rs` scores the interrupt acknowledge against FUSE
1.7.0 at every phase of the `HALT` refetch grid. FUSE's model is three
pieces of vendored source rather than a constant: `HALT` is a plain
four-T-state `M1` that refetches itself (`opcodes_base.c:523`), the frame
event wraps the counter and calls `z80_interrupt()` in the same handler
with events running only between instructions (`spectrum.c:91`), and
leaving `HALT` costs **nothing** — `if( z80.halted ) { PC++; z80.halted =
0; }`, then 7 + 3 + 3 + 3 + 3 = **19** T-states in IM 2 (`z80.c:202`).

Everything is stated relative to the engine's own `/INT` assertion, so
the harness never touches the contested `ORIGIN`.

| phase of grid vs `/INT` | acceptance instant | acknowledge cost |
|---|---|---|
| 1, 2, 3 | matches FUSE | **19 — matches FUSE** |
| 0 | **4 T-states late** | 19 — matches FUSE |

**The acknowledge's cost is exact; the acceptance instant is not.** The
engine requires `/INT` to be asserted strictly *before* an instruction
boundary where FUSE accepts one asserted *at* it, so a `/INT` coinciding
with a refetch boundary costs a whole extra refetch. That is a sixth
Z80-side defect, alongside the five pin defects already listed.

**It does not explain Float48K.** The probe's second sync lands on a
phase where the two agree, and a four-T-state error on both syncs would
move the sweep by eight, not two. So the acknowledge is now eliminated
too, and the arrival question narrows to what happens *between* the two
syncs.

Two tests in that file are `#[ignore]`d against this divergence —
`the_acknowledge_begins_at_the_first_refetch_boundary` and
`the_int_to_handler_latency_matches_fuse`. They are listed here so the
ignore is not forgotten, per `a-gate-nobody-runs-is-a-silent-gate.md`.
Weakening them to match would pin the divergence in; asserting current
behaviour would make a wrong answer the gate.

**Next on this thread.** The chain between Float48K's two syncs is tuned
to within a few T-states of a frame — `LDIR` of 3325 bytes is 69,820
T-states, and the `NOP` at `$EAB8` is a pad. The engine re-enters the
first ISR a *variable* number of times (three at #880, one at
`d7afe4a7`, zero on some iterations), which means the chain is landing on
the wrong side of that margin. That is where to look next.

## The origin, re-measured: `/INT` rises at 55552, not 55553

"The origin, settled" above is **withdrawn**. It rests on a mismeasurement,
and the instrument that produced it was passing on two cancelling errors.

`the_frame_origin_is_pinned_by_the_interrupt` found the `/INT` edge by

```rust
machine.advance_tstates(1);
if now != prev { edges.push((machine.tstate_in_frame(), now)); }
```

which reads the level *after* advancing and so names the T-state **after**
the one the edge fell in. Stepped a master tick at a time instead, the pin
rises at the first master tick of engine T-state **55552** — `hc = 222208`,
which is exactly `4 × 55552`. The test reported 55553.

That single T-state is load-bearing, because the test then asserted
`69888 − onset == ORIGIN`, and `69888 − 55553 = 14335` is the value the
file scores contention against. **A one-too-high onset was being compared
against a one-too-low origin, and the test passed on the cancellation.**
Measured properly, the interrupt-derived origin is `69888 − 55552 =`
**14336** — which is libspectrum's `top_left_pixel` and the constant
`floating_bus_read` already uses.

Three things follow, and only the first is a conclusion.

**The two origins were never the pair this record thought.** The
floating-bus origin and the interrupt anchor *agree*, at 14336. The
outlier is the contention gate, which scores 0 of 297,222 against FUSE
only at 14335. So the open question is no longer "which of our two
origins is right" — both are now measured and neither is fitted — but
"why does our contention gate need an origin one T-state before our own
interrupt edge".

**This is the fourth time.** After `SAMPLE_LEAD`, the oracle's `delay_at`,
and the HDL harness's rotation search, a free or mismeasured parameter has
absorbed a real error. The pattern is worth more attention than any of the
four individually: *every instrument in this campaign that was not
measured at half-cycle resolution has been wrong by half a T-state or
more.* The `HALT` differential had the same defect in its own `/INT` and
`M1` readings and is now stepped a master tick at a time; its verdicts
were unaffected because every interval it scores is a difference, but its
printed T-states were not the machine's.

**And the obvious inference is wrong, which was worth two minutes to
find out.** If the fitted origin had been hiding a real error, then
`MREQT23` — which the HDL requires, and whose wiring has read as a
uniform "+1 T-state" regression throughout this record — should come good
at the true origin. Measured, with `EMU198X_IO_ORACLE_OFFSET` pinning the
origin:

| gate | origin +14335 | origin +14336 (interrupt-derived) |
|---|---|---|
| no latch (shipped) | **0 of 297,222** | 76,806 |
| `MREQT23` wired | 60,483 | 16,128 |

The latch is dramatically better at the true origin than at the fitted one
— 16,128 against 60,483 — which is real evidence that the origin error was
distorting every previous judgement of it. But it is not zero, and the
shipped gate at +14335 still is. So the latch stays out, the story "the
fitted origin was hiding a correct latch" is **false**, and nobody needs
to run this experiment again.

`the_frame_origin_is_pinned_by_the_interrupt` is `#[ignore]`d against the
divergence it now correctly reports, and listed here so the ignore is not
forgotten.

## Float48K's two syncs are a convergence loop, not jitter

The re-entry of ISR #1 that this record noted as varying between builds is
not noise. It is the probe's method, and decoding it explains what the
engine is doing wrong.

ISR #1 runs `EI` at `$EAAC` and then `LDIR` of 3325 bytes — 3324 × 21 + 16
= **69,820** T-states — into a `NOP` at `$EAB8` and a `DI` at `$EAB9`.
Adding the acknowledge, the `JP` at `$C1C1` and the three register loads
puts the end of that `NOP` at **69,887** T-states after the interrupt was
accepted, one short of a frame. So:

- if the interrupt was accepted `A` T-states after `/INT`, the `NOP` ends
  `A − 1` T-states after the *next* `/INT`;
- when `A ≥ 1` that `NOP` boundary is at or after `/INT`, the interrupt is
  taken again, and the new offset is `A − 1`;
- when `A = 0` the `NOP` ends one T-state early, the `DI` closes the
  window, and the program proceeds.

**The loop is a decrement-until-zero.** It exists to strip the four-T-state
quantisation that `HALT` leaves behind, and it lands the second sync on an
exact frame boundary. The `LD A,R` at `$EAC3` — 9 T-states, the only odd
cost in the tail — is the fine adjustment that makes the arithmetic come
out.

The engine cannot reach the fixed point. Its acceptance test requires
`/INT` to be asserted strictly *before* the boundary, so at `A = 1` it
declines the interrupt that FUSE takes, and the loop terminates one short.
The trace shows exactly that: acknowledge offsets of 4, 3, 2, 1 on
successive re-entries, terminating at 1 where FUSE terminates at 0.

That is the same defect `halt_interrupt_oracle` isolates on the phase
where `/INT` coincides with a refetch boundary — so it is **not** confined
to one phase in four after all. The convergence loop *drives the machine
into that phase deliberately*, every iteration. The earlier note in this
record that the defect "does not on its own account for Float48K's two
T-states" was written before the loop was decoded; it accounts for one of
them, at the second sync.

**Where the defect lives, at half-cycle resolution.** The refetch `M1`
edges fall at engine T-states 55548, 55552, 55556. `/INT` rises at the
first master tick of 55552 — the same tick as an `M1` edge. But the CPU's
end-of-instruction interrupt check runs at tick `hc = 222206`, **two
master ticks earlier**, so it has already committed to another refetch.

Reordering `feed_irq()` before `tick_cpu_and_bus()` in the shared driver
does **not** fix it and was reverted: at tick 222206 the ULA has not
raised `/INT` yet either, so the CPU sees the same value in both orders.
The question is why the check runs half a T-state before the `M1` edge it
belongs to — which is a `zilog-z80` state-machine question, in the same
family as the five pin defects already listed, and the next thing to
settle.

## Resolved: the interrupt was sampled half a T-state early, twice over

The convergence loop above named the defect and the `HALT` differential
located it. Both halves are now fixed, and the campaign's central symptom
is gone.

**Two stacked half-T-state lags on the same signal.**

1. `Z80` sampled `/INT` on the **retiring instruction's last
   half-cycle**, not at the instruction boundary — the `T1`↑ that starts
   the next `M1`.
2. The Spectrum driver called `feed_irq()` **after** `tick_cpu_and_bus()`,
   so the CPU read the pin as the ULA had left it one scheduled edge
   earlier.

Correcting either alone measures as **no change at all**, which is why
the `feed_irq` reorder was tried, found inert and reverted earlier in
this record. At the tick where the old check ran, the ULA has not raised
`/INT` in either order; at the tick where the new check runs, the stale
feed still hides it. Only both together move anything. That is a shape
worth remembering — a real defect that reads as "not it" under either
half of its own fix.

**What moved.** Nothing regressed:

| instrument | before | after |
|---|---|---|
| ZXSpectrum4.net timing survey | 8 of 69 failing | **0 of 69** |
| `halt_interrupt_oracle` | 2 of 4 failing (`#[ignore]`d) | **4 of 4** |
| Float48K | 14336 | **14337**, its expected value |
| `float_bus_oracle` | 7 of 7 | 7 of 7 |
| `io_contention_oracle` | 0 of 297,222 wrong | 0 of 297,222 wrong |
| ZEXDOC / ZEXALL / Tom Harte | pass | pass |
| 48K and 128K crates | green | green |

The survey is the load-bearing corroboration, and it had been describing
the answer for some time without anyone reading it that way: seven of its
eight surviving failures disagreed on **`R` alone, each by exactly one**.
An interrupt accepted one instruction late runs one more `M1` fetch, and
`R` counts it. The survey knows nothing about floating buses, contention
or Float48K, so its going to zero is independent of everything else here.

The two `#[ignore]`s this record was carrying against
`halt_interrupt_oracle` are removed, and the survey's ratchet is now a
zero-failure gate rather than a budget.

**The decision, and what it does not settle.** Matching FUSE here means
declining Zilog UM0080's literal wording — "the rising edge of the last
clock cycle at the end of any instruction", which is earlier than both
the old behaviour and the new one. That is recorded on its own terms in
[`zilog-z80-samples-int-at-the-instruction-boundary.md`](zilog-z80-samples-int-at-the-instruction-boundary.md),
in the CPU's decision folder rather than only here, because `zilog-z80`
is shared and the next machine to hit it will not read the Spectrum's
record. It is **adopted, pending cross-machine review**: the Spectrum
cannot vary the axis that matters, because its `/INT` assertion instant
is fixed by the raster. A second Z80 machine whose interrupt comes from
somewhere else — a gate array, a CTC, a VDP — exercises the same
sampling instant against a different assertion instant, and that is the
test that would settle it.

**What is still open.** Float48K now reads 14337 where FUSE reads 14338,
so one T-state remains — but it is the only one, and it is no longer
entangled with contention, the floating-bus read, or the acknowledge.
Also still open, and now better posed: the interrupt-derived origin
measures 14336 while the contention gate scores zero against FUSE only at
14335 (`the_frame_origin_is_pinned_by_the_interrupt`, `#[ignore]`d against
that divergence).
