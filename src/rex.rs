//! Typed access to the Rex server API.
//!
//! [`RexApi`] is the small surface the session manager needs; [`RexCli`]
//! implements it with `rex [-S HOST] api call METHOD JSON`, which is the
//! documented, stable way for an external process to reach the server.
//! Arguments are passed as separate process arguments, never through a shell.

use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The Rex server operations the session manager uses. `server` selects the
/// Rex host when set, or the local server when `None`.
pub trait RexApi {
    fn list_sessions(&self, server: Option<&str>) -> Result<Vec<Session>>;
    fn list_hosts(&self, server: Option<&str>) -> Result<Vec<Host>>;
    fn create_session(
        &self,
        server: Option<&str>,
        request: &CreateSession,
    ) -> Result<CreatedSession>;
    fn destroy_session(&self, server: Option<&str>, session_id: &str) -> Result<()>;
}

/// The Rex client operations session selection uses. `server` selects the
/// Rex host when set, or the local server when `None`.
pub trait ClientApi {
    /// Describes one client on `server`, including the invoking app's kind,
    /// platform, name, and label.
    fn inspect_client(
        &self,
        server: Option<&str>,
        client_id: &str,
        timeout: Duration,
    ) -> Result<ClientRecord>;
    /// Lists the clients connected to `server` and their connection state.
    fn list_clients(&self, server: Option<&str>, timeout: Duration) -> Result<Vec<ClientRecord>>;
    /// Performs a client action on `server`, such as `session.select`.
    fn perform_client(
        &self,
        server: Option<&str>,
        request: &ClientPerform,
        timeout: Duration,
    ) -> Result<()>;
}

/// The read-only Rex server operations `save` uses to describe a session.
pub trait SessionReader {
    fn session_view(&self, server: Option<&str>, session_id: &str) -> Result<SessionView>;
    fn terminal_pwd(
        &self,
        server: Option<&str>,
        session_id: &str,
        block_id: &str,
    ) -> Result<TerminalPwd>;
    fn terminal_process(
        &self,
        server: Option<&str>,
        session_id: &str,
        block_id: &str,
    ) -> Result<TerminalProcess>;
}

/// Output of `session.view`: windows in tab order, each with its layers and
/// blocks. Only the fields `save` reads are modelled; the rest is ignored.
#[derive(Debug, Deserialize)]
pub struct SessionView {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub windows: Vec<WindowView>,
}

#[derive(Debug, Deserialize)]
pub struct WindowView {
    #[serde(default)]
    pub focused_block_id: Option<String>,
    #[serde(default)]
    pub layers: Vec<LayerView>,
}

#[derive(Debug, Deserialize)]
pub struct LayerView {
    #[serde(default)]
    pub blocks: Vec<BlockView>,
}

#[derive(Debug, Deserialize)]
pub struct BlockView {
    pub block_id: String,
    #[serde(default)]
    pub flavor: String,
    /// The Rex host record ID for a block on another host; omitted when local.
    #[serde(default)]
    pub host: Option<String>,
}

/// Output of the terminal block method `pwd`: a `file://` URL, reported only
/// by shells that emit it (OSC 7); empty or missing otherwise.
#[derive(Debug, Deserialize)]
pub struct TerminalPwd {
    #[serde(default)]
    pub pwd: Option<String>,
}

/// Output of the terminal block method `process`.
#[derive(Debug, Deserialize)]
pub struct TerminalProcess {
    #[serde(default)]
    pub foreground: Option<ProcessView>,
}

/// A process as Rex describes it. Rex reports no arguments, only `argv0`.
#[derive(Debug, Deserialize)]
pub struct ProcessView {
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub argv0: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

/// One running session, as listed by `session.list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Session {
    pub session_id: String,
    #[serde(default)]
    pub label: String,
}

/// One configured Rex host, as listed by `hosts.list`. Only the label is
/// needed: it is the exact `-S HOST` target and the label shown in menus.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Host {
    #[serde(default)]
    pub label: String,
}

/// Input for `session.create`: the session and its windows in one
/// all-or-nothing call.
#[derive(Debug, PartialEq, Serialize)]
pub struct CreateSession {
    pub label: String,
    pub initial_windows: Vec<InitialWindow>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct InitialWindow {
    pub layout: Layout,
}

/// A layout node. Only single-block windows are needed today; a split would
/// become a second shape here.
#[derive(Debug, PartialEq, Serialize)]
pub struct Layout {
    pub block: Block,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Block {
    pub flavor: &'static str,
    pub options: TerminalOptions,
    /// The Rex host record ID for a block on another host; omitted when local.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Options for the `com.superlogical.terminal.shell` block flavor.
///
/// `command` is left out on purpose, so a `run` stays in the foreground until
/// it exits. `shell` names the shell to start; left out, Rex starts the user's
/// own default shell as a login shell.
#[derive(Debug, PartialEq, Serialize)]
pub struct TerminalOptions {
    pub cwd: String,
    /// Text typed into the terminal once it starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_input: Option<String>,
    /// The shell to start, by path or by name; left out, Rex's own default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

/// Output of `session.create`.
#[derive(Debug, Deserialize)]
pub struct CreatedSession {
    pub session_id: String,
    #[serde(default)]
    pub initial_windows: Vec<CreatedWindow>,
}

#[derive(Debug, Deserialize)]
pub struct CreatedWindow {
    pub window_id: String,
}

#[derive(Deserialize)]
struct SessionList {
    #[serde(default)]
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
struct HostList {
    #[serde(default)]
    hosts: Vec<Host>,
}

/// Identity of a Rex client, as reported by `client.inspect` and
/// `client.list`. Every field is optional in the reply, so missing ones read
/// as empty strings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ClientInfo {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub label: String,
}

/// One Rex client entry from `client.inspect` or `client.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ClientRecord {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub info: ClientInfo,
    #[serde(default)]
    pub connection_state: String,
}

#[derive(Debug, Deserialize)]
struct ClientInspect {
    #[serde(default)]
    client: Option<ClientRecord>,
}

#[derive(Debug, Deserialize)]
struct ClientList {
    #[serde(default)]
    clients: Vec<ClientRecord>,
}

#[derive(Serialize)]
struct ClientTarget<'a> {
    client_id: &'a str,
}

/// Input for `client.perform`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientPerform {
    pub client_id: String,
    pub action: String,
    pub args: ClientSelectArgs,
    pub timeout_ms: u64,
}

/// Arguments of the `session.select` client action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientSelectArgs {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
}

#[derive(Serialize)]
struct SessionTarget<'a> {
    session_id: &'a str,
}

/// Arguments of a block method called by its full name.
#[derive(Serialize)]
struct BlockTarget<'a> {
    session_id: &'a str,
    block_id: &'a str,
}

/// Where the Rex server installs its `rex` client on macOS, relative to `HOME`.
const MACOS_REX: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

/// [`RexApi`] backed by the `rex` command-line client.
#[derive(Debug)]
pub struct RexCli {
    program: PathBuf,
}

impl RexCli {
    /// Finds the `rex` client.
    ///
    /// A Lua action runs this binary with the Rex server's bare environment
    /// (`PATH=/usr/bin:/bin:/usr/sbin:/sbin`, no `REX_BIN_DIR`), so a plain
    /// `PATH` lookup is not enough. In order: `$REX_BIN`, `$REX_BIN_DIR/rex`
    /// (set in Rex terminals), `rex` on `PATH`, then the macOS install location.
    pub fn locate() -> Self {
        let home = env::home_dir();
        let program = locate_rex(
            env::var_os("REX_BIN").map(PathBuf::from),
            env::var_os("REX_BIN_DIR").map(PathBuf::from),
            env::var_os("PATH")
                .map(|path| env::split_paths(&path).collect())
                .unwrap_or_default(),
            home.map(|home| home.join(MACOS_REX)),
            Path::is_file,
        );
        Self { program }
    }

    fn command(&self, server: Option<&str>, method: &str, args: &str) -> Command {
        let mut command = Command::new(&self.program);
        if let Some(server) = server {
            command.args(["-S", server]);
        }
        command.args(["api", "call", method]).arg(args);
        command
    }

    fn call<A, R>(&self, server: Option<&str>, method: &str, args: &A) -> Result<R>
    where
        A: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        let args = serde_json::to_string(args)?;
        let output = self
            .command(server, method, &args)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("cannot run {}", self.program.display()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("{method} failed ({}): {}", output.status, stderr.trim());
        }
        serde_json::from_slice(&output.stdout)
            .with_context(|| format!("{method} returned an unexpected response"))
    }

    /// Like `call`, but kills the `rex` process when it runs past `timeout`.
    fn call_with_timeout<A, R>(
        &self,
        server: Option<&str>,
        method: &str,
        args: &A,
        timeout: Duration,
    ) -> Result<R>
    where
        A: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        let args = serde_json::to_string(args)?;
        let mut child = self
            .command(server, method, &args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let mut stdout = child
            .stdout
            .take()
            .context("cannot read rex stdout")?;
        let mut stderr = child
            .stderr
            .take()
            .context("cannot read rex stderr")?;
        let out_reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });
        let err_reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None => {
                    let now = Instant::now();
                    if now >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        // A descendant may still hold the pipes open; detach the
                        // readers instead of waiting past the deadline.
                        drop(out_reader);
                        drop(err_reader);
                        bail!("{method} timed out after {:.3}s", timeout.as_secs_f64());
                    }
                    let left = deadline.saturating_duration_since(now);
                    std::thread::sleep(Duration::from_millis(10).min(left));
                }
            }
        };
        let stdout = out_reader.join().unwrap_or_default();
        let stderr = err_reader.join().unwrap_or_default();
        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr);
            bail!("{method} failed ({status}): {}", stderr.trim());
        }
        serde_json::from_slice(&stdout)
            .with_context(|| format!("{method} returned an unexpected response"))
    }
}

/// The first existing candidate, or bare `rex` so the error names it.
fn locate_rex(
    explicit: Option<PathBuf>,
    bin_dir: Option<PathBuf>,
    path: Vec<PathBuf>,
    installed: Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(explicit) = explicit.filter(|explicit| !explicit.as_os_str().is_empty()) {
        return explicit;
    }
    bin_dir
        .into_iter()
        .chain(path)
        .map(|dir| dir.join("rex"))
        .chain(installed)
        .find(|candidate| exists(candidate))
        .unwrap_or_else(|| PathBuf::from("rex"))
}

impl RexApi for RexCli {
    fn list_sessions(&self, server: Option<&str>) -> Result<Vec<Session>> {
        let list: SessionList =
            self.call(server, "session.list", &serde_json::Map::new())?;
        Ok(list.sessions)
    }

    fn list_hosts(&self, server: Option<&str>) -> Result<Vec<Host>> {
        let list: HostList = self.call(server, "hosts.list", &serde_json::Map::new())?;
        Ok(list.hosts)
    }

    fn create_session(
        &self,
        server: Option<&str>,
        request: &CreateSession,
    ) -> Result<CreatedSession> {
        self.call(server, "session.create", request)
    }

    fn destroy_session(&self, server: Option<&str>, session_id: &str) -> Result<()> {
        // `rex api call` attaches to the top-level `session_id` before the
        // request, which authorizes this connection for exactly that ID.
        let _: serde::de::IgnoredAny =
            self.call(server, "session.destroy", &SessionTarget { session_id })?;
        Ok(())
    }
}

impl ClientApi for RexCli {
    fn inspect_client(
        &self,
        server: Option<&str>,
        client_id: &str,
        timeout: Duration,
    ) -> Result<ClientRecord> {
        let inspect: ClientInspect =
            self.call_with_timeout(server, "client.inspect", &ClientTarget { client_id }, timeout)?;
        inspect
            .client
            .with_context(|| format!("client {client_id} was not found on the local Rex server"))
    }

    fn list_clients(&self, server: Option<&str>, timeout: Duration) -> Result<Vec<ClientRecord>> {
        let list: ClientList = self.call_with_timeout(
            server,
            "client.list",
            &serde_json::Map::new(),
            timeout,
        )?;
        Ok(list.clients)
    }

    fn perform_client(
        &self,
        server: Option<&str>,
        request: &ClientPerform,
        timeout: Duration,
    ) -> Result<()> {
        let _: serde::de::IgnoredAny =
            self.call_with_timeout(server, "client.perform", request, timeout)?;
        Ok(())
    }
}

impl SessionReader for RexCli {
    fn session_view(&self, server: Option<&str>, session_id: &str) -> Result<SessionView> {
        self.call(server, "session.view", &SessionTarget { session_id })
    }

    fn terminal_pwd(
        &self,
        server: Option<&str>,
        session_id: &str,
        block_id: &str,
    ) -> Result<TerminalPwd> {
        self.call(
            server,
            "com.superlogical.terminal.pwd",
            &BlockTarget {
                session_id,
                block_id,
            },
        )
    }

    fn terminal_process(
        &self,
        server: Option<&str>,
        session_id: &str,
        block_id: &str,
    ) -> Result<TerminalProcess> {
        self.call(
            server,
            "com.superlogical.terminal.process",
            &BlockTarget {
                session_id,
                block_id,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn create_session_serializes_to_the_api_shape() {
        let request = CreateSession {
            label: "dotfiles".into(),
            initial_windows: vec![InitialWindow {
                layout: Layout {
                    block: Block {
                        flavor: "com.superlogical.terminal.shell",
                        options: TerminalOptions {
                            cwd: "/tmp".into(),
                            initial_input: None,
                            shell: None,
                        },
                        host: None,
                    },
                },
            }],
        };

        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({
                "label": "dotfiles",
                "initial_windows": [{
                    "layout": {"block": {
                        "flavor": "com.superlogical.terminal.shell",
                        "options": {"cwd": "/tmp"}
                    }}
                }]
            })
        );
    }

    #[test]
    fn create_session_serializes_a_block_host_when_set() {
        let request = CreateSession {
            label: "remote".into(),
            initial_windows: vec![InitialWindow {
                layout: Layout {
                    block: Block {
                        flavor: "com.superlogical.terminal.shell",
                        options: TerminalOptions {
                            cwd: "~/work".into(),
                            initial_input: None,
                            shell: None,
                        },
                        host: Some("host:abc".into()),
                    },
                },
            }],
        };

        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({
                "label": "remote",
                "initial_windows": [{
                    "layout": {"block": {
                        "flavor": "com.superlogical.terminal.shell",
                        "options": {"cwd": "~/work"},
                        "host": "host:abc"
                    }}
                }]
            })
        );
    }

    #[test]
    fn terminal_options_serialize_the_shell_only_when_set() {
        let with_shell = TerminalOptions {
            cwd: "/tmp".into(),
            initial_input: None,
            shell: Some("/opt/homebrew/bin/fish".into()),
        };
        let without_shell = TerminalOptions {
            cwd: "/tmp".into(),
            initial_input: None,
            shell: None,
        };

        assert_eq!(
            serde_json::to_value(&with_shell).unwrap(),
            json!({"cwd": "/tmp", "shell": "/opt/homebrew/bin/fish"})
        );
        assert_eq!(
            serde_json::to_value(&without_shell).unwrap(),
            json!({"cwd": "/tmp"})
        );
    }

    #[test]
    fn locates_rex_in_priority_order() {
        let all = |_: &Path| true;
        let none = |_: &Path| false;
        let only = |wanted: &'static str| move |path: &Path| path == Path::new(wanted);
        let locate = |explicit: Option<&str>, exists: &dyn Fn(&Path) -> bool| {
            locate_rex(
                explicit.map(PathBuf::from),
                Some("/bin-dir".into()),
                vec!["/a".into(), "/b".into()],
                Some("/installed/rex".into()),
                exists,
            )
        };

        assert_eq!(
            locate(Some("/explicit/rex"), &none),
            Path::new("/explicit/rex")
        );
        assert_eq!(locate(Some(""), &all), Path::new("/bin-dir/rex"));
        assert_eq!(locate(None, &all), Path::new("/bin-dir/rex"));
        assert_eq!(locate(None, &only("/b/rex")), Path::new("/b/rex"));
        assert_eq!(
            locate(None, &only("/installed/rex")),
            Path::new("/installed/rex")
        );
        assert_eq!(locate(None, &none), Path::new("rex"));
    }

    #[test]
    fn call_argv_keeps_no_server_and_inserts_dash_s_when_set() {
        let cli = RexCli {
            program: PathBuf::from("rex"),
        };
        let argv = |server: Option<&str>| -> Vec<String> {
            cli.command(server, "session.list", "{}")
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };

        assert_eq!(
            argv(None),
            ["api", "call", "session.list", "{}"]
                .map(str::to_owned)
                .to_vec()
        );
        assert_eq!(
            argv(Some("THD MacBook Pro")),
            [
                "-S",
                "THD MacBook Pro",
                "api",
                "call",
                "session.list",
                "{}"
            ]
            .map(str::to_owned)
            .to_vec()
        );
    }

    #[test]
    fn session_list_tolerates_missing_labels() {
        let list: SessionList =
            serde_json::from_value(json!({"sessions": [{"session_id": "session:1"}]})).unwrap();
        assert_eq!(list.sessions[0].label, "");
    }

    #[test]
    fn call_with_timeout_kills_a_slow_rex_process() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("rex");
        std::fs::write(&program, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = RexCli { program };
        let started = Instant::now();
        let error = cli.call_with_timeout::<_, serde_json::Value>(None, "client.list", &serde_json::Map::new(), Duration::from_millis(100)).unwrap_err();
        assert!(error.to_string().contains("client.list timed out after 0.100s"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
    }

    #[test]
    fn client_replies_tolerate_missing_optional_fields() {
        let inspect: ClientInspect =
            serde_json::from_value(json!({"client": {"client_id": "c1"}})).unwrap();
        let client = inspect.client.unwrap();
        assert_eq!(client.client_id, "c1");
        assert_eq!(client.info, ClientInfo::default());
        assert_eq!(client.connection_state, "");

        let list: ClientList =
            serde_json::from_value(json!({"clients": [{"client_id": "c2"}]})).unwrap();
        assert_eq!(list.clients[0].client_id, "c2");
        assert_eq!(list.clients[0].info.label, "");
        let empty: ClientList = serde_json::from_value(json!({})).unwrap();
        assert!(empty.clients.is_empty());
    }

    #[test]
    fn client_perform_serializes_the_session_select_shape() {
        let with_window = ClientPerform {
            client_id: "client:1".into(),
            action: "session.select".into(),
            args: ClientSelectArgs {
                session_id: "session:remote".into(),
                window_id: Some("window:9".into()),
            },
            timeout_ms: 10_000,
        };
        assert_eq!(
            serde_json::to_value(&with_window).unwrap(),
            json!({
                "client_id": "client:1",
                "action": "session.select",
                "args": {"session_id": "session:remote", "window_id": "window:9"},
                "timeout_ms": 10000
            })
        );
        let without_window = ClientPerform {
            client_id: "client:1".into(),
            action: "session.select".into(),
            args: ClientSelectArgs {
                session_id: "session:remote".into(),
                window_id: None,
            },
            timeout_ms: 400,
        };
        assert_eq!(
            serde_json::to_value(&without_window).unwrap(),
            json!({
                "client_id": "client:1",
                "action": "session.select",
                "args": {"session_id": "session:remote"},
                "timeout_ms": 400
            })
        );
    }
}
