//! Menus for the Rex `rex.ui.pick` prompt.
//!
//! A [`Menu`] serializes to exactly the table `rex.ui.pick` takes, so the Lua
//! side passes it through untouched. Each item's `id` is the exact thing acted
//! on: a preset name, or a full session ID — never a label.

use std::{borrow::Cow, collections::HashMap, path::Path};

use clap::ValueEnum;
use serde::Serialize;

use crate::{
    preset::Presets,
    servers::{SessionEntry, SessionRef},
};

/// Every row of every menu uses this icon; change it here to restyle all of
/// them, except the marks menus, which use [`MARK_ICON`].
pub const ROW_ICON: &str = "code";

/// The icon of every mark row of the marks menus: `marks`, `unmark`, `move`,
/// and the "Move … to…" menu. A mark is a place to jump back to, so it is not a
/// session row and does not share [`ROW_ICON`].
pub const MARK_ICON: &str = "tag";

/// The icon of the marks menu's "Move…" row, which opens `menu move`.
pub const MOVE_ICON: &str = "branch";

/// The icon of the marks menu's "Unmark…" row, which opens `menu unmark`.
pub const UNMARK_ICON: &str = "package";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Mode {
    /// Every project preset; choosing one jumps to it.
    Projects,
    /// Running sessions; choosing one switches to it.
    Active,
    /// Running sessions; choosing one destroys it at once.
    Close,
    /// Running sessions; choosing one saves it as a preset.
    Save,
    /// Every project preset; choosing one asks to delete it.
    Delete,
    /// Every mark, in position order; choosing one jumps to it.
    Marks,
    /// Every mark, in position order; choosing one unmarks it.
    Unmark,
    /// Every mark, in position order; choosing one picks where to move it.
    Move,
}

impl Mode {
    fn title(self) -> &'static str {
        match self {
            Self::Projects => "Select Session",
            Self::Active => "Active Sessions 🟢",
            Self::Close => "Kill Session 💀",
            Self::Save => "Save Session 💾",
            Self::Delete => "Delete Preset 🗑",
            Self::Marks => "Marks ⚓",
            Self::Unmark => "Unmark ⚓",
            Self::Move => "Move ⚓",
        }
    }

    /// The committing row's label. For `Close` the choice is the whole
    /// decision, so the row says what it does.
    fn confirm(self) -> &'static str {
        match self {
            Self::Projects => "Open Session",
            Self::Active => "Switch Session",
            Self::Close => "Close Session",
            Self::Save => "Save Preset",
            Self::Delete => "Delete Preset",
            Self::Marks => "Jump",
            Self::Unmark => "Unmark",
            Self::Move => "Choose",
        }
    }
}

/// The `id` of the overwrite menu's row that replaces the preset; any other
/// answer, Escape included, keeps it.
pub const OVERWRITE: &str = "overwrite";

/// The `id` of the delete menu's row that removes the preset; any other
/// answer, Escape included, keeps it.
pub const DELETE: &str = "delete";

/// The `id` of the row that keeps the preset in a confirmation menu.
const CANCEL: &str = "cancel";

#[derive(Debug, PartialEq, Serialize)]
pub struct Menu {
    pub title: Cow<'static, str>,
    pub confirm: &'static str,
    pub items: Vec<PickItem>,
}

impl Menu {
    pub fn new(mode: Mode, items: Vec<PickItem>) -> Self {
        Self {
            title: Cow::Borrowed(mode.title()),
            confirm: mode.confirm(),
            items,
        }
    }

    /// Asks whether to replace the preset `name` stored at `path`.
    pub fn overwrite(name: &str, path: &Path) -> Self {
        Self::confirming("Overwrite", OVERWRITE, name, path)
    }

    /// Asks whether to delete the preset `name` stored at `path`.
    pub fn delete(name: &str, path: &Path) -> Self {
        Self::confirming("Delete", DELETE, name, path)
    }

    /// Asks where the mark `name` goes: one row per position, in the order
    /// `items` lists them.
    pub fn moving(name: &str, items: Vec<PickItem>) -> Self {
        Self {
            title: Cow::Owned(format!("Move {} to…", safe_label(name))),
            confirm: "Move",
            items,
        }
    }

    /// A menu asking whether to `action` the preset `name` stored at `path`.
    /// The committing row's id is `id`; any other answer keeps the preset.
    fn confirming(action: &str, id: &str, name: &str, path: &Path) -> Self {
        let row = |id: &str, title: &str, subtitle: Option<String>| PickItem {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle,
            icon: ROW_ICON,
        };
        Self {
            title: Cow::Owned(format!("{action} {}?", safe_label(name))),
            confirm: "Confirm",
            items: vec![
                row(id, action, Some(path.display().to_string())),
                row(CANCEL, "Cancel", None),
            ],
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct PickItem {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub icon: &'static str,
}

/// One row per preset, sorted by name.
pub fn project_items(presets: &Presets) -> Vec<PickItem> {
    presets
        .keys()
        .map(|name| PickItem {
            id: name.clone(),
            title: name.clone(),
            subtitle: None,
            icon: ROW_ICON,
        })
        .collect()
}

/// One row per running session across the aggregated hosts, in list order.
///
/// Every row names its host in the subtitle, and a repeated session label adds
/// the session ID so rows stay distinguishable. The id is the session
/// reference: raw for the base server, encoded for another host.
pub fn session_items(entries: &[SessionEntry]) -> Vec<PickItem> {
    let entries: Vec<_> = entries
        .iter()
        .filter(|entry| !entry.session.session_id.is_empty())
        .map(|entry| {
            (
                entry,
                safe_label(&entry.session.label),
                safe_label(&entry.host),
            )
        })
        .collect();

    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, label, _) in &entries {
        *counts.entry(label).or_default() += 1;
    }

    entries
        .iter()
        .map(|(entry, label, host)| {
            let id = SessionRef {
                server: entry.server.clone(),
                session_id: entry.session.session_id.clone(),
            }
            .encode();
            let subtitle = if counts[label.as_str()] > 1 {
                format!("{host} · {}", entry.session.session_id)
            } else {
                host.clone()
            };
            PickItem {
                id,
                title: if label.is_empty() {
                    "(unlabelled)".to_owned()
                } else {
                    label.clone()
                },
                subtitle: Some(subtitle),
                icon: ROW_ICON,
            }
        })
        .collect()
}

/// Replaces control characters, which would corrupt a palette row, with `?`.
pub fn safe_label(label: &str) -> String {
    label
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        preset::{Preset, Tab},
        rex::Session,
        servers::SessionEntry,
    };
    use serde_json::json;

    fn entry(server: Option<&str>, host: &str, id: &str, label: &str) -> SessionEntry {
        SessionEntry {
            server: server.map(str::to_owned),
            host: host.to_owned(),
            session: Session {
                session_id: id.into(),
                label: label.into(),
            },
        }
    }

    #[test]
    fn menu_serializes_to_the_pick_table() {
        let menu = Menu::new(
            Mode::Close,
            session_items(&[entry(None, "local", "session:1", "work")]),
        );

        assert_eq!(
            serde_json::to_value(menu).unwrap(),
            json!({
                "title": "Kill Session 💀",
                "confirm": "Close Session",
                "items": [{"id": "session:1", "title": "work", "subtitle": "local", "icon": "code"}]
            })
        );
    }

    #[test]
    fn project_items_use_the_preset_name() {
        let tab = Tab {
            cwd: "/".into(),
            run: None,
            host: None,
        };
        let presets = Presets::from([
            (
                "notes".into(),
                Preset {
                    name: "notes".into(),
                    server: None,
                    tabs: vec![tab.clone()],
                },
            ),
            (
                "dotfiles".into(),
                Preset {
                    name: "dotfiles".into(),
                    server: None,
                    tabs: vec![tab],
                },
            ),
        ]);

        let ids: Vec<_> = project_items(&presets)
            .into_iter()
            .map(|item| item.id)
            .collect();

        assert_eq!(ids, ["dotfiles", "notes"]);
    }

    #[test]
    fn confirmation_menus_name_the_preset_and_its_file() {
        let path = Path::new("/sessions/dot files.json");

        assert_eq!(
            serde_json::to_value(Menu::overwrite("dot files", path)).unwrap(),
            json!({
                "title": "Overwrite dot files?",
                "confirm": "Confirm",
                "items": [
                    {"id": "overwrite", "title": "Overwrite", "subtitle": "/sessions/dot files.json", "icon": "code"},
                    {"id": "cancel", "title": "Cancel", "icon": "code"}
                ]
            })
        );
        assert_eq!(
            serde_json::to_value(Menu::delete("dot files", path)).unwrap(),
            json!({
                "title": "Delete dot files?",
                "confirm": "Confirm",
                "items": [
                    {"id": "delete", "title": "Delete", "subtitle": "/sessions/dot files.json", "icon": "code"},
                    {"id": "cancel", "title": "Cancel", "icon": "code"}
                ]
            })
        );
    }

    #[test]
    fn repeated_labels_show_the_host_and_session_id() {
        let items = session_items(&[
            entry(None, "local", "session:1", "work"),
            entry(None, "local", "session:2", "work"),
            entry(None, "local", "session:3", "notes"),
        ]);

        let subtitles: Vec<_> = items.iter().map(|item| item.subtitle.as_deref()).collect();
        assert_eq!(
            subtitles,
            [
                Some("local · session:1"),
                Some("local · session:2"),
                Some("local")
            ]
        );
    }

    #[test]
    fn multiple_hosts_encode_remote_ids_and_label_every_row_with_its_host() {
        let items = session_items(&[
            entry(None, "local", "session:1", "work"),
            entry(
                Some("THD MacBook Pro"),
                "THD MacBook Pro",
                "session:2",
                "work",
            ),
            entry(Some("Other"), "Other", "session:3", "notes"),
            entry(None, "THD Global", "session:4", "global"),
        ]);

        assert_eq!(
            items,
            [
                PickItem {
                    id: "session:1".into(),
                    title: "work".into(),
                    subtitle: Some("local · session:1".into()),
                    icon: ROW_ICON,
                },
                PickItem {
                    id: "remote:544844204d6163426f6f6b2050726f:session:2".into(),
                    title: "work".into(),
                    subtitle: Some("THD MacBook Pro · session:2".into()),
                    icon: ROW_ICON,
                },
                PickItem {
                    id: "remote:4f74686572:session:3".into(),
                    title: "notes".into(),
                    subtitle: Some("Other".into()),
                    icon: ROW_ICON,
                },
                PickItem {
                    id: "session:4".into(),
                    title: "global".into(),
                    subtitle: Some("THD Global".into()),
                    icon: ROW_ICON,
                },
            ]
        );
    }

    #[test]
    fn labels_and_hosts_are_sanitized_and_empty_ones_named() {
        let items = session_items(&[
            entry(None, "local", "session:1", "a\tb\u{1b}c\u{85}é"),
            entry(None, "local", "session:2", ""),
            entry(None, "host\tx", "session:3", "notes"),
            entry(None, "local", "", "skipped"),
        ]);

        let titles: Vec<_> = items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["a?b?c?é", "(unlabelled)", "notes"]);
        let subtitles: Vec<_> = items.iter().map(|item| item.subtitle.as_deref()).collect();
        assert_eq!(
            subtitles,
            [
                Some("local"),
                Some("local"),
                Some("host?x")
            ]
        );
    }
}
