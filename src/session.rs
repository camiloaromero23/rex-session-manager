//! Jumping to a project's session: reuse it by label, or create it from the
//! preset.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::{
    preset::{Preset, Presets, Tab},
    rex::{Block, CreateSession, InitialWindow, Layout, RexApi, Session, TerminalOptions},
};

const SHELL_FLAVOR: &str = "com.superlogical.terminal.shell";

/// Where to go after a jump. `window_id` is set only for a newly created
/// session, so an existing one keeps its current tab.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    /// The Rex server hosting the session; left out for the local server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

/// Returns the session labelled `project`, creating it from its preset when no
/// session has that label.
///
/// The label match is exact and case-sensitive. Two sessions sharing the label
/// is an error rather than a guess. `shell` is the shell a new session's tabs
/// start; `None` leaves that to Rex. `server` is the manager-wide Rex server;
/// the preset's own `server`, when set, overrides it for both listing and
/// creating.
pub fn jump(
    rex: &impl RexApi,
    presets: &Presets,
    project: &str,
    shell: Option<&str>,
    server: Option<&str>,
) -> Result<Target> {
    let preset = presets
        .get(project)
        .with_context(|| format!("unknown project: {project}"))?;
    let server = effective_server(preset, server);

    let sessions = rex.list_sessions(server)?;
    match labelled(&sessions, project)? {
        Some(session) => Ok(Target {
            session_id: session.session_id.clone(),
            window_id: None,
            server: server.map(str::to_owned),
        }),
        None => create(rex, preset, std::env::home_dir().as_deref(), shell, server),
    }
}

/// The preset's own server when set, else the manager-wide `fallback`.
pub fn effective_server<'a>(preset: &'a Preset, fallback: Option<&'a str>) -> Option<&'a str> {
    preset.server.as_deref().or(fallback)
}

/// The one session labelled exactly `label`, if any; two is an error.
pub fn labelled<'a>(sessions: &'a [Session], label: &str) -> Result<Option<&'a Session>> {
    let mut matches = sessions.iter().filter(|session| session.label == label);
    match (matches.next(), matches.next()) {
        (Some(_), Some(_)) => bail!("more than one session is labelled {label}"),
        (session, _) => Ok(session),
    }
}

/// Creates a session from `preset` and targets its first window.
pub fn create(
    rex: &impl RexApi,
    preset: &Preset,
    home: Option<&Path>,
    shell: Option<&str>,
    server: Option<&str>,
) -> Result<Target> {
    let created = rex.create_session(server, &create_request(preset, home, shell, server))?;
    Ok(Target {
        session_id: created.session_id,
        window_id: created
            .initial_windows
            .into_iter()
            .next()
            .map(|w| w.window_id),
        server: server.map(str::to_owned),
    })
}

/// The `session.create` request for a preset: one window per tab.
fn create_request(
    preset: &Preset,
    home: Option<&Path>,
    shell: Option<&str>,
    server: Option<&str>,
) -> CreateSession {
    CreateSession {
        label: preset.name.clone(),
        initial_windows: preset
            .tabs
            .iter()
            .map(|tab| InitialWindow {
                layout: Layout {
                    block: Block {
                        flavor: SHELL_FLAVOR,
                        options: terminal_options(tab, home, shell, server),
                        host: tab.host.clone(),
                    },
                },
            })
            .collect(),
    }
}

/// A tab's options: `cwd`, the text a preset `run` types into the shell, and
/// the `shell` to start when one is configured. No `command`, so a `run` stays
/// in the foreground until it exits; no `shell` leaves the choice to Rex, which
/// starts its own default shell as a login shell.
fn terminal_options(
    tab: &Tab,
    home: Option<&Path>,
    shell: Option<&str>,
    server: Option<&str>,
) -> TerminalOptions {
    let cwd = if server.is_some() || tab.host.is_some() {
        tab.cwd.clone()
    } else {
        expand_home(&tab.cwd, home)
    };
    TerminalOptions {
        cwd,
        initial_input: tab.run.as_ref().map(|run| format!("{run}\n")),
        shell: shell.map(str::to_owned),
    }
}

/// Expands only a leading `~/`; everything else, spaces included, stays literal.
fn expand_home(path: &str, home: Option<&Path>) -> String {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest).display().to_string(),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::rex::{CreatedSession, CreatedWindow, Session};

    /// An in-memory Rex server that records the sessions it is asked to create
    /// and each tab's options.
    #[derive(Default)]
    struct FakeRex {
        sessions: Vec<Session>,
        created: RefCell<Vec<String>>,
        options: RefCell<Vec<serde_json::Value>>,
        listed_servers: RefCell<Vec<Option<String>>>,
        created_servers: RefCell<Vec<Option<String>>>,
    }

    impl RexApi for FakeRex {
        fn list_hosts(&self, _: Option<&str>) -> Result<Vec<crate::rex::Host>> {
            Ok(Vec::new())
        }

        fn list_sessions(&self, server: Option<&str>) -> Result<Vec<Session>> {
            self.listed_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            Ok(self.sessions.clone())
        }

        fn create_session(
            &self,
            server: Option<&str>,
            request: &CreateSession,
        ) -> Result<CreatedSession> {
            self.created_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            self.created.borrow_mut().push(request.label.clone());
            self.options.borrow_mut().extend(
                request
                    .initial_windows
                    .iter()
                    .map(|window| serde_json::to_value(&window.layout.block.options).unwrap()),
            );
            Ok(CreatedSession {
                session_id: "session:new".into(),
                initial_windows: vec![
                    CreatedWindow {
                        window_id: "window:first".into(),
                    },
                    CreatedWindow {
                        window_id: "window:second".into(),
                    },
                ],
            })
        }

        fn destroy_session(&self, _: Option<&str>, _: &str) -> Result<()> {
            unreachable!("jump never destroys")
        }
    }

    fn presets() -> Presets {
        let preset = Preset {
            name: "dotfiles".into(),
            server: None,
            tabs: vec![
                Tab {
                    cwd: "~/dotfiles".into(),
                    run: Some("nvim".into()),
                    host: None,
                },
                Tab {
                    cwd: "/tmp/with space".into(),
                    run: None,
                    host: None,
                },
            ],
        };
        Presets::from([(preset.name.clone(), preset)])
    }

    fn session(id: &str, label: &str) -> Session {
        Session {
            session_id: id.into(),
            label: label.into(),
        }
    }

    #[test]
    fn reuses_the_session_with_the_exact_label() {
        let rex = FakeRex {
            sessions: vec![
                session("session:a", "Dotfiles"),
                session("session:b", "dotfiles"),
            ],
            ..FakeRex::default()
        };

        let target = jump(&rex, &presets(), "dotfiles", None, None).unwrap();

        assert_eq!(
            target,
            Target {
                session_id: "session:b".into(),
                window_id: None,
                server: None,
            }
        );
        assert!(rex.created.borrow().is_empty());
        assert_eq!(*rex.listed_servers.borrow(), vec![None]);
    }

    #[test]
    fn creates_a_missing_session_and_targets_its_first_window() {
        let rex = FakeRex::default();

        let target = jump(&rex, &presets(), "dotfiles", None, None).unwrap();

        assert_eq!(
            target,
            Target {
                session_id: "session:new".into(),
                window_id: Some("window:first".into()),
                server: None,
            }
        );
        assert_eq!(*rex.created.borrow(), ["dotfiles"]);
        assert_eq!(*rex.listed_servers.borrow(), vec![None]);
        assert_eq!(*rex.created_servers.borrow(), vec![None]);
    }

    #[test]
    fn a_new_session_forwards_the_shell_it_was_given() {
        let rex = FakeRex::default();

        jump(&rex, &presets(), "dotfiles", Some("/opt/homebrew/bin/fish"), None).unwrap();

        assert_eq!(rex.options.borrow().len(), 2, "one set per tab");
        for options in rex.options.borrow().iter() {
            assert_eq!(options["shell"], "/opt/homebrew/bin/fish");
        }
    }

    #[test]
    fn refuses_an_ambiguous_label() {
        let rex = FakeRex {
            sessions: vec![
                session("session:a", "dotfiles"),
                session("session:b", "dotfiles"),
            ],
            ..FakeRex::default()
        };

        let error = jump(&rex, &presets(), "dotfiles", None, None).unwrap_err();

        assert_eq!(
            error.to_string(),
            "more than one session is labelled dotfiles"
        );
        assert!(rex.created.borrow().is_empty());
    }

    #[test]
    fn refuses_an_unknown_project() {
        let error = jump(&FakeRex::default(), &presets(), "nope", None, None).unwrap_err();
        assert_eq!(error.to_string(), "unknown project: nope");
    }

    #[test]
    fn jump_uses_the_preset_server_over_the_global_one_and_falls_back_to_global() {
        let remote = Preset::parse(
            r#"{"name":"remote","server":"THD Preset","tabs":[{"cwd":"/d"}]}"#,
        )
        .unwrap();
        let remote_presets = Presets::from([(remote.name.clone(), remote)]);

        let rex = FakeRex::default();
        let target = jump(&rex, &remote_presets, "remote", None, Some("THD Global")).unwrap();
        assert_eq!(target.server.as_deref(), Some("THD Preset"));
        assert_eq!(
            *rex.listed_servers.borrow(),
            vec![Some("THD Preset".to_string())]
        );
        assert_eq!(
            *rex.created_servers.borrow(),
            vec![Some("THD Preset".to_string())]
        );

        let fallback = FakeRex::default();
        let target = jump(&fallback, &presets(), "dotfiles", None, Some("THD Global")).unwrap();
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
    fn builds_one_window_per_tab_that_leaves_the_shell_to_rex() {
        let request = create_request(&presets()["dotfiles"], Some(Path::new("/Users/me")), None, None);

        let options: Vec<_> = request
            .initial_windows
            .iter()
            .map(|window| serde_json::to_value(&window.layout.block.options).unwrap())
            .collect();
        assert_eq!(
            options,
            [
                serde_json::json!({"cwd": "/Users/me/dotfiles", "initial_input": "nvim\n"}),
                serde_json::json!({"cwd": "/tmp/with space"}),
            ]
        );
    }

    #[test]
    fn builds_one_window_per_tab_that_starts_the_given_shell() {
        let request = create_request(
            &presets()["dotfiles"],
            Some(Path::new("/Users/me")),
            Some("/opt/homebrew/bin/fish"),
            None,
        );

        let options: Vec<_> = request
            .initial_windows
            .iter()
            .map(|window| serde_json::to_value(&window.layout.block.options).unwrap())
            .collect();
        assert_eq!(
            options,
            [
                serde_json::json!({"cwd": "/Users/me/dotfiles", "initial_input": "nvim\n",
                    "shell": "/opt/homebrew/bin/fish"}),
                serde_json::json!({"cwd": "/tmp/with space", "shell": "/opt/homebrew/bin/fish"}),
            ]
        );
    }

    #[test]
    fn expands_only_a_leading_tilde_slash() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(expand_home("~/notes", home), "/Users/me/notes");
        assert_eq!(expand_home("~notes", home), "~notes");
        assert_eq!(expand_home("/a/~/b", home), "/a/~/b");
        assert_eq!(expand_home("~/notes", None), "~/notes");
    }

    #[test]
    fn forwards_each_host_and_keeps_a_remote_cwd_literal() {
        let preset = Preset::parse(
            r#"{"name":"remote","tabs":[{"cwd":"~/work","host":"host:abc","run":"nvim"},{"cwd":"~/local"}]}"#,
        )
        .unwrap();

        let request = create_request(&preset, Some(Path::new("/Users/me")), None, None);
        let blocks: Vec<_> = request
            .initial_windows
            .iter()
            .map(|window| serde_json::to_value(&window.layout.block).unwrap())
            .collect();
        assert_eq!(
            blocks,
            [
                serde_json::json!({
                    "flavor": SHELL_FLAVOR,
                    "options": {"cwd": "~/work", "initial_input": "nvim\n"},
                    "host": "host:abc"
                }),
                serde_json::json!({
                    "flavor": SHELL_FLAVOR,
                    "options": {"cwd": "/Users/me/local"}
                }),
            ]
        );
    }

    #[test]
    fn a_remote_server_keeps_tilde_cwd_literal_for_local_tabs() {
        let preset = Preset::parse(r#"{"name":"remote","tabs":[{"cwd":"~/work"}]}"#).unwrap();

        let request = create_request(&preset, Some(Path::new("/Users/me")), None, Some("THD MacBook Pro"));
        let options: Vec<_> = request
            .initial_windows
            .iter()
            .map(|window| serde_json::to_value(&window.layout.block.options).unwrap())
            .collect();
        assert_eq!(
            options,
            [serde_json::json!({"cwd": "~/work"})],
            "a remote server's HOME is not the local HOME"
        );
    }
}
