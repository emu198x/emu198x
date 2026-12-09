//! `emu198x-tandy-coco` — Tandy CoCo native binary (began as a copy of `emu198x-dragon`).
//!
//! One binary, three modes: UI (default), headless typed command / script,
//! and MCP. The modes themselves belong to the shared launcher in
//! `emu198x-shell` and `emu198x-ui`; this crate supplies the machine
//! (`src/app.rs`), the typed-command run the headless mode offers
//! (`src/script.rs`), and its window (`src/ui.rs`). Building with
//! `--no-default-features` drops the `ui` feature (winit + wgpu) for a
//! headless-only build.

mod app;
mod script;

#[cfg(feature = "ui")]
mod ui;

fn main() {
    #[cfg(feature = "ui")]
    emu198x_ui::launch::main::<app::Dragon>();
    #[cfg(not(feature = "ui"))]
    emu198x_shell::launch::main_headless::<app::Dragon>();
}
