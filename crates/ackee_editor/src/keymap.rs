//! Keyboard shortcuts that can be changed: every command of the palette can have one key
//! (with Ctrl, Shift and Alt), starting from the defaults the command table gives. What the
//! user changes is kept in the preferences as text by the command's name ("Group Selection"
//! = "Ctrl+G", "" for none), so a new default reaches everyone who hasn't changed it.

use std::collections::BTreeMap;

use egui::{Key, Modifiers};

use crate::palette::Command;

/// A key and the modifiers held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    /// Reads "Ctrl+Shift+G", "Del", "F2", "Space"...
    pub fn parse(text: &str) -> Option<Self> {
        let mut binding = Self {
            key: Key::A,
            ctrl: false,
            shift: false,
            alt: false,
        };
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" => binding.ctrl = true,
                "shift" => binding.shift = true,
                "alt" | "option" => binding.alt = true,
                "del" => key = Some(Key::Delete),
                "esc" => key = Some(Key::Escape),
                _ => key = Some(Key::from_name(part)?),
            }
        }
        binding.key = key?;
        Some(binding)
    }

    /// The binding as the menus show it.
    pub fn text(&self) -> String {
        let mut text = String::new();
        if self.ctrl {
            text.push_str("Ctrl+");
        }
        if self.shift {
            text.push_str("Shift+");
        }
        if self.alt {
            text.push_str("Alt+");
        }
        text.push_str(match self.key {
            Key::Delete => "Del",
            Key::Escape => "Esc",
            key => key.name(),
        });
        text
    }

    /// The binding as this platform writes it: [`Binding::text`] elsewhere, and on macOS the
    /// symbols its menus use, in their order (⌥⇧⌘K), since the editor's Ctrl is ⌘ there.
    pub fn label(&self) -> String {
        if !cfg!(target_os = "macos") {
            return self.text();
        }
        let mut text = String::new();
        if self.alt {
            text.push('⌥');
        }
        if self.shift {
            text.push('⇧');
        }
        if self.ctrl {
            text.push('⌘');
        }
        text.push_str(match self.key {
            Key::Delete => "⌫",
            Key::Escape => "Esc",
            key => key.name(),
        });
        text
    }

    pub fn modifiers(&self) -> Modifiers {
        let mut modifiers = Modifiers::NONE;
        if self.ctrl {
            modifiers |= Modifiers::COMMAND;
        }
        if self.shift {
            modifiers |= Modifiers::SHIFT;
        }
        if self.alt {
            modifiers |= Modifiers::ALT;
        }
        modifiers
    }

    /// A key pressed with these modifiers.
    pub fn pressed(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            ctrl: modifiers.command || modifiers.ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt,
        }
    }

    fn modifier_count(&self) -> usize {
        usize::from(self.ctrl) + usize::from(self.shift) + usize::from(self.alt)
    }
}

/// A command's binding: the user's, or else the default.
pub fn binding(keys: &BTreeMap<String, String>, command: Command) -> Option<Binding> {
    let (label, default) = crate::palette::command_names(command)?;
    match keys.get(label) {
        Some(text) => Binding::parse(text),
        None => Binding::parse(default),
    }
}

/// What a command's shortcut says, for a menu or the palette ("" without one).
pub fn shown(keys: &BTreeMap<String, String>, command: Command) -> String {
    binding(keys, command)
        .map(|b| b.label())
        .unwrap_or_default()
}

/// A shortcut written the Windows way ("Ctrl+Shift+S", "Ctrl+1..9", "Ctrl (held)") as this
/// platform writes it: unchanged elsewhere, and with ⌘, ⇧ and ⌥ on macOS.
pub fn platform_text(text: &str) -> String {
    if !cfg!(target_os = "macos") {
        return text.to_owned();
    }
    if let Some(binding) = Binding::parse(text) {
        return binding.label();
    }
    text.replace("Ctrl+", "⌘")
        .replace("Shift+", "⇧")
        .replace("Alt+", "⌥")
        .replace("Ctrl ", "⌘ ")
        .replace("Alt ", "⌥ ")
}

/// Whether ⌫ was pressed where Delete counts: on macOS, whose delete key is Backspace (a
/// laptop's keyboard has no Delete beside it), and not while a text field has the keyboard,
/// where ⌫ deletes text. Elsewhere, never: Backspace is not Delete there.
pub fn mac_delete_pressed(ctx: &egui::Context) -> bool {
    cfg!(target_os = "macos")
        && !ctx.egui_wants_keyboard_input()
        && ctx.input(|i| i.key_pressed(Key::Backspace))
}

/// Every command with a binding, the ones with more modifiers first (so Ctrl+Shift+G is
/// looked for before Ctrl+G takes it).
pub fn bindings(keys: &BTreeMap<String, String>) -> Vec<(Command, Binding)> {
    let mut all: Vec<(Command, Binding)> = crate::palette::command_table()
        .iter()
        .filter_map(|&(command, ..)| Some((command, binding(keys, command)?)))
        .collect();
    all.sort_by_key(|(_, b)| std::cmp::Reverse(b.modifier_count()));
    all
}

/// The commands that work while a text field has the keyboard: saving, undo and play, as in
/// any application.
pub fn works_while_typing(command: Command) -> bool {
    matches!(
        command,
        Command::Save
            | Command::SaveAs
            | Command::NewScene
            | Command::Undo
            | Command::Redo
            | Command::PlayOrStop
    )
}

/// Binds `command` to `binding` (or nothing), taking the binding away from any command that
/// had it. Returns the commands it was taken from.
pub fn assign(
    keys: &mut BTreeMap<String, String>,
    command: Command,
    new: Option<Binding>,
) -> Vec<&'static str> {
    let mut taken = Vec::new();
    if let Some(new) = new {
        for &(other, label, ..) in crate::palette::command_table() {
            if other != command && binding(keys, other) == Some(new) {
                keys.insert(label.to_owned(), String::new());
                taken.push(label);
            }
        }
    }
    if let Some((label, default)) = crate::palette::command_names(command) {
        let text = new.map(|b| b.text()).unwrap_or_default();
        if Binding::parse(default)
            .map(|b| b.text())
            .unwrap_or_default()
            == text
        {
            keys.remove(label);
        } else {
            keys.insert(label.to_owned(), text);
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_read_and_write_back() {
        for text in [
            "Ctrl+Shift+G",
            "Del",
            "F2",
            "Space",
            "Home",
            "Ctrl+1",
            "Alt+Q",
        ] {
            let binding = Binding::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(binding.text(), text);
            assert_eq!(Binding::parse(&binding.text()), Some(binding));
        }
        assert!(Binding::parse("Ctrl+").is_none());
    }

    #[test]
    fn a_key_given_to_one_command_is_taken_from_another() {
        let mut keys = BTreeMap::new();
        assert_eq!(shown(&keys, Command::Group), platform_text("Ctrl+G"));
        let taken = assign(&mut keys, Command::Measure, Binding::parse("Ctrl+G"));
        assert_eq!(taken, ["Group Selection"]);
        assert_eq!(shown(&keys, Command::Measure), platform_text("Ctrl+G"));
        assert_eq!(shown(&keys, Command::Group), "");
        // Back to the default is no override at all.
        assign(&mut keys, Command::Measure, Binding::parse("M"));
        assert!(!keys.contains_key("Measure Tool"));
        let order = bindings(&keys);
        let group = order
            .iter()
            .position(|(c, _)| *c == Command::Ungroup)
            .unwrap();
        let tool = order
            .iter()
            .position(|(c, _)| *c == Command::MoveTool)
            .unwrap();
        assert!(group < tool, "more modifiers first");
    }

    #[test]
    fn labels_follow_the_platform() {
        let binding = Binding::parse("Ctrl+Shift+G").unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(binding.label(), "⇧⌘G");
            assert_eq!(platform_text("Ctrl+Shift+S"), "⇧⌘S");
            assert_eq!(platform_text("Ctrl+1..9 / 1..9"), "⌘1..9 / 1..9");
            assert_eq!(platform_text("Alt+drag gizmo"), "⌥drag gizmo");
        } else {
            assert_eq!(binding.label(), "Ctrl+Shift+G");
            assert_eq!(platform_text("Ctrl+Shift+S"), "Ctrl+Shift+S");
        }
        // What is stored stays the same everywhere, so preferences travel between machines.
        assert_eq!(binding.text(), "Ctrl+Shift+G");
    }
}
