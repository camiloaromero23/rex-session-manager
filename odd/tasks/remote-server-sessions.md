# Remote server sessions

Let the session manager create and operate on sessions hosted by another Rex
server, while keeping local sessions as the default.

## Specs

S1: "i prefer creating the session in the remote host. rex can do it"

S2: "Both" — "Support a manager-wide --server default plus a per-preset \"server\" override for exceptions."

S3: "Go to Session could not be completed. session “session:01a2a962-45aa-7fb6-854e-8bab58bb4db2” was not found on this server" and "I want to have a timeout of 10 seconds for the action"

S4: "All configured Rex hosts" — "Active, Close, Save, Mark and marks menus aggregate sessions from the local server and every host in `rex hosts`. Each row is labeled with its host; selecting, killing, saving, or marking routes to that session's server. Unreachable hosts are skipped (or reported), not fatal."

## Tasks

T1 (S1-S2) Add server target to the Rex client layer, CLI `--server`, preset top-level `server` override, save/mark persistence, and tests — route: gentle-ai-worker — commit: none (uncommitted workspace)
T2 (S1-S2) Add bridge `setup`/`init` server option and README updates, then verify — route: gentle-ai-worker — commit: none (uncommitted workspace)
T3 (S1-S3) Select remote-server sessions through the target server's matching app client (`client.perform session.select`) with a 10-second timeout/retry; keep local selection queued; update bridge jump/jump-mark/active and tests — route: gentle-ai-worker — commit: pending
T4 (S1-S4) Aggregate sessions from the local/base server and every configured Rex host for Active/Close/Save/Mark pickers; label rows by host; carry server in menu session IDs and route kill/save/mark/select to the chosen server; skip unreachable hosts; persist server in harpoon marks and jump marks via their server; update bridge, docs, and tests — route: gentle-ai-worker — commit: e663af0
T5 (S1-S4) Add direct Lua Rex API fast path for remote session selection (`rex.server(label)`/`client.perform`) with binary select fallback for slow/missing connections; docs and tests — route: parent inline — commit: pending

## Log

L1: user: "i prefer creating the session in the remote host. rex can do it"
L2: user selected: "3. Both" — "Support a manager-wide --server default plus a per-preset \"server\" override for exceptions."
L3: 2026-12-24 — cargo test: 53 unit + 98 CLI passed; cargo clippy --all-targets -- -D warnings: exit 0. Native review review-d21f43e2e8793923 correction R1-001/R3-001 fixed (remote `--server` saves treat blocks as remote; remote tabs keep tilde cwd literal); approved and acknowledged. Release installed at /opt/homebrew/Cellar/rex-session-manager/0.2.0/bin/rex-session-manager (sha256 3ec79ad19d56264c0884e5801dd48d0ddb0bb81c15a1df6be09cd05acf66e16e). Live probe: preset `server: "THD MacBook Pro"` created session only on remote server (remote host_id 3d377542-df7e-437c-82d5-23428264e0a9), local session list unchanged; `--server` kill removed it; probe cleaned up.
L4: user: "It worked partially but got this error\n\nGo to Session could not be completed. session “session:01a2a962-45aa-7fb6-854e-8bab58bb4db2” was not found on this server\n\nIt could happen because the connection to the server is a bit slow so I want to have a timeout of 10 seconds for the action"
L5: user: "Now I want this to work in both kill and active sessions pickers. Also with the `harpoon-like` menus" — selected: "All configured Rex hosts" — "Active, Close, Save, Mark and marks menus aggregate sessions from the local server and every host in `rex hosts`. Each row is labeled with its host; selecting, killing, saving, or marking routes to that session's server. Unreachable hosts are skipped (or reported), not fatal."
L6: user: "Is there a way to make the harpoon navigation faster? It sometimes can be slow" — direct Lua API selection fast path added when remote server is connected; binary select remains fallback for missing/slow connection with 10s polling.
