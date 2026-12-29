//! Flat 48K lesson builds paired with an Asm198x debug sidecar.

use emu198x_shell::DebugPrimitives;
use emu198x_shell::debug_info::{DebugSymbols, SourceLine};

pub(super) struct SourceDebug {
    symbols: DebugSymbols,
    origin: u32,
    image: Vec<u8>,
}

impl SourceDebug {
    pub(super) fn new(sidecar: &str, origin: u32, image: Vec<u8>) -> Result<Self, String> {
        if !(0x4000..0x10000).contains(&origin)
            || image.is_empty()
            || image.len() > (0x10000 - origin) as usize
        {
            return Err("The source image must fit in 48K Spectrum RAM.".into());
        }

        let symbols =
            DebugSymbols::from_ndjson(sidecar, "lesson.debug198x").map_err(|e| e.to_string())?;
        let (sections, _, lines) = symbols.counts();
        if symbols.header().cpu != "z80"
            || sections != 1
            || lines == 0
            || !symbols.unreadable_spaces().is_empty()
        {
            return Err(
                "Source debugging needs a Z80 sidecar for one section with source lines.".into(),
            );
        }
        Ok(Self {
            symbols,
            origin,
            image,
        })
    }

    pub(super) fn breakpoint(&self, file: &str, line: u32) -> Result<u32, String> {
        let files = self.symbols.source_files();
        if !files.contains(&file) && self.symbols.files_named(file).len() > 1 {
            return Err(format!(
                "Source file {file:?} is ambiguous. Use the recorded path."
            ));
        }
        self.symbols
            .addr_of_line(file, line)
            .ok_or_else(|| format!("There is no mapped address for {file}:{line}."))
    }

    pub(super) fn location(
        &self,
        runtime: &impl DebugPrimitives,
        pc: u32,
    ) -> Result<SourceLine, &'static str> {
        if pc < 0x4000 {
            return Err("unmapped-rom");
        }
        let Some(source) = self.symbols.line_at(pc) else {
            return Err("unmapped");
        };
        let Some((_, length)) = runtime.dbg_disassemble(pc) else {
            return Err("unmapped");
        };
        let Some(start) = pc.checked_sub(self.origin).map(|start| start as usize) else {
            return Err("stale-build");
        };
        let Some(expected) = self.image.get(start..start + usize::from(length)) else {
            return Err("stale-build");
        };
        if expected
            .iter()
            .zip(pc..)
            .any(|(&byte, address)| runtime.dbg_peek(address) != byte)
        {
            return Err("stale-build");
        }
        Ok(source)
    }
}
