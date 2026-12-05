use winit::keyboard::{KeyCode, ModifiersState};

/// The window's Alt+F shortcut, shared with the GTK window process.
#[doc(hidden)]
#[derive(Default)]
pub struct FullscreenKey {
    held: bool,
}

#[doc(hidden)]
#[derive(Debug, PartialEq, Eq)]
pub enum FullscreenAction {
    Forward,
    Consume,
    Toggle,
}

impl FullscreenKey {
    /// Match a fresh Alt+F press and swallow its repeats and release,
    /// including when Alt was released before F.
    #[must_use]
    pub fn event(
        &mut self,
        code: KeyCode,
        modifiers: ModifiersState,
        pressed: bool,
        repeat: bool,
    ) -> FullscreenAction {
        if code != KeyCode::KeyF {
            return FullscreenAction::Forward;
        }
        if !pressed || repeat {
            let held = if pressed {
                self.held
            } else {
                std::mem::take(&mut self.held)
            };
            return if held {
                FullscreenAction::Consume
            } else {
                FullscreenAction::Forward
            };
        }
        // A window transition can lose the previous key-up. A fresh
        // press still starts a new chord.
        self.held = modifiers == ModifiersState::ALT;
        if self.held {
            FullscreenAction::Toggle
        } else {
            FullscreenAction::Forward
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_f_toggles_once_and_leaves_escape_and_unmodified_f_to_the_guest() {
        use FullscreenAction::{Consume, Forward, Toggle};
        use KeyCode::{Escape, KeyF};

        let mut key = FullscreenKey::default();
        let alt = ModifiersState::ALT;
        let plain = ModifiersState::empty();
        assert_eq!(key.event(KeyF, alt, true, false), Toggle);
        assert_eq!(key.event(KeyF, alt, true, true), Consume);
        assert_eq!(key.event(KeyF, plain, false, false), Consume);
        for pressed in [true, false] {
            assert_eq!(key.event(Escape, alt, pressed, false), Forward);
            assert_eq!(key.event(KeyF, plain, pressed, false), Forward);
        }
        assert_eq!(key.event(KeyF, alt, true, true), Forward);
        assert_eq!(key.event(KeyF, alt, true, false), Toggle);
        // The transition consumed the earlier key-up.
        assert_eq!(key.event(KeyF, alt, true, false), Toggle);
        assert_eq!(key.event(KeyF, plain, true, false), Forward);
        assert_eq!(key.event(KeyF, plain, false, false), Forward);
    }
}
