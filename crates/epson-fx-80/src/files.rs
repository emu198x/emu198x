//! Keeps the printed pages, each in a PNG file of its own.

use std::io;
use std::path::{Path, PathBuf};

use emu198x_shell::export::write_new_file;

use crate::{Printer, Sheet};

/// A printer whose pages become files. The first goes to the path it is given,
/// and the next ones to `page-2.png`, `page-3.png` and so on beside a
/// `page.png`. A page with nothing on it is left out, and no file is ever
/// replaced.
pub struct PageFiles {
    path: PathBuf,
    printer: Printer,
    saved: Vec<PathBuf>,
}

impl PageFiles {
    /// Checks at once what can be checked, so that a session's printing isn't
    /// lost at its end.
    ///
    /// # Errors
    ///
    /// When `path` doesn't end in `.png`, exists already, or is in a folder
    /// that doesn't exist.
    pub fn new(path: &Path) -> Result<Self, String> {
        let fail = |reason: &str| Err(format!("{}: {reason}", path.display()));
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        {
            return fail("a page is a .png file");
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
            printer: Printer::default(),
            saved: Vec::new(),
        })
    }

    /// Prints `bytes`, and saves each page they finish.
    ///
    /// # Errors
    ///
    /// When a page can't be saved.
    pub fn print(&mut self, bytes: &[u8]) -> io::Result<()> {
        for page in self.printer.print(bytes) {
            self.save(&page)?;
        }
        Ok(())
    }

    /// Takes the page that is still in the printer out, and saves it.
    ///
    /// # Errors
    ///
    /// When it can't be saved.
    pub fn finish(&mut self) -> io::Result<()> {
        while let Some(page) = self.printer.finish() {
            self.save(&page)?;
        }
        Ok(())
    }

    /// The files saved so far, in order.
    #[must_use]
    pub fn saved(&self) -> &[PathBuf] {
        &self.saved
    }

    fn save(&mut self, page: &Sheet) -> io::Result<()> {
        let png = page.png().map_err(io::Error::other)?;
        let path = self.free_path();
        write_new_file(&path, &png).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        self.saved.push(path);
        Ok(())
    }

    fn free_path(&self) -> PathBuf {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let first = self.saved.is_empty().then(|| self.path.clone());
        first
            .into_iter()
            .chain(
                (self.saved.len() + 1..)
                    .skip_while(|&page| page < 2)
                    .map(|page| self.path.with_file_name(format!("{stem}-{page}.png"))),
            )
            .find(|path| path.symlink_metadata().is_err())
            .expect("a free name")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("fx-80-{name}-{}", std::process::id()));
            std::fs::create_dir(&path).expect("folder");
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.0)
                .expect("folder")
                .map(|file| file.expect("file").file_name().into_string().expect("name"))
                .collect();
            names.sort();
            names
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_path_that_would_fail_at_the_end_fails_at_the_start() {
        let folder = Folder::new("paths");
        let existing = folder.0.join("old.png");
        std::fs::write(&existing, "keep me").expect("write");
        for (path, reason) in [
            (existing, "exists already"),
            (folder.0.join("page.txt"), ".png"),
            (folder.0.join("none/page.png"), "folder"),
        ] {
            let error = PageFiles::new(&path).err().expect("refused");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn each_page_gets_a_new_file_and_a_blank_one_none() {
        let folder = Folder::new("pages");
        let other = folder.0.join("page-2.png");
        std::fs::write(&other, "keep me").expect("write");
        let mut files = PageFiles::new(&folder.0.join("page.png")).expect("free");
        files.print(b"one\x0C").expect("print");
        assert_eq!(
            folder.names(),
            ["page-2.png", "page.png"],
            "as it is ejected"
        );
        files.print(b"\x0Ctwo").expect("print");
        files.finish().expect("finish");
        files.finish().expect("nothing left");
        assert_eq!(folder.names(), ["page-2.png", "page-3.png", "page.png"]);
        assert_eq!(files.saved().len(), 2);
        assert_eq!(std::fs::read(&other).expect("read"), b"keep me");
    }

    #[test]
    fn a_page_that_cannot_be_saved_says_which() {
        let folder = Folder::new("gone");
        let mut files = PageFiles::new(&folder.0.join("page.png")).expect("free");
        std::fs::remove_dir_all(&folder.0).expect("remove");
        let error = files.print(b"one\x0C").expect_err("no folder");
        assert!(error.to_string().contains("page.png"), "{error}");
    }
}
