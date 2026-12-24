//! Selecting a session in the invoking app, on the server where it lives.
//!
//! The app's own client lives on the local server, while a session created on
//! a remote Rex server must be selected through that server's connection of
//! the same app client. The local client identifies the app by kind, platform,
//! name, and label; the target server is polled for a matching connected
//! client, then `session.select` is performed with the remaining timeout.

use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};

use crate::rex::{ClientApi, ClientInfo, ClientPerform, ClientSelectArgs};

/// The overall deadline for a client to appear and accept `session.select`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait between polls and retries.
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(200);

struct Timing {
    timeout: Duration,
    poll_interval: Duration,
}

/// Monotonic time plus sleep, injectable so tests do not wait.
trait Clock {
    fn elapsed(&self) -> Duration;
    fn sleep(&mut self, duration: Duration);
}

struct SystemClock {
    start: Instant,
}

impl SystemClock {
    fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Selects `session_id` (optionally focusing `window_id`) on `server`, or the
/// local server when `None`, waiting up to ten seconds for a matching app
/// client and retrying within that deadline.
pub fn select(
    rex: &impl ClientApi,
    server: Option<&str>,
    client_id: &str,
    session_id: &str,
    window_id: Option<&str>,
) -> Result<()> {
    let mut clock = SystemClock::new();
    let timing = Timing {
        timeout: DEFAULT_TIMEOUT,
        poll_interval: DEFAULT_POLL_INTERVAL,
    };
    select_with_clock(
        rex,
        server,
        client_id,
        session_id,
        window_id,
        &timing,
        &mut clock,
    )
}

fn select_with_clock(
    rex: &impl ClientApi,
    server: Option<&str>,
    client_id: &str,
    session_id: &str,
    window_id: Option<&str>,
    timing: &Timing,
    clock: &mut impl Clock,
) -> Result<()> {
    let timeout = timing.timeout;
    let poll_interval = timing.poll_interval;
    ensure!(!client_id.is_empty(), "a non-empty client id is required");
    let local = rex.inspect_client(None, client_id, timeout)?;
    let mut last_error: Option<anyhow::Error> = None;

    loop {
        let elapsed = clock.elapsed();
        if elapsed >= timeout {
            break;
        }
        let left = timeout - elapsed;
        match rex.list_clients(server, left) {
            Ok(clients) => {
                let matching: Vec<_> = clients
                    .iter()
                    .filter(|candidate| {
                        candidate.connection_state == "connected"
                            && matches_client(&local.info, &candidate.info)
                    })
                    .collect();
                for candidate in matching {
                    let elapsed = clock.elapsed();
                    if elapsed >= timeout {
                        break;
                    }
                    let remaining = timeout - elapsed;
                    let timeout_ms = remaining.as_millis().clamp(1, 10_000) as u64;
                    let request = ClientPerform {
                        client_id: candidate.client_id.clone(),
                        action: "session.select".to_owned(),
                        args: ClientSelectArgs {
                            session_id: session_id.to_owned(),
                            window_id: window_id.map(str::to_owned),
                        },
                        timeout_ms,
                    };
                    match rex.perform_client(
                        server,
                        &request,
                        Duration::from_millis(timeout_ms),
                    ) {
                        Ok(()) => return Ok(()),
                        Err(error) => last_error = Some(error),
                    }
                }
            }
            Err(error) => last_error = Some(error),
        }

        let elapsed = clock.elapsed();
        if elapsed >= timeout {
            break;
        }
        let sleep = poll_interval.min(timeout - elapsed);
        if sleep.is_zero() {
            break;
        }
        clock.sleep(sleep);
    }

    let server_name = server.unwrap_or("local");
    let mut message = format!(
        "timed out after {} seconds selecting session {session_id} on server {server_name}",
        timeout.as_secs_f32()
    );
    if let Some(error) = last_error {
        message.push_str(&format!(": {error:#}"));
    }
    bail!(message)
}

/// Whether `candidate` is the same app client as `local`: same kind, platform,
/// and name, and the same label when the local client has one.
fn matches_client(local: &ClientInfo, candidate: &ClientInfo) -> bool {
    candidate.kind == local.kind
        && candidate.platform == local.platform
        && candidate.name == local.name
        && (local.label.is_empty() || candidate.label == local.label)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::VecDeque};

    use super::*;
    use crate::rex::ClientRecord;

    struct FakeRex {
        local: ClientRecord,
        inspect_servers: RefCell<Vec<Option<String>>>,
        inspect_ids: RefCell<Vec<String>>,
        lists: RefCell<VecDeque<Result<Vec<ClientRecord>, String>>>,
        list_servers: RefCell<Vec<Option<String>>>,
        performs: RefCell<VecDeque<Result<(), String>>>,
        perform_calls: RefCell<Vec<(Option<String>, ClientPerform)>>,
    }

    impl FakeRex {
        fn new(local: ClientRecord) -> Self {
            Self {
                local,
                inspect_servers: RefCell::new(Vec::new()),
                inspect_ids: RefCell::new(Vec::new()),
                lists: RefCell::new(VecDeque::from([Ok(Vec::new())])),
                list_servers: RefCell::new(Vec::new()),
                performs: RefCell::new(VecDeque::from([Ok(())])),
                perform_calls: RefCell::new(Vec::new()),
            }
        }

        fn lists(&self, lists: Vec<Result<Vec<ClientRecord>, String>>) {
            *self.lists.borrow_mut() = lists.into();
        }

        fn performs(&self, performs: Vec<Result<(), String>>) {
            *self.performs.borrow_mut() = performs.into();
        }

        fn next_list(&self) -> Result<Vec<ClientRecord>, String> {
            let mut lists = self.lists.borrow_mut();
            if lists.len() > 1 {
                lists.pop_front().unwrap()
            } else {
                lists.front().cloned().expect("at least one list reply")
            }
        }

        fn next_perform(&self) -> Result<(), String> {
            let mut performs = self.performs.borrow_mut();
            if performs.len() > 1 {
                performs.pop_front().unwrap()
            } else {
                performs.front().cloned().expect("at least one perform reply")
            }
        }
    }

    impl ClientApi for FakeRex {
        fn inspect_client(
            &self,
            server: Option<&str>,
            client_id: &str,
            _timeout: Duration,
        ) -> Result<ClientRecord> {
            self.inspect_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            self.inspect_ids.borrow_mut().push(client_id.to_owned());
            Ok(self.local.clone())
        }

        fn list_clients(&self, server: Option<&str>, _timeout: Duration) -> Result<Vec<ClientRecord>> {
            self.list_servers
                .borrow_mut()
                .push(server.map(str::to_owned));
            self.next_list()
                .map_err(|error| anyhow::anyhow!(error))
        }

        fn perform_client(
            &self,
            server: Option<&str>,
            request: &ClientPerform,
            _timeout: Duration,
        ) -> Result<()> {
            self.perform_calls
                .borrow_mut()
                .push((server.map(str::to_owned), request.clone()));
            self.next_perform()
                .map_err(|error| anyhow::anyhow!(error))
        }
    }

    struct FakeClock {
        elapsed: Duration,
        sleeps: Vec<Duration>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                elapsed: Duration::ZERO,
                sleeps: Vec::new(),
            }
        }
    }

    impl Clock for FakeClock {
        fn elapsed(&self) -> Duration {
            self.elapsed
        }

        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
            self.elapsed += duration;
        }
    }

    fn identity(kind: &str, platform: &str, name: &str, label: &str) -> ClientInfo {
        ClientInfo {
            kind: kind.to_owned(),
            platform: platform.to_owned(),
            name: name.to_owned(),
            label: label.to_owned(),
        }
    }

    fn app_info(label: &str) -> ClientInfo {
        identity("app", "macos", "Rex", label)
    }

    fn client(client_id: &str, label: &str, state: &str) -> ClientRecord {
        ClientRecord {
            client_id: client_id.to_owned(),
            info: app_info(label),
            connection_state: state.to_owned(),
        }
    }

    fn local_client(label: &str) -> ClientRecord {
        client("client-local", label, "connected")
    }

    fn run(
        rex: &FakeRex,
        server: Option<&str>,
        session_id: &str,
        window_id: Option<&str>,
        timeout: Duration,
        poll_interval: Duration,
    ) -> (Result<()>, FakeClock) {
        let mut clock = FakeClock::new();
        let timing = Timing {
            timeout,
            poll_interval,
        };
        let result = select_with_clock(
            rex,
            server,
            "client-local",
            session_id,
            window_id,
            &timing,
            &mut clock,
        );
        (result, clock)
    }

    #[test]
    fn matching_requires_kind_platform_name_and_a_non_empty_local_label() {
        let local = app_info("Camilo's MacBook Pro");

        assert!(matches_client(&local, &app_info("Camilo's MacBook Pro")));
        assert!(!matches_client(&local, &app_info("Other Mac")));
        assert!(!matches_client(
            &local,
            &identity("cli", "macos", "Rex", "Camilo's MacBook Pro")
        ));
        assert!(!matches_client(
            &local,
            &identity("app", "linux", "Rex", "Camilo's MacBook Pro")
        ));
        assert!(!matches_client(
            &local,
            &identity("app", "macos", "Other", "Camilo's MacBook Pro")
        ));

        let unlabelled = app_info("");
        assert!(matches_client(&unlabelled, &app_info("anything")));
    }

    #[test]
    fn selects_through_the_matching_connected_client_on_the_target_server() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        rex.lists(vec![Ok(vec![
            client("client-wrong", "Other Mac", "connected"),
            client("client-down", "Camilo's MacBook Pro", "disconnected"),
            client("client-remote", "Camilo's MacBook Pro", "connected"),
        ])]);
        rex.performs(vec![Ok(())]);

        let (result, clock) = run(
            &rex,
            Some("THD MacBook Pro"),
            "session:remote",
            Some("window:9"),
            Duration::from_secs(10),
            Duration::from_millis(200),
        );

        result.unwrap();
        assert_eq!(*rex.inspect_servers.borrow(), [None]);
        assert_eq!(*rex.inspect_ids.borrow(), ["client-local"]);
        assert_eq!(
            *rex.list_servers.borrow(),
            [Some("THD MacBook Pro".to_owned())]
        );
        let calls = rex.perform_calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.as_deref(), Some("THD MacBook Pro"));
        assert_eq!(
            calls[0].1,
            ClientPerform {
                client_id: "client-remote".into(),
                action: "session.select".into(),
                args: ClientSelectArgs {
                    session_id: "session:remote".into(),
                    window_id: Some("window:9".into()),
                },
                timeout_ms: 10_000,
            }
        );
        assert!(clock.sleeps.is_empty());
    }

    #[test]
    fn attempts_each_matching_candidate_in_order_until_one_succeeds() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        rex.lists(vec![Ok(vec![
            client("client-first", "Camilo's MacBook Pro", "connected"),
            client("client-second", "Camilo's MacBook Pro", "connected"),
        ])]);
        rex.performs(vec![Err("first connection slow".into()), Ok(())]);

        let (result, clock) = run(
            &rex,
            Some("THD MacBook Pro"),
            "session:remote",
            None,
            Duration::from_secs(10),
            Duration::from_millis(200),
        );

        result.unwrap();
        let calls = rex.perform_calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1.client_id, "client-first");
        assert_eq!(calls[1].1.client_id, "client-second");
        assert_eq!(calls[0].1.timeout_ms, 10_000);
        assert_eq!(calls[1].1.timeout_ms, 10_000);
        assert!(calls[0].1.args.window_id.is_none());
        assert!(clock.sleeps.is_empty());
    }

    #[test]
    fn polls_for_the_client_and_retries_a_failed_perform_within_the_deadline() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        let matching = vec![client(
            "client-remote",
            "Camilo's MacBook Pro",
            "connected",
        )];
        rex.lists(vec![Ok(Vec::new()), Ok(matching.clone()), Ok(matching)]);
        rex.performs(vec![Err("connection slow".into()), Ok(())]);

        let (result, clock) = run(
            &rex,
            Some("THD MacBook Pro"),
            "session:remote",
            None,
            Duration::from_millis(500),
            Duration::from_millis(100),
        );

        result.unwrap();
        assert_eq!(
            clock.sleeps,
            [Duration::from_millis(100), Duration::from_millis(100)]
        );
        assert_eq!(clock.elapsed, Duration::from_millis(200));
        assert_eq!(rex.list_servers.borrow().len(), 3);
        let calls = rex.perform_calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1.client_id, "client-remote");
        assert_eq!(calls[0].1.timeout_ms, 400);
        assert_eq!(calls[1].1.timeout_ms, 300);
    }

    #[test]
    fn times_out_when_no_matching_client_appears() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        rex.lists(vec![Ok(vec![])]);

        let (result, clock) = run(
            &rex,
            Some("THD MacBook Pro"),
            "session:remote",
            None,
            Duration::from_millis(500),
            Duration::from_millis(200),
        );

        let error = result.unwrap_err().to_string();
        assert_eq!(
            error,
            "timed out after 0.5 seconds selecting session session:remote on server THD MacBook Pro"
        );
        assert_eq!(
            clock.sleeps,
            [
                Duration::from_millis(200),
                Duration::from_millis(200),
                Duration::from_millis(100)
            ]
        );
        assert_eq!(clock.elapsed, Duration::from_millis(500));
        assert_eq!(rex.list_servers.borrow().len(), 3);
        assert!(rex.perform_calls.borrow().is_empty());
    }

    #[test]
    fn timeout_names_the_last_perform_error() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        rex.lists(vec![Ok(vec![client(
            "client-remote",
            "Camilo's MacBook Pro",
            "connected",
        )])]);
        rex.performs(vec![Err("connection slow".into())]);

        let (result, clock) = run(
            &rex,
            Some("THD MacBook Pro"),
            "session:remote",
            None,
            Duration::from_millis(300),
            Duration::from_millis(100),
        );

        let error = result.unwrap_err().to_string();
        assert_eq!(
            error,
            "timed out after 0.3 seconds selecting session session:remote on server THD MacBook Pro: connection slow"
        );
        assert_eq!(clock.elapsed, Duration::from_millis(300));
        assert_eq!(rex.perform_calls.borrow().len(), 3);
    }

    #[test]
    fn timeout_names_the_last_list_error() {
        let rex = FakeRex::new(local_client("Camilo's MacBook Pro"));
        rex.lists(vec![Err("server unreachable".into())]);

        let (result, clock) = run(
            &rex,
            None,
            "session:local",
            None,
            Duration::from_millis(100),
            Duration::from_millis(100),
        );

        let error = result.unwrap_err().to_string();
        assert_eq!(
            error,
            "timed out after 0.1 seconds selecting session session:local on server local: server unreachable"
        );
        assert_eq!(clock.elapsed, Duration::from_millis(100));
    }
}
