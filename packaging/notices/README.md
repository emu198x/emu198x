# Notices the packages leave out

`scripts/third-party-notices.py` reads each library's notice from its own source
package. Some projects have a licence but leave the file out of the package, so
copies from their repositories are here.

- `objc2.txt`, `profiling.txt`, `rspirv.txt`, `gilrs.txt`, `dasp.txt`: from each
  project's repository, December 2026.
- `dispatch.txt`: the project declares the MIT licence but publishes no notice.
  This is the standard text with its author's name.
- `program.txt`: the Rust standard library and the controller mappings built into
  `gilrs`, which every emulator contains.
- `mac-app.txt`: the scaling formula in the Mac app.
