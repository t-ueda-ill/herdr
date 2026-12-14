//! A layout's keys in the terminal: `keys` a terminal can send, pressed
//! directly, and `prefix_keys`, pressed after the prefix key. A key the
//! shell's `[keys]` already binds stays the shell's.

use crate::config::{terminal_key_matches_combo, KeyCombo, Keybinds};
use crate::input::TerminalKey;
use crate::screen_layout::model::{Command, KeyBinding, Layout};

/// Whether a terminal can send `keys`: no cmd or super, which only the
/// window sees.
pub(super) fn terminal_types(keys: &str) -> bool {
    !keys
        .split('-')
        .rev()
        .skip(1)
        .any(|modifier| matches!(modifier, "cmd" | "super"))
}

/// `alt-shift-g` as the shell writes a key, `alt+shift+g`, read.
fn combo(keys: &str) -> Option<KeyCombo> {
    // Why the last part alone: the key itself may be `-`.
    let (modifiers, key) = match keys.rsplit_once('-') {
        Some((modifiers, "")) => (modifiers.strip_suffix('-')?, "-"),
        Some((modifiers, key)) => (modifiers, key),
        None => ("", keys),
    };
    let text = if modifiers.is_empty() {
        key.to_string()
    } else {
        format!("{}+{key}", modifiers.replace('-', "+"))
    };
    crate::config::parse_key_combo(&text)
}

/// A layout's keys the terminal answers, read once per layout.
#[derive(Debug, Default)]
pub(super) struct LayoutKeys {
    direct: Vec<(KeyCombo, Command)>,
    prefixed: Vec<(KeyCombo, Command)>,
    /// Keys left out because `[keys]` binds them.
    pub(super) taken: Vec<String>,
}

impl LayoutKeys {
    /// `prefix` is the shell's prefix chords; a layout key on one is taken,
    /// as the prefix answers first.
    pub(super) fn new(layout: &Layout, keybinds: &Keybinds, prefix: &[KeyCombo]) -> Self {
        let mut keys = LayoutKeys::default();
        let read =
            |binding: &KeyBinding| combo(&binding.keys).map(|c| (c, binding.command.clone()));
        for binding in layout
            .keys
            .iter()
            .filter(|binding| terminal_types(&binding.keys))
        {
            let Some((combo, command)) = read(binding) else {
                continue;
            };
            let key = TerminalKey::new(combo.0, combo.1);
            if crate::input::resolve_direct_binding(keybinds, &key).is_some()
                || prefix
                    .iter()
                    .any(|chord| terminal_key_matches_combo(&key, *chord))
            {
                keys.taken.push(binding.keys.clone());
            } else {
                keys.direct.push((combo, command));
            }
        }
        for binding in &layout.prefix_keys {
            let Some((combo, command)) = read(binding) else {
                continue;
            };
            let key = TerminalKey::new(combo.0, combo.1);
            if crate::input::resolve_prefix_binding(keybinds, &key).is_some() {
                keys.taken.push(format!("prefix {}", binding.keys));
            } else {
                keys.prefixed.push((combo, command));
            }
        }
        keys
    }

    pub(super) fn direct(&self, key: &TerminalKey) -> Option<&Command> {
        find(&self.direct, key)
    }

    pub(super) fn prefixed(&self, key: &TerminalKey) -> Option<&Command> {
        find(&self.prefixed, key)
    }
}

fn find<'a>(keys: &'a [(KeyCombo, Command)], key: &TerminalKey) -> Option<&'a Command> {
    keys.iter()
        .find(|(combo, _)| terminal_key_matches_combo(key, *combo))
        .map(|(_, command)| command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_layout::model::Client;
    use crate::screen_layout::store::read_layout;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn layout() -> Layout {
        read_layout(
            "[root]\nview = \"builtin:main\"\n[[overlays]]\nid = \"page\"\nroot = { view = \"x.p\" }\n[keys]\n\"alt-shift-p\" = \"overlay:page\"\n\"cmd-p\" = \"overlay:page\"\n[prefix_keys]\n\"y\" = \"overlay:page\"\n\"c\" = \"overlay:page\"\n",
            Client::Terminal,
            &[],
        )
        .expect("layout")
    }

    #[test]
    fn a_terminal_sends_keys_without_cmd_or_super() {
        assert!(terminal_types("alt-shift-p"));
        assert!(terminal_types("g"));
        assert!(!terminal_types("cmd-p"));
        assert!(!terminal_types("ctrl-super-p"));
    }

    #[test]
    fn keys_read_as_the_shell_writes_them_including_a_minus() {
        assert_eq!(
            combo("alt-shift-p"),
            Some((KeyCode::Char('p'), KeyModifiers::ALT | KeyModifiers::SHIFT))
        );
        assert_eq!(combo("g"), Some((KeyCode::Char('g'), KeyModifiers::NONE)));
        assert_eq!(
            combo("ctrl--"),
            Some((KeyCode::Char('-'), KeyModifiers::CONTROL))
        );
    }

    #[test]
    fn layout_keys_answer_unless_the_shell_binds_them_and_window_keys_stay_out() {
        let config = crate::config::Config::default();
        let keybinds = config.keybinds();
        let keys = LayoutKeys::new(&layout(), &keybinds, &[]);
        let page = Command::Overlay("page".into());
        let pressed = |code, modifiers| TerminalKey::new(code, modifiers);
        assert_eq!(
            keys.direct(&pressed(
                KeyCode::Char('P'),
                KeyModifiers::ALT | KeyModifiers::SHIFT
            )),
            Some(&page)
        );
        assert_eq!(
            keys.prefixed(&pressed(KeyCode::Char('y'), KeyModifiers::NONE)),
            Some(&page)
        );
        // Why `c`: the default `[keys]` opens a new tab with it.
        assert_eq!(
            keys.prefixed(&pressed(KeyCode::Char('c'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(keys.taken, vec!["prefix c".to_string()]);
        assert_eq!(keys.direct.len(), 1, "cmd-p is the window's");
    }

    #[test]
    fn a_layout_key_on_the_prefix_chord_is_taken() {
        let config = crate::config::Config::default();
        let prefix = (KeyCode::Char('p'), KeyModifiers::ALT | KeyModifiers::SHIFT);
        let keys = LayoutKeys::new(&layout(), &config.keybinds(), &[prefix]);
        assert!(keys.direct.is_empty());
        assert_eq!(keys.taken, vec!["alt-shift-p", "prefix c"]);
    }
}

#[cfg(test)]
mod gallery_tests {
    use super::*;
    use crate::screen_layout::model::Client;
    use crate::screen_layout::store::read_layout;

    #[test]
    fn the_gallery_layouts_keep_every_key_free_in_a_terminal() {
        let config =
            super::super::ClientShellConfig::from_config(&crate::config::Config::default());
        let keybinds = config.keybinds.keybinds.clone();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/plugins/gallery/layouts");
        let mut read = 0;
        for entry in std::fs::read_dir(&dir).expect("gallery layouts") {
            let path = entry.expect("entry").path();
            let text = std::fs::read_to_string(&path).expect("layout text");
            let layout = read_layout(&text, Client::Terminal, &[]).expect("layout reads");
            let keys = LayoutKeys::new(&layout, &keybinds, &config.keybinds.prefix);
            assert!(
                keys.taken.is_empty(),
                "{}: {:?}",
                path.display(),
                keys.taken
            );
            read += 1;
        }
        assert_eq!(read, 5);
    }
}
