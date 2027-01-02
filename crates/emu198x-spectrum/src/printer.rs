//! `--zx-printer` and `--printer-output`: fits a ZX Printer, and keeps what it
//! prints as PNG files.

use std::path::{Path, PathBuf};

use emu198x_runtime_sinclair_zx_spectrum::{PRINTER_SLOT, SpectrumRuntimeKind};
use emu198x_shell::{MachineCore, export::write_new_file};

use crate::app::AppError;

/// Fits a ZX Printer, for `--zx-printer`.
///
/// # Errors
///
/// When the machine hosts none.
pub(crate) fn attach(runtime: &mut SpectrumRuntimeKind) -> Result<(), AppError> {
    runtime
        .attach_zx_printer()
        .map_err(|reason| AppError::ZxPrinter { reason })
}

/// Where the printouts of a session go.
#[derive(Debug)]
pub(crate) struct Output {
    path: PathBuf,
    /// The last one written, so that the same paper isn't written twice.
    written: Option<Vec<u8>>,
}

impl Output {
    /// Checks at launch what can be checked, so that a session's printing
    /// isn't lost at its end.
    ///
    /// # Errors
    ///
    /// When `path` doesn't end in `.png`, exists already, or is in a folder
    /// that doesn't exist.
    pub(crate) fn new(path: &Path) -> Result<Self, String> {
        let fail = |reason: &str| Err(format!("--printer-output {}: {reason}", path.display()));
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        {
            return fail("a printout is a .png file");
        }
        if path.symlink_metadata().is_ok() {
            return fail("the file exists already; choose another name");
        }
        let folder = path.parent().unwrap_or(Path::new(""));
        if !folder.as_os_str().is_empty() && !folder.is_dir() {
            return fail("its folder doesn't exist");
        }
        Ok(Self {
            path: path.to_owned(),
            written: None,
        })
    }

    /// Writes the printout to a new file, and says which. A session's second
    /// printout, after a change of machine for instance, goes to `page-2.png`
    /// if the first went to `page.png`. Returns `None` if nothing is printed,
    /// or nothing since the last time.
    ///
    /// # Errors
    ///
    /// When the file can't be written.
    pub(crate) fn save(
        &mut self,
        runtime: &SpectrumRuntimeKind,
    ) -> Result<Option<PathBuf>, String> {
        // The runtime gives no picture of a blank roll, or of no printer.
        let Ok(png) = runtime.export_media(PRINTER_SLOT, "png") else {
            return Ok(None);
        };
        if self.written.as_ref() == Some(&png) {
            return Ok(None);
        }
        let path = self.free_path();
        write_new_file(&path, &png)
            .map_err(|err| format!("--printer-output {}: {err}", path.display()))?;
        self.written = Some(png);
        Ok(Some(path))
    }

    fn free_path(&self) -> PathBuf {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        std::iter::once(self.path.clone())
            .chain((2..).map(|n: u32| self.path.with_file_name(format!("{stem}-{n}.png"))))
            .find(|path| path.symlink_metadata().is_err())
            .expect("a free name")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use emu198x_runtime_sinclair_zx_spectrum::{SpectrumIssue3Ram48kRuntime, SpectrumPlus3Runtime};
    use emu198x_shell::{HostIo, NullAudioSink, NullFrameSink, NullTraceSink};

    /// A folder of its own for a test, removed afterwards.
    pub(crate) struct Folder(pub(crate) PathBuf);
    impl Folder {
        pub(crate) fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("zx-printer-{name}-{}", std::process::id()));
            std::fs::create_dir(&path).expect("folder");
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn machine() -> SpectrumRuntimeKind {
        let mut runtime =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        attach(&mut runtime).expect("the 48K hosts one");
        runtime
    }

    /// Prints a few black rows.
    pub(crate) fn print(runtime: &mut SpectrumRuntimeKind) {
        let SpectrumRuntimeKind::Issue3Ram48k(spectrum) = runtime else {
            panic!("a 48K");
        };
        spectrum.machine_mut().port_write(0xFB, 0x80);
        for _ in 0..10 {
            runtime
                .run_frame(&mut HostIo {
                    input_events: &[],
                    frame_sink: &mut NullFrameSink,
                    audio_sink: &mut NullAudioSink,
                    trace_sink: &mut NullTraceSink,
                })
                .expect("run");
        }
    }

    #[test]
    fn a_machine_that_hosts_none_says_so() {
        let mut runtime =
            SpectrumRuntimeKind::SpectrumPlus3(Box::new(SpectrumPlus3Runtime::blank()));
        let refused = attach(&mut runtime).expect_err("the +3 hosts none");
        assert!(refused.to_string().starts_with("--zx-printer: "));
    }

    #[test]
    fn a_path_that_would_fail_at_the_end_fails_at_the_start() {
        let folder = Folder::new("paths");
        let existing = folder.0.join("old.png");
        std::fs::write(&existing, "keep me").expect("write");
        for (path, reason) in [
            (existing.clone(), "exists already"),
            (folder.0.join("page.txt"), ".png"),
            (folder.0.join("none/page.png"), "folder"),
        ] {
            let error = Output::new(&path).expect_err("refused");
            assert!(error.contains(reason), "{error}");
        }
        assert_eq!(std::fs::read(&existing).expect("read"), b"keep me");
    }

    #[test]
    fn each_printout_gets_a_file_of_its_own() {
        let folder = Folder::new("files");
        let path = folder.0.join("page.png");
        let mut output = Output::new(&path).expect("free");
        let mut runtime = machine();
        assert_eq!(output.save(&runtime), Ok(None), "a blank roll");
        print(&mut runtime);
        assert_eq!(output.save(&runtime), Ok(Some(path.clone())));
        assert_eq!(output.save(&runtime), Ok(None), "the same paper");
        let first = std::fs::read(&path).expect("read");
        let exported = runtime.export_media(PRINTER_SLOT, "png").expect("export");
        assert_eq!(first, exported);

        print(&mut runtime);
        let second = folder.0.join("page-2.png");
        assert_eq!(output.save(&runtime), Ok(Some(second.clone())));
        assert_eq!(std::fs::read(&path).expect("read"), first);
        assert_ne!(std::fs::read(&second).expect("read"), first);
    }
}
