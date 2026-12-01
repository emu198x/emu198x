# Restore Spectrum models from .z80 snapshots

1. Pin the wrong model with a modified 128K header in the .z80 adapter tests. Run it with the old parser and record the mismatch.
2. Upgrade the existing format crate in the adapter manifest and workspace lockfile. Update the adapter and its fixtures for the new machine mapping and malformed-file errors.
3. Carry the 16K model through the shared snapshot enum and the Spectrum script runner. In the runtime format matrix, restore a RAM marker from each modified model. Verify boot model selection and run the runtime snapshot format tests.
