//! Where a printer in the parallel port sends what it prints.

use std::io::Write;

/// The host's end of a printer: every byte the machine prints goes here, in
/// order and unchanged.
pub struct PrinterOutput {
    sink: Box<dyn Write + Send>,
    error: Option<String>,
}

impl PrinterOutput {
    /// Send what is printed to `sink`.
    pub fn new(sink: impl Write + Send + 'static) -> Self {
        Self {
            sink: Box::new(sink),
            error: None,
        }
    }

    /// Why the last write failed. The printer is off line from then on.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Write `bytes` out. Returns whether the printer can go on.
    pub(crate) fn write(&mut self, bytes: &[u8]) -> bool {
        if self.error.is_none()
            && let Err(error) = self.sink.write_all(bytes).and_then(|()| self.sink.flush())
        {
            self.error = Some(error.to_string());
        }
        self.error.is_none()
    }
}
