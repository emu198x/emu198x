# Spectrum CSW v2 playback

[Emu198x #1739](https://github.com/emu198x/emu198x/issues/1739) tracks v2. Reuse the v1 media dispatch and stock-ROM replay. BBC Micro and Electron have their own issues.

1. Add `test-data/sinclair/zx-spectrum/csw/v1-to-v2.py` to wrap the existing independent waveform, using Python zlib for Z-RLE. Commit RLE and Z-RLE recordings of the same marker waveform. Extend `crates/emu198x-spectrum/tests/script_load_pzx.rs` to show the old runtime rejects the two versions and later check the guest marker, tape position and countdown across pause and restore.
2. Extend `crates/format198x-csw/src/lib.rs` with the v2 header, RLE, and bounded Z-RLE. Check extension lengths, sample rate, compression, polarity and declared count. Keep source bytes available for a lossless copy. Verify fresh decoding against independent fixtures, count mismatches, checksums, truncation and output limits.
3. Update `emu198x-tape-playback/src/csw.rs` to use the released codec and retain the playback span bound. Compare the edge schedule of equivalent v2 recordings through the same player, including long runs and fractional ticks.
4. Move the six existing tape-playback dependencies to 0.2.0 together so the Spectrum and CPC use the same tape span and player types throughout. Run the existing TZX and CDT adapter tests. Check invalid v2 media leaves the mounted tape untouched. Run the stock 48K and 128K replay for CSW v1, v2 RLE, v2 Z-RLE and PZX, and run focused runtime, ZIP and lint checks. Merge in dependency order after CI and verify the issue closes with the Spectrum PR.
