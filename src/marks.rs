//! Harpoon-like marks: a short ordered list of presets to jump to by key.
//!
//! ```json
//! {
//!   "marks": [
//!     { "name": "dotfiles", "session_id": "session:…" },
//!     { "name": "notes" }
//!   ]
//! }
//! ```
//!
//! A mark is identified by its preset `name`; `session_id` is only the last
//! session seen for it, a fast path that is checked before use. A mark's
//! position is its 1-based index in the list, so removing one compacts the rest
//! and no stored number can drift. The first four positions have keys
//! ([`KEYS`]); the rest are reached from the marks menu, which also moves a mark
//! to another position.
//!
//! The file is strict like a preset: unknown keys, an empty name, or a repeated
//! name are errors naming it. A missing file is an empty list, and it is
//! written only when the list changes, in one rename.
//!
//! The list is written with a rename, so a lock on `marks.json` itself would
//! not serialize two writers: commands that change the list lock `.marks.lock`
//! beside it instead, from the load until the process is done with the list. A
//! read-only load (the menus) takes no lock and creates nothing.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    menu::{MARK_ICON, MOVE_ICON, Menu, Mode, PickItem, UNMARK_ICON, safe_label},
    preset,
    rex::{RexApi, SessionReader},
    save::{self, Saved},
    session::{self, Target},
};

/// The key that reaches each of the first positions, in order.
pub const KEYS: [&str; 4] = ["q", "w", "e", "r"];

const FILE_NAME: &str = "marks.json";

/// The file holding the write lock: never parsed as marks, and beside the
/// marks file so a rename of that file cannot move it.
const LOCK_FILE_NAME: &str = ".marks.lock";

/// The id of the marks menu's "Unmark…" row when no mark is named that.
const UNMARK_ROW: &str = "unmark";

/// The id of the marks menu's "Move…" row when no mark is named that.
const MOVE_ROW: &str = "move";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The Rex server the marked session lives on; omitted for local marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MarksFile {
    marks: Vec<Mark>,
}

/// The marks list and the file it came from.
#[derive(Debug)]
pub struct Marks {
    path: PathBuf,
    marks: Vec<Mark>,
    /// The exclusive lock held from the load until this list is dropped, so no
    /// other command can write the list from the copy this one read.
    _lock: Option<fs::File>,
}

/// `$XDG_STATE_HOME/rex-session-manager`, or
/// `$HOME/.local/state/rex-session-manager`.
pub fn default_directory() -> Result<PathBuf> {
    let state = match env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        Some(state) => PathBuf::from(state),
        None => env::home_dir()
            .context("cannot locate the home directory for the marks directory")?
            .join(".local")
            .join("state"),
    };
    Ok(state.join("rex-session-manager"))
}

impl Marks {
    /// Reads the marks file in `directory`; a missing file is an empty list.
    ///
    /// Nothing is created or locked, for the read-only menus.
    pub fn load(directory: &Path) -> Result<Self> {
        Self::read(directory, None)
    }

    /// Reads the marks file while holding the write lock, creating the
    /// directory and the lock file if needed. Every command that changes the
    /// list loads this way, so two runs never lose each other's change.
    pub fn load_for_update(directory: &Path) -> Result<Self> {
        fs::create_dir_all(directory)
            .with_context(|| format!("cannot create {}", directory.display()))?;
        let lock_path = directory.join(LOCK_FILE_NAME);
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| format!("cannot open {}", lock_path.display()))?;
        lock.lock()
            .with_context(|| format!("cannot lock {}", lock_path.display()))?;
        Self::read(directory, Some(lock))
    }

    fn read(directory: &Path, lock: Option<fs::File>) -> Result<Self> {
        let path = directory.join(FILE_NAME);
        let marks = match fs::read_to_string(&path) {
            Ok(text) => parse(&text).with_context(|| path.display().to_string())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self {
            path,
            marks,
            _lock: lock,
        })
    }

    /// Writes the list back in one rename, creating the directory if needed.
    fn store(&self) -> Result<()> {
        let directory = self
            .path
            .parent()
            .with_context(|| format!("{} has no parent directory", self.path.display()))?;
        fs::create_dir_all(directory)
            .with_context(|| format!("cannot create {}", directory.display()))?;
        let file = MarksFile {
            marks: self.marks.clone(),
        };
        preset::replace(&self.path, &(serde_json::to_string_pretty(&file)? + "\n"))
    }

    /// The 0-based index of the mark `name`.
    fn index_of(&self, name: &str) -> Result<usize> {
        self.marks
            .iter()
            .position(|mark| mark.name == name)
            .with_context(|| format!("no mark named {name}"))
    }

    fn index_at(&self, position: usize) -> Result<usize> {
        let index = position.checked_sub(1).filter(|&i| i < self.marks.len());
        index.with_context(|| {
            format!(
                "no mark at position {position} ({} marked)",
                self.marks.len()
            )
        })
    }

    /// One menu row per mark, in position order; a keyed position shows its
    /// key as the subtitle.
    fn items(&self) -> Vec<PickItem> {
        self.marks
            .iter()
            .enumerate()
            .map(|(index, mark)| PickItem {
                id: mark.name.clone(),
                title: safe_label(&mark.name),
                subtitle: key(index).map(str::to_owned),
                icon: MARK_ICON,
            })
            .collect()
    }

    /// Removes every mark holding `session_id`, storing the list when it
    /// changed.
    pub fn forget_session(&mut self, session_id: &str) -> Result<()> {
        let before = self.marks.len();
        self.marks
            .retain(|mark| mark.session_id.as_deref() != Some(session_id));
        self.store_if(self.marks.len() != before)
    }

    /// Removes the mark `name`, if any, storing the list when it changed.
    pub fn forget_name(&mut self, name: &str) -> Result<()> {
        let before = self.marks.len();
        self.marks.retain(|mark| mark.name != name);
        self.store_if(self.marks.len() != before)
    }

    fn store_if(&self, changed: bool) -> Result<()> {
        if changed { self.store() } else { Ok(()) }
    }
}

fn parse(text: &str) -> Result<Vec<Mark>> {
    // Serde would also accept a positional array for a struct.
    let value: serde_json::Value = serde_json::from_str(text)?;
    ensure!(value.is_object(), "the file must contain a JSON object");
    if let Some(marks) = value.get("marks").and_then(serde_json::Value::as_array) {
        for (index, mark) in marks.iter().enumerate() {
            if let Some(server) = mark.as_object().and_then(|mark| mark.get("server")) {
                ensure!(
                    server.as_str().is_some_and(|server| !server.is_empty()),
                    r#"mark {} has a "server" that is not a non-empty string"#,
                    index + 1
                );
            }
        }
    }
    let file: MarksFile = serde_json::from_value(value)?;
    for (index, mark) in file.marks.iter().enumerate() {
        let number = index + 1;
        ensure!(
            !mark.name.is_empty(),
            r#"mark {number} needs a non-empty string "name""#
        );
        if file.marks[..index]
            .iter()
            .any(|seen| seen.name == mark.name)
        {
            bail!("duplicate mark {:?}", mark.name);
        }
    }
    Ok(file.marks)
}

/// The key reaching the 0-based `index`, if it has one.
fn key(index: usize) -> Option<&'static str> {
    KEYS.get(index).copied()
}

/// The marks menu: a row per mark, then a "Move…" row when there are at least
/// two marks, then an "Unmark…" row whose id `unmark_id` is never a mark's
/// name. The `move_id` of the "Move…" row is never a mark's name either, nor
/// `unmark_id`, so the Lua bridge can tell the two apart from a chosen mark and
/// open `menu move` or `menu unmark`. No marks means no rows at all.
#[derive(Debug, Serialize)]
pub struct MarksMenu {
    #[serde(flatten)]
    menu: Menu,
    unmark_id: String,
    move_id: String,
}

pub fn menu(marks: &Marks) -> MarksMenu {
    let mut unmark_id = UNMARK_ROW.to_owned();
    while marks.marks.iter().any(|mark| mark.name == unmark_id) {
        unmark_id.push('+');
    }
    let mut move_id = MOVE_ROW.to_owned();
    while marks.marks.iter().any(|mark| mark.name == move_id) || move_id == unmark_id {
        move_id.push('+');
    }
    let mut items = marks.items();
    if !items.is_empty() {
        if marks.marks.len() > 1 {
            items.push(PickItem {
                id: move_id.clone(),
                title: "Move…".to_owned(),
                subtitle: None,
                icon: MOVE_ICON,
            });
        }
        items.push(PickItem {
            id: unmark_id.clone(),
            title: "Unmark…".to_owned(),
            subtitle: None,
            icon: UNMARK_ICON,
        });
    }
    MarksMenu {
        menu: Menu::new(Mode::Marks, items),
        unmark_id,
        move_id,
    }
}

pub fn unmark_menu(marks: &Marks) -> Menu {
    Menu::new(Mode::Unmark, marks.items())
}

pub fn move_menu(marks: &Marks) -> Menu {
    Menu::new(Mode::Move, marks.items())
}

/// What `mark` did, printed as `{"status": …, "name": …, "position": …,
/// "key": …, "saved": …}`; `key` is left out past the keyed positions.
#[derive(Debug, PartialEq, Serialize)]
pub struct Marked {
    status: MarkStatus,
    name: String,
    position: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<&'static str>,
    /// Whether a preset was written for the session first.
    saved: bool,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum MarkStatus {
    /// Appended at the end of the list.
    Added,
    /// Already marked: its session was updated and it kept its position.
    Updated,
}

/// Marks session `session_id`, saving it as a preset first when it has none.
///
/// The marks file is read before anything is saved, so a broken one changes
/// nothing. The preset is saved exactly as `save` would, so an unlabelled
/// session is refused with the same error. `server` is the Rex server the
/// session lives on and is recorded in a newly saved preset.
pub fn mark(
    rex: &impl SessionReader,
    server: Option<&str>,
    marks: &mut Marks,
    sessions_dir: &Path,
    session_id: &str,
    home: Option<&Path>,
    command_line: impl Fn(u32) -> Option<String>,
) -> Result<Marked> {
    mark_servers(
        rex,
        &[server],
        marks,
        sessions_dir,
        session_id,
        home,
        &command_line,
    )
}

/// Marks `session_id`, trying each server in order until `save` succeeds on
/// one, then records that server in the mark.
pub fn mark_servers(
    rex: &impl SessionReader,
    servers: &[Option<&str>],
    marks: &mut Marks,
    sessions_dir: &Path,
    session_id: &str,
    home: Option<&Path>,
    command_line: &impl Fn(u32) -> Option<String>,
) -> Result<Marked> {
    let mut first_error = None;
    let mut saved = None;
    for &server in servers {
        match save::save(rex, server, sessions_dir, session_id, None, home, command_line) {
            Ok(Saved::Created { name, .. }) => {
                saved = Some((name, true, server));
                break;
            }
            Ok(Saved::Exists { name, .. }) => {
                saved = Some((name, false, server));
                break;
            }
            Ok(Saved::Overwritten { .. }) => {
                unreachable!("save without --overwrite never overwrites")
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    let Some((name, saved, server)) = saved else {
        return Err(first_error.unwrap_or_else(|| anyhow::anyhow!("mark needs at least one server")));
    };
    let session_id = Some(session_id.to_owned());
    let mark_server = server.map(str::to_owned);
    let before = marks.marks.clone();
    let (status, index) = match marks.index_of(&name) {
        Ok(index) => {
            marks.marks[index].session_id = session_id;
            marks.marks[index].server = mark_server;
            (MarkStatus::Updated, index)
        }
        Err(_) => {
            marks.marks.push(Mark {
                name: name.clone(),
                session_id,
                server: mark_server,
            });
            (MarkStatus::Added, marks.marks.len() - 1)
        }
    };
    if let Err(error) = marks.store() {
        marks.marks = before;
        return Err(error);
    }
    Ok(Marked {
        status,
        name,
        position: index + 1,
        key: key(index),
        saved,
    })
}

/// What `unmark` did: `{"status": "removed", "name": …, "position": …}`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Unmarked {
    Removed { name: String, position: usize },
}

pub fn unmark(marks: &mut Marks, name: &str) -> Result<Unmarked> {
    let index = marks.index_of(name)?;
    let mark = marks.marks.remove(index);
    marks.store()?;
    Ok(Unmarked::Removed {
        name: mark.name,
        position: index + 1,
    })
}

/// What `move` did, printed as one JSON object tagged by `status`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Moved {
    /// Nothing was written. `menu` lists the positions the mark can go to.
    Choose {
        name: String,
        from: usize,
        menu: Menu,
    },
    /// The mark moved to `to`, or was already there and the file untouched.
    Moved {
        name: String,
        from: usize,
        to: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<&'static str>,
    },
}

/// Asks where the mark `name` goes: one row per position, its id the position
/// as a decimal string, its title the position and the key reaching it, and its
/// subtitle the mark that position holds now.
///
/// Nothing is written and the list is read without the lock, since this only
/// reports what `move --to` would do.
pub fn choose(marks: &Marks, name: &str) -> Result<Moved> {
    let from = marks.index_of(name)?;
    let items = marks
        .marks
        .iter()
        .enumerate()
        .map(|(index, mark)| PickItem {
            id: (index + 1).to_string(),
            title: match key(index) {
                Some(key) => format!("{} · {key}", index + 1),
                None => (index + 1).to_string(),
            },
            subtitle: Some(safe_label(&mark.name)),
            icon: MARK_ICON,
        })
        .collect();
    Ok(Moved::Choose {
        name: name.to_owned(),
        from: from + 1,
        menu: Menu::moving(name, items),
    })
}

/// Moves the mark `name` to the 1-based `position`, so the marks between shift
/// by one. A mark already there is reported without writing the file.
pub fn move_to(marks: &mut Marks, name: &str, position: usize) -> Result<Moved> {
    let index = marks.index_of(name)?;
    ensure!(
        position != 0 && position <= marks.marks.len(),
        "no position {position} ({} marked)",
        marks.marks.len()
    );
    let from = index + 1;
    if position != from {
        let mark = marks.marks.remove(index);
        marks.marks.insert(position - 1, mark);
        marks.store()?;
    }
    Ok(Moved::Moved {
        name: name.to_owned(),
        from,
        to: position,
        key: key(position - 1),
    })
}

/// Which mark `jump-mark` goes to.
#[derive(Debug, Clone)]
pub enum Selector {
    Position(usize),
    Name(String),
}

/// Goes to the mark `selector` names.
///
/// Its recorded session is used while it runs and still carries the mark's
/// name. Otherwise this is `jump` for the name: the one session labelled with
/// it, else a new session from its preset, in `shell` when one is configured.
/// A mark with neither is an error. The session found is recorded when it
/// changed. The mark's preset is loaded first so its own `server`, when set,
/// overrides the manager-wide `server` for checking and creating.
pub fn jump(
    rex: &impl RexApi,
    marks: &mut Marks,
    sessions_dir: &Path,
    selector: &Selector,
    home: Option<&Path>,
    shell: Option<&str>,
    server: Option<&str>,
) -> Result<Target> {
    let index = match selector {
        Selector::Position(position) => marks.index_at(*position)?,
        Selector::Name(name) => marks.index_of(name)?,
    };
    let mark = marks.marks[index].clone();
    let preset = preset::get(sessions_dir, &mark.name)?;
    let server = preset
        .as_ref()
        .and_then(|preset| preset.server.as_deref())
        .or(mark.server.as_deref())
        .or(server);
    let sessions = rex.list_sessions(server)?;
    let target_server = server.map(str::to_owned);

    let recorded = mark.session_id.as_deref().filter(|id| {
        sessions
            .iter()
            .any(|session| session.session_id == *id && session.label == mark.name)
    });
    let target = if let Some(id) = recorded {
        Target {
            session_id: id.to_owned(),
            window_id: None,
            server: target_server.clone(),
        }
    } else {
        match session::labelled(&sessions, &mark.name)? {
            Some(session) => Target {
                session_id: session.session_id.clone(),
                window_id: None,
                server: target_server.clone(),
            },
            None => {
                let Some(preset) = &preset else {
                    bail!(
                        "mark {} has no running session and no preset; unmark it",
                        mark.name
                    );
                };
                session::create(rex, preset, home, shell, server)?
            }
        }
    };
    let changed = marks.marks[index].session_id.as_deref() != Some(target.session_id.as_str())
        || marks.marks[index].server != target_server;
    if changed {
        marks.marks[index].session_id = Some(target.session_id.clone());
        marks.marks[index].server = target_server;
        marks.store()?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct FakeRex {
        sessions: Vec<crate::rex::Session>,
        listed_servers: RefCell<Vec<Option<String>>>,
        created_servers: RefCell<Vec<Option<String>>>,
    }

    impl RexApi for FakeRex {
        fn list_hosts(&self, _: Option<&str>) -> Result<Vec<crate::rex::Host>> {
            Ok(Vec::new())
        }

        fn list_sessions(&self, server: Option<&str>) -> Result<Vec<crate::rex::Session>> {
            self.listed_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            Ok(self.sessions.clone())
        }

        fn create_session(
            &self,
            server: Option<&str>,
            _: &crate::rex::CreateSession,
        ) -> Result<crate::rex::CreatedSession> {
            self.created_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            Ok(crate::rex::CreatedSession {
                session_id: "session:new".into(),
                initial_windows: vec![crate::rex::CreatedWindow {
                    window_id: "window:first".into(),
                }],
            })
        }

        fn destroy_session(&self, _: Option<&str>, _: &str) -> Result<()> {
            unreachable!("jump_mark never destroys")
        }
    }

    fn marks_with(path: &Path, marks: Vec<Mark>) -> Marks {
        Marks {
            path: path.join(FILE_NAME),
            marks,
            _lock: None,
        }
    }

    #[test]
    fn jump_uses_the_preset_server_override_and_falls_back_to_global() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("d.json"),
            r#"{"name":"dotfiles","server":"THD Preset","tabs":[{"cwd":"/d"}]}"#,
        )
        .unwrap();
        let rex = FakeRex::default();
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "dotfiles".into(),
                session_id: Some("session:gone".into()),
                server: None,
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.session_id, "session:new");
        assert_eq!(target.server.as_deref(), Some("THD Preset"));
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Preset".to_string())]
        );
        assert_eq!(
            *rex.created_servers.borrow(),
            vec![Some("THD Preset".to_string())]
        );
        assert_eq!(marks.marks[0].session_id.as_deref(), Some("session:new"));

        let fallback_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            fallback_dir.path().join("notes.json"),
            r#"{"name":"notes","tabs":[{"cwd":"/n"}]}"#,
        )
        .unwrap();
        let fallback = FakeRex::default();
        let mut marks = marks_with(
            fallback_dir.path(),
            vec![Mark {
                name: "notes".into(),
                session_id: Some("session:gone".into()),
                server: None,
            }],
        );
        let target = jump(
            &fallback,
            &mut marks,
            fallback_dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();
        assert_eq!(target.server.as_deref(), Some("THD Global"));
        assert_eq!(
            *fallback.listed_servers.borrow(),
            vec![Some("THD Global".to_string())]
        );
        assert_eq!(
            *fallback.created_servers.borrow(),
            vec![Some("THD Global".to_string())]
        );
    }

    #[test]
    fn jump_carries_the_effective_server_on_recorded_and_labelled_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let marks_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("d.json"),
            r#"{"name":"dotfiles","server":"THD Preset","tabs":[{"cwd":"/d"}]}"#,
        )
        .unwrap();
        let rex = FakeRex {
            sessions: vec![crate::rex::Session {
                session_id: "session:1".into(),
                label: "dotfiles".into(),
            }],
            ..FakeRex::default()
        };
        let mut marks = marks_with(
            marks_dir.path(),
            vec![Mark {
                name: "dotfiles".into(),
                session_id: Some("session:1".into()),
                server: None,
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.session_id, "session:1");
        assert_eq!(target.server.as_deref(), Some("THD Preset"));
        assert!(rex.created_servers.borrow().is_empty());

        let fallback = FakeRex {
            sessions: vec![crate::rex::Session {
                session_id: "session:2".into(),
                label: "ghost".into(),
            }],
            ..FakeRex::default()
        };
        let mut marks = marks_with(
            marks_dir.path(),
            vec![Mark {
                name: "ghost".into(),
                session_id: Some("session:gone".into()),
                server: None,
            }],
        );
        let target = jump(
            &fallback,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.session_id, "session:2");
        assert_eq!(target.server.as_deref(), Some("THD Global"));
    }

    #[test]
    fn jump_without_a_preset_uses_global_server_and_keeps_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let rex = FakeRex::default();
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "ghost".into(),
                session_id: Some("session:9".into()),
                server: None,
            }],
        );

        let error = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "mark ghost has no running session and no preset; unmark it"
        );
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Global".to_string())]
        );
        assert!(rex.created_servers.borrow().is_empty());
    }

    #[test]
    fn a_missing_session_id_is_left_out_of_the_file() {
        let marks = Marks {
            path: PathBuf::from("/unused"),
            marks: vec![Mark {
                name: "notes".into(),
                session_id: None,
                server: None,
            }],
            _lock: None,
        };
        let file = MarksFile {
            marks: marks.marks.clone(),
        };

        assert_eq!(
            serde_json::to_string(&file).unwrap(),
            r#"{"marks":[{"name":"notes"}]}"#
        );
    }

    #[test]
    fn only_the_first_four_positions_have_keys() {
        let keys: Vec<_> = (0..6).map(key).collect();

        assert_eq!(
            keys,
            [Some("q"), Some("w"), Some("e"), Some("r"), None, None]
        );
    }

    #[test]
    fn parses_and_round_trips_an_optional_mark_server() {
        let marks = parse(
            r#"{"marks":[{"name":"a","session_id":"session:1","server":"THD Remote"},{"name":"b"}]}"#,
        )
        .unwrap();
        assert_eq!(marks[0].server.as_deref(), Some("THD Remote"));
        assert_eq!(marks[1].server, None);

        let file = MarksFile {
            marks: vec![
                Mark {
                    name: "a".into(),
                    session_id: Some("session:1".into()),
                    server: Some("THD Remote".into()),
                },
                Mark {
                    name: "b".into(),
                    session_id: None,
                    server: None,
                },
            ],
        };
        let text = serde_json::to_string(&file).unwrap();
        assert!(text.contains(r#""server":"THD Remote""#), "{text}");
        assert_eq!(text.matches("\"server\"").count(), 1, "{text}");

        for value in [r#""""#, "null", "7"] {
            let text = format!(r#"{{"marks":[{{"name":"a","server":{value}}}]}}"#);
            let error = parse(&text).unwrap_err().to_string();
            assert!(error.contains("server"), "{value}: {error}");
            assert!(error.contains("non-empty string"), "{value}: {error}");
        }
    }

    #[test]
    fn mark_stores_and_updates_the_server_and_omits_it_for_local() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();

        struct FakeView;
        impl SessionReader for FakeView {
            fn session_view(&self, _: Option<&str>, _: &str) -> Result<crate::rex::SessionView> {
                Ok(serde_json::from_str(
                    r#"{"session_id":"session:1","label":"remote","windows":[{"window_id":"w","focused_block_id":"b","layers":[{"blocks":[{"block_id":"b","flavor":"com.superlogical.terminal.shell"}]}]}]}"#,
                )?)
            }

            fn terminal_pwd(
                &self,
                _: Option<&str>,
                _: &str,
                _: &str,
            ) -> Result<crate::rex::TerminalPwd> {
                Ok(serde_json::from_str(r#"{"pwd":"file://host/srv/app"}"#)?)
            }

            fn terminal_process(
                &self,
                _: Option<&str>,
                _: &str,
                _: &str,
            ) -> Result<crate::rex::TerminalProcess> {
                Ok(serde_json::from_str(r#"{}"#)?)
            }
        }

        let mut marks = marks_with(dir.path(), Vec::new());
        mark(
            &FakeView,
            Some("THD Remote"),
            &mut marks,
            &sessions,
            "session:1",
            None,
            |_| None,
        )
        .unwrap();
        assert_eq!(marks.marks[0].server.as_deref(), Some("THD Remote"));
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(text.contains(r#""server": "THD Remote""#), "{text}");
        let preset = std::fs::read_to_string(sessions.join("remote.json")).unwrap();
        assert!(preset.contains(r#""server": "THD Remote""#), "{preset}");

        mark(
            &FakeView,
            None,
            &mut marks,
            &sessions,
            "session:1",
            None,
            |_| None,
        )
        .unwrap();
        assert_eq!(marks.marks[0].server, None);
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(!text.contains("\"server\""), "{text}");
    }

    #[test]
    fn jump_prefers_the_presets_server_over_the_marks_and_the_global_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("d.json"),
            r#"{"name":"dotfiles","server":"THD Preset","tabs":[{"cwd":"/d"}]}"#,
        )
        .unwrap();
        let rex = FakeRex {
            sessions: vec![crate::rex::Session {
                session_id: "session:1".into(),
                label: "dotfiles".into(),
            }],
            ..FakeRex::default()
        };
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "dotfiles".into(),
                session_id: Some("session:1".into()),
                server: Some("THD Mark".into()),
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.server.as_deref(), Some("THD Preset"));
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Preset".to_string())]
        );
        assert_eq!(marks.marks[0].server.as_deref(), Some("THD Preset"));
    }

    #[test]
    fn jump_uses_the_marks_server_over_the_global_when_the_preset_has_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("d.json"),
            r#"{"name":"dotfiles","tabs":[{"cwd":"/d"}]}"#,
        )
        .unwrap();
        let rex = FakeRex::default();
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "dotfiles".into(),
                session_id: Some("session:gone".into()),
                server: Some("THD Mark".into()),
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.server.as_deref(), Some("THD Mark"));
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Mark".to_string())]
        );
        assert_eq!(
            *rex.created_servers.borrow(),
            vec![Some("THD Mark".to_string())]
        );
        assert_eq!(marks.marks[0].server.as_deref(), Some("THD Mark"));
    }

    #[test]
    fn jump_uses_the_marks_server_without_a_preset_and_returns_it_on_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let rex = FakeRex {
            sessions: vec![crate::rex::Session {
                session_id: "session:1".into(),
                label: "ghost".into(),
            }],
            ..FakeRex::default()
        };
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "ghost".into(),
                session_id: Some("session:gone".into()),
                server: Some("THD Mark".into()),
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.session_id, "session:1");
        assert_eq!(target.server.as_deref(), Some("THD Mark"));
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Mark".to_string())]
        );
        assert_eq!(marks.marks[0].server.as_deref(), Some("THD Mark"));
        assert_eq!(marks.marks[0].session_id.as_deref(), Some("session:1"));
    }

    #[test]
    fn jump_records_the_effective_server_on_a_recorded_mark() {
        let dir = tempfile::tempdir().unwrap();
        let rex = FakeRex {
            sessions: vec![crate::rex::Session {
                session_id: "session:1".into(),
                label: "dotfiles".into(),
            }],
            ..FakeRex::default()
        };
        let mut marks = marks_with(
            dir.path(),
            vec![Mark {
                name: "dotfiles".into(),
                session_id: Some("session:1".into()),
                server: None,
            }],
        );

        let target = jump(
            &rex,
            &mut marks,
            dir.path(),
            &Selector::Position(1),
            None,
            None,
            Some("THD Global"),
        )
        .unwrap();

        assert_eq!(target.session_id, "session:1");
        assert_eq!(target.server.as_deref(), Some("THD Global"));
        assert_eq!(marks.marks[0].server.as_deref(), Some("THD Global"));
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(text.contains(r#""server": "THD Global""#), "{text}");
    }

}
