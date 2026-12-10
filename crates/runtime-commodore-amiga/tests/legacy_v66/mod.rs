//! Exact comparisons for the approved version/RTC-presence migration.
pub fn assert_migrated_save(old: &[u8], current: &[u8], rtc_added: bool) {
    assert_eq!(old.first(), Some(&66), "immutable v66 envelope");
    assert_eq!(current.first(), Some(&72), "new writer emits v72");
    // Versions 69–72 append C1 bus-cycle state, the CPU's prefetch interrupt
    // latch, Paula's IPL stage, the ERSY latch and a pending Copper jump after
    // the envelope body.
    // A restored legacy save has no C1 cycle in flight (two empty options).
    // The remaining tail fields are checked by their own runtime tests.
    let (current, tail) = current.split_at(old.len());
    assert_eq!(tail[..2], [0, 0], "no C1 cycle in flight");
    let changes: Vec<_> = old
        .iter()
        .zip(current)
        .enumerate()
        .filter(|(_, (old, new))| old != new)
        .collect();
    assert_eq!(
        changes.len(),
        if rtc_added { 2 } else { 1 },
        "only the version and, for original stock A500+, the RTC-presence flag may change"
    );
    assert_eq!(changes[0].0, 0);
    if rtc_added {
        assert_eq!(*changes[1].1.0, 0, "legacy clock was not decoded");
        assert_eq!(*changes[1].1.1, 1, "fitted clock is now decoded");
    }
}
