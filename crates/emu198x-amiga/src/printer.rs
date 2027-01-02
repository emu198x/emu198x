//! `--printer-output` and `--printer-pages`: a printer in the parallel port,
//! and the files it fills.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use emu198x_shell::launch::LaunchError;
use epson_fx_80::PageFiles;
use runtime_commodore_amiga::{AmigaRuntimeKind, PrinterOutput};

/// Plug in a printer, if either file is asked for. Both must be new, so that a
/// mistyped name can't cost someone a file. Returns the pages, to finish when
/// the session does.
pub(crate) fn connect(
    runtime: &mut AmigaRuntimeKind,
    bytes: Option<&Path>,
    pages: Option<&Path>,
) -> Result<Option<Pages>, LaunchError> {
    if bytes.is_none() && pages.is_none() {
        return Ok(None);
    }
    // The pages first: they make no file until something is printed.
    let pages = pages
        .map(Pages::new)
        .transpose()
        .map_err(|reason| format!("--printer-pages {reason}"))?;
    let bytes = bytes
        .map(|path| {
            File::create_new(path)
                .map(|file| (file, path.to_owned()))
                .map_err(|err| format!("failed to create {} to print to: {err}", path.display()))
        })
        .transpose()?;
    runtime.connect_printer(PrinterOutput::new(Printout {
        bytes,
        pages: pages.clone(),
    }));
    Ok(pages)
}

/// What the printer writes to. It says so when a write fails, because in the
/// window the machine only sees its printer go off line.
struct Printout {
    bytes: Option<(File, PathBuf)>,
    pages: Option<Pages>,
}

impl Write for Printout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some((file, path)) = &mut self.bytes {
            file.write_all(bytes).inspect_err(|error| {
                eprintln!(
                    "printer: off line, as {} could not be written: {error}",
                    path.display()
                );
            })?;
        }
        if let Some(pages) = &self.pages {
            pages.print(bytes).inspect_err(|error| {
                eprintln!("printer: off line, as a page could not be saved: {error}");
            })?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.bytes {
            Some((file, _)) => file.flush(),
            None => Ok(()),
        }
    }
}

/// However the session ends, the page in the printer is saved when the printer
/// goes.
impl Drop for Printout {
    fn drop(&mut self) {
        if let Some(pages) = &self.pages
            && let Err(error) = pages.with(PageFiles::finish)
        {
            eprintln!("printer: the last page could not be saved: {error}");
        }
    }
}

/// The printed pages, shared by the printer and the end of a headless run.
#[derive(Clone)]
pub(crate) struct Pages(Arc<Mutex<PageFiles>>);

impl Pages {
    fn new(path: &Path) -> Result<Self, String> {
        PageFiles::new(path).map(|files| Self(Arc::new(Mutex::new(files))))
    }

    fn print(&self, bytes: &[u8]) -> io::Result<()> {
        self.with(|files| files.print(bytes))
    }

    /// Save the page that is still in the printer.
    ///
    /// # Errors
    ///
    /// When it can't be saved, or when nothing has been printed at all.
    pub(crate) fn finish(&self) -> Result<(), String> {
        self.with(PageFiles::finish)
            .map_err(|error| format!("--printer-pages: {error}"))?;
        if self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .saved()
            .is_empty()
        {
            return Err("--printer-pages: nothing was printed".to_owned());
        }
        Ok(())
    }

    /// Use the pages, and name the files that this saves. Standard output is
    /// for a script's report, or an MCP client.
    fn with(&self, print: impl FnOnce(&mut PageFiles) -> io::Result<()>) -> io::Result<()> {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = files.saved().len();
        let result = print(&mut files);
        for path in &files.saved()[before..] {
            eprintln!("printer: saved {}", path.display());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_cannot_be_saved_is_a_failed_write() {
        let folder = std::env::temp_dir().join(format!("amiga-pages-{}", std::process::id()));
        std::fs::create_dir(&folder).expect("folder");
        let pages = Pages::new(&folder.join("page.png")).expect("free");
        std::fs::remove_dir(&folder).expect("remove the folder");
        let mut printout = Printout {
            bytes: None,
            pages: Some(pages),
        };
        printout.write_all(b"one").expect("no page yet");
        // The printer then goes off line, as it does when the bytes fail.
        printout.write_all(b"\x0C").expect_err("no folder");
    }
}
