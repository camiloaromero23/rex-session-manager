//! Base and configured Rex hosts, aggregated session listings, and the
//! session references menus carry for remote hosts.

use std::collections::HashSet;

use anyhow::{Result, bail, ensure};

use crate::rex::{RexApi, Session};

/// One Rex server targeted by its `-S` argument and shown in menus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub target: Option<String>,
    pub label: String,
}

impl Server {
    /// The local server when no manager-wide `--server` is set, else the
    /// manager-wide server label.
    pub fn base(server: Option<&str>) -> Self {
        match server {
            None => Self {
                target: None,
                label: "local".to_owned(),
            },
            Some(server) => Self {
                target: Some(server.to_owned()),
                label: server.to_owned(),
            },
        }
    }
}

/// A session from one of the aggregated servers, with the host label it is
/// shown under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub server: Option<String>,
    pub host: String,
    pub session: Session,
}

/// A session reference as carried by menu row ids and CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub server: Option<String>,
    pub session_id: String,
}

impl SessionRef {
    /// Local references keep the raw session ID; references to another host
    /// encode `remote:<hex of label>:<session_id>`.
    pub fn encode(&self) -> String {
        match &self.server {
            None => self.session_id.clone(),
            Some(server) => format!(
                "remote:{}:{}",
                hex_encode(server.as_bytes()),
                self.session_id
            ),
        }
    }

    /// Parses a raw session ID or an encoded remote reference. A malformed
    /// `remote:` reference is an error rather than a raw ID.
    pub fn parse(text: &str) -> Result<Self> {
        let Some(rest) = text.strip_prefix("remote:") else {
            return Ok(Self {
                server: None,
                session_id: text.to_owned(),
            });
        };
        let Some((hex, session_id)) = rest.split_once(':') else {
            bail!("invalid remote session reference: {text}");
        };
        ensure!(
            !session_id.is_empty(),
            "invalid remote session reference: missing session id in {text}"
        );
        ensure!(
            !hex.is_empty() && hex.len() % 2 == 0,
            "invalid remote session reference: invalid host encoding in {text}"
        );
        let mut bytes = Vec::with_capacity(hex.len() / 2);
        for pair in hex.as_bytes().as_chunks::<2>().0 {
            let pair = std::str::from_utf8(&pair[..]).map_err(|_| {
                anyhow::anyhow!("invalid remote session reference: invalid host encoding in {text}")
            })?;
            let byte = u8::from_str_radix(pair, 16).map_err(|_| {
                anyhow::anyhow!("invalid remote session reference: invalid host encoding in {text}")
            })?;
            bytes.push(byte);
        }
        let server = String::from_utf8(bytes).map_err(|_| {
            anyhow::anyhow!("invalid remote session reference: invalid host encoding in {text}")
        })?;
        ensure!(
            !server.is_empty(),
            "invalid remote session reference: empty host in {text}"
        );
        Ok(Self {
            server: Some(server),
            session_id: session_id.to_owned(),
        })
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(*byte >> 4) as usize] as char);
        encoded.push(DIGITS[(*byte & 0x0f) as usize] as char);
    }
    encoded
}

/// The configured hosts of the base server, excluding empty labels and
/// duplicate labels (case-insensitively, including the base label).
pub fn configured_hosts(rex: &impl RexApi, base_server: Option<&str>) -> Vec<Server> {
    let base = Server::base(base_server);
    let Ok(hosts) = rex.list_hosts(base_server) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    seen.insert(base.label.to_lowercase());
    hosts
        .into_iter()
        .filter_map(|host| {
            if host.label.is_empty() || !seen.insert(host.label.to_lowercase()) {
                return None;
            }
            Some(Server {
                target: Some(host.label.clone()),
                label: host.label,
            })
        })
        .collect()
}

/// Lists sessions on the base server, then every configured host in host-list
/// order. Base errors propagate; host discovery or session errors skip that
/// host.
pub fn list_sessions_all(
    rex: &impl RexApi,
    base_server: Option<&str>,
) -> Result<Vec<SessionEntry>> {
    let base = Server::base(base_server);
    let base_sessions = rex.list_sessions(base.target.as_deref())?;
    let mut entries: Vec<SessionEntry> = base_sessions
        .into_iter()
        .map(|session| SessionEntry {
            server: None,
            host: base.label.clone(),
            session,
        })
        .collect();
    for server in configured_hosts(rex, base_server) {
        if let Ok(sessions) = rex.list_sessions(server.target.as_deref()) {
            entries.extend(sessions.into_iter().map(|session| SessionEntry {
                server: server.target.clone(),
                host: server.label.clone(),
                session,
            }));
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap};

    use super::*;
    use crate::rex::{CreateSession, CreatedSession, Host};

    #[derive(Default)]
    struct FakeRex {
        hosts: Vec<Host>,
        hosts_error: bool,
        sessions: BTreeMap<Option<String>, Vec<Session>>,
        failing_sessions: Vec<Option<String>>,
        listed: RefCell<Vec<Option<String>>>,
        host_lists: RefCell<Vec<Option<String>>>,
    }

    impl FakeRex {
        fn host(mut self, label: &str) -> Self {
            self.hosts.push(Host {
                label: label.to_owned(),
            });
            self
        }

        fn session(mut self, server: Option<&str>, id: &str, label: &str) -> Self {
            self.sessions
                .entry(server.map(str::to_owned))
                .or_default()
                .push(Session {
                    session_id: id.to_owned(),
                    label: label.to_owned(),
                });
            self
        }

        fn fail_sessions(mut self, server: Option<&str>) -> Self {
            self.failing_sessions.push(server.map(str::to_owned));
            self
        }

        fn fail_hosts(mut self) -> Self {
            self.hosts_error = true;
            self
        }
    }

    impl RexApi for FakeRex {
        fn list_sessions(&self, server: Option<&str>) -> Result<Vec<Session>> {
            self.listed.borrow_mut().push(server.map(str::to_owned));
            if self.failing_sessions.iter().any(|s| s.as_deref() == server) {
                anyhow::bail!("server unreachable");
            }
            Ok(self.sessions.get(&server.map(str::to_owned)).cloned().unwrap_or_default())
        }

        fn list_hosts(&self, server: Option<&str>) -> Result<Vec<Host>> {
            self.host_lists.borrow_mut().push(server.map(str::to_owned));
            if self.hosts_error {
                anyhow::bail!("cannot list hosts");
            }
            Ok(self.hosts.clone())
        }

        fn create_session(&self, _: Option<&str>, _: &CreateSession) -> Result<CreatedSession> {
            unreachable!("listing never creates sessions")
        }

        fn destroy_session(&self, _: Option<&str>, _: &str) -> Result<()> {
            unreachable!("listing never destroys sessions")
        }
    }

    fn entry(server: Option<&str>, host: &str, id: &str, label: &str) -> SessionEntry {
        SessionEntry {
            server: server.map(str::to_owned),
            host: host.to_owned(),
            session: Session {
                session_id: id.to_owned(),
                label: label.to_owned(),
            },
        }
    }

    #[test]
    fn base_server_is_local_or_the_global_server_label() {
        assert_eq!(
            Server::base(None),
            Server {
                target: None,
                label: "local".into(),
            }
        );
        assert_eq!(
            Server::base(Some("THD Global")),
            Server {
                target: Some("THD Global".into()),
                label: "THD Global".into(),
            }
        );
    }

    #[test]
    fn configured_hosts_skip_empty_and_case_insensitive_duplicate_labels() {
        let rex = FakeRex::default()
            .host("THD MacBook Pro")
            .host("")
            .host("local")
            .host("LOCAL")
            .host("thd macbook pro")
            .host("Other");

        let hosts = configured_hosts(&rex, None);

        assert_eq!(
            hosts,
            [
                Server {
                    target: Some("THD MacBook Pro".into()),
                    label: "THD MacBook Pro".into(),
                },
                Server {
                    target: Some("Other".into()),
                    label: "Other".into(),
                },
            ]
        );
        assert_eq!(*rex.host_lists.borrow(), [None]);

        let global = FakeRex::default()
            .host("thd global")
            .host("Remote");
        let hosts = configured_hosts(&global, Some("THD Global"));
        assert_eq!(
            hosts,
            [Server {
                target: Some("Remote".into()),
                label: "Remote".into(),
            }]
        );
        assert_eq!(
            *global.host_lists.borrow(),
            [Some("THD Global".to_string())]
        );
    }

    #[test]
    fn configured_hosts_skip_host_listing_errors() {
        let rex = FakeRex::default().host("Remote").fail_hosts();
        assert!(configured_hosts(&rex, None).is_empty());
    }

    #[test]
    fn list_sessions_all_preserves_base_then_host_order_and_skips_unreachable_hosts() {
        let rex = FakeRex::default()
            .host("Remote A")
            .host("Remote Down")
            .host("Remote Empty")
            .session(None, "session:l1", "local one")
            .session(None, "session:l2", "local two")
            .session(Some("Remote A"), "session:a1", "a one")
            .session(Some("Remote A"), "session:a2", "a two")
            .fail_sessions(Some("Remote Down"));

        let entries = list_sessions_all(&rex, None).unwrap();

        assert_eq!(
            entries,
            [
                entry(None, "local", "session:l1", "local one"),
                entry(None, "local", "session:l2", "local two"),
                entry(Some("Remote A"), "Remote A", "session:a1", "a one"),
                entry(Some("Remote A"), "Remote A", "session:a2", "a two"),
            ]
        );
        assert_eq!(
            *rex.listed.borrow(),
            [
                None,
                Some("Remote A".to_string()),
                Some("Remote Down".to_string()),
                Some("Remote Empty".to_string()),
            ]
        );
    }

    #[test]
    fn list_sessions_all_propagates_base_errors_without_listing_hosts() {
        let rex = FakeRex::default()
            .host("Remote")
            .session(Some("Remote"), "session:a1", "a one")
            .fail_sessions(None);

        let error = list_sessions_all(&rex, None).unwrap_err();

        assert_eq!(error.to_string(), "server unreachable");
        assert!(rex.host_lists.borrow().is_empty());
        assert!(rex.listed.borrow().len() == 1);
    }

    #[test]
    fn list_sessions_all_keeps_the_base_when_host_discovery_fails() {
        let rex = FakeRex::default()
            .fail_hosts()
            .session(None, "session:l1", "local");

        let entries = list_sessions_all(&rex, None).unwrap();

        assert_eq!(entries, [entry(None, "local", "session:l1", "local")]);
        assert_eq!(*rex.listed.borrow(), [None]);
    }

    #[test]
    fn list_sessions_all_uses_the_global_base_label_and_keeps_base_refs_raw() {
        let rex = FakeRex::default()
            .host("THD Global")
            .host("Remote")
            .session(Some("THD Global"), "session:g1", "global")
            .session(Some("Remote"), "session:r1", "remote");

        let entries = list_sessions_all(&rex, Some("THD Global")).unwrap();

        assert_eq!(
            entries,
            [
                entry(None, "THD Global", "session:g1", "global"),
                entry(Some("Remote"), "Remote", "session:r1", "remote"),
            ]
        );
        assert_eq!(
            *rex.host_lists.borrow(),
            [Some("THD Global".to_string())]
        );
        assert_eq!(
            *rex.listed.borrow(),
            [
                Some("THD Global".to_string()),
                Some("Remote".to_string()),
            ]
        );
    }

    #[test]
    fn session_ref_round_trips_local_and_remote_labels_with_spaces_and_unicode() {
        let local = SessionRef {
            server: None,
            session_id: "session:01a2".into(),
        };
        assert_eq!(local.encode(), "session:01a2");
        assert_eq!(SessionRef::parse("session:01a2").unwrap(), local);

        let remote = SessionRef {
            server: Some("THD MacBook Pro".into()),
            session_id: "session:01a2".into(),
        };
        assert_eq!(
            remote.encode(),
            "remote:544844204d6163426f6f6b2050726f:session:01a2"
        );
        assert_eq!(
            SessionRef::parse(&remote.encode()).unwrap(),
            remote
        );

        let unicode = SessionRef {
            server: Some("Equipo ñandú 🚀".into()),
            session_id: "session:u1".into(),
        };
        assert_eq!(SessionRef::parse(&unicode.encode()).unwrap(), unicode);
    }

    #[test]
    fn session_ref_rejects_malformed_remote_refs() {
        for text in [
            "remote:",
            "remote:544844",
            "remote:5:session:1",
            "remote:zz:session:1",
            "remote:544844:",
            "remote::session:1",
            "remote:ff:session:1",
        ] {
            let error = SessionRef::parse(text).unwrap_err().to_string();
            assert!(error.contains("remote"), "{text}: {error}");
        }
    }
}
