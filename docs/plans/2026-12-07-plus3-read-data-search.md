# Clock the initial Spectrum +3 Read Data search

The #1831 replay established an initial Read Data delay of 1.248 ms at every
phase in Emu198x. MAME waited 18.952, 143.952, and 18.952 ms for the same
sector at three motor phases. Fuse 1.7.0's initial Read Data path scans for
CHRN before beginning data delivery and bounds the search at two indexes.
The Spectrum qualification concerns the initial sector of MFM Read Data.
Sector images supply an ordering but no exact angular positions.

1. In the standalone controller, use the spindle and index clock in
   `crates/emu198x-nec-upd765a/src/read_id.rs` for the initial Read Data
   search. Route the matching ID into `start_read_preamble` in `src/lib.rs`.
   Exercise first-byte phase, full-turn repeat, wrong CHRN, media change,
   READY loss and the same byte spacing and overrun boundary after handoff.
2. Preserve the existing controller payload prefix. In the Spectrum
   runtime's `src/snapshot.rs`, restore the in-flight search using the
   timing extension and keep readers for existing +3 snapshots. Run
   snapshot tests before and after detection of the ID, and test older
   snapshots during Read ID and byte transfer.
3. Qualify the rotation replay with the published controller, then run the
   stock-ROM loader and repeat the test for non-opted-in hosts. Compare
   search observations separately from delivery cadence.

## Missing-ID control

With the generated nine-sector track, ask MAME 0.289 for R=10. At
500, 575 and 700 ms after motor-on, the controller reports status
`40 04 00` after 300.004, 225.004 and 300.004 ms. The blank-track
control returns `40 01 00` at the same delays. The 4 µs poll interval
sets the resolution. Neither command produces a payload byte.

On the nine-sector fixture, equal ID spacing puts sector 7 at
144.444 ms after index. At a 500 ms motor delay (100 ms into a turn)
that predicts about 44.444 ms to its ID, then 1.248 ms of pre-data
time. Moving command issue 75 ms later should lengthen the wait
by 125 ms. The absolute wait differs from MAME's reconstructed
track, so the replay gates the relative phase and period.

## Observed on the clocked controller

| Motor-on delay | Sector | MAME first byte | Emu198x first byte |
| ---: | ---: | ---: | ---: |
| 500 ms | 7 | 18.952 ms | 45.683 ms |
| 575 ms | 7 | 143.952 ms | 170.683 ms |
| 700 ms | 7 | 18.952 ms | 45.683 ms |
| 500 ms | 1 | 106.312 ms | 112.350 ms |

The Emu198x status before ID detection is `30h` in non-DMA mode.
All four transactions returned 512 expected bytes. The first two
requests were 32.141 µs apart, as with the prior controller. The
stock +3 ROM also loaded all 49,152 Cybernoid bytes in the same
order as the independent reference bus recording. At 1 µs polling,
MAME showed a 31 µs first-to-second request interval at all four phases,
compared with 28 µs at 4 µs polling. The measured wait still shifted by
125 ms and repeated after a full turn.

Snapshots emitted by the v22 build resumed the original in-flight
Read ID and legacy Read Data preamble in v23. Read ID reached its
first result byte after 19,376 more T-states. Read Data reached the
same first byte of sector 7 after the same 1,427 T-states. The v23
tests also restore the clocked Read Data search and the following
preamble on the same T-state as an uninterrupted run.

Recorded ID order determines the model’s phase. Duplicate CHRN
headers still use the first represented field, as in the existing
sector-level transfer model. The rotational change covers the
initial MFM Read Data ID search. The timing of later sectors and
the physical controller’s byte-service deadline remain open.
