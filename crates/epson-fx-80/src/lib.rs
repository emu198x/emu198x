//! An Epson FX-80 on the end of a printer cable: bytes in, pictures of the
//! printed pages out.
//!
//! The commands are those in the *FX Series Printer User's Manual*, volume 2
//! (Epson America, 1984). It leaves a few things open, such as what a line feed
//! does to the print head, and there this follows the nine-pin sections of the
//! *Epson ESC/P Reference Manual* (Epson). Commodore's MPS 1230 and MPS 1250
//! have an FX-80 mode, and Workbench's `Epson` and `EpsonX` drivers are for
//! printers of this kind.
//!
//! An FX-80 prints in black. This one also has the colour ribbon that Epson's
//! JX-80 added, because those drivers print in colour unless Preferences says
//! otherwise.
//!
//! The typeface is original, not Epson's. Nothing here is specific to one
//! computer.

mod files;
mod font;
mod printer;
mod sheet;

pub use files::PageFiles;
pub use printer::Printer;
pub use sheet::Sheet;
