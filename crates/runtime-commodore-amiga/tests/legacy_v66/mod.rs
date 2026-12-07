//! Exact comparisons for the approved version/RTC-presence migration.
pub fn assert_migrated_save(old: &[u8], current: &[u8], rtc_added: bool) {
    assert_eq!(old.first(), Some(&66), "immutable v66 envelope");
    assert_eq!(current.first(), Some(&69), "new writer emits v69");
    // Version 69 appends the C1 bus-cycle state after the unchanged envelope.
    // A restored legacy save has no cycle in flight: two empty options.
    let (current, c1_bus_sync) = current.split_at(old.len());
    assert_eq!(c1_bus_sync, [0, 0], "no C1 cycle in flight");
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
