//! E2E: the real island-hook binary → local socket → headless core.
use island_core::server::{Config, Core};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn fixture(name: &str) -> Value {
    let p = format!("{}/../../fixtures/claude/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

struct Harness {
    core: Core,
    sock: PathBuf,
    snapshots: Arc<Mutex<Vec<Value>>>,
}

fn start(name: &str) -> Harness {
    let dir = std::env::temp_dir().join(format!("isl-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("s.sock");
    let snapshots = Arc::new(Mutex::new(vec![]));
    let sink = snapshots.clone();
    let core = Core::start(
        Config { support_dir: dir.join("support"), home: dir.join("home"), socket: Some(sock.clone()), hook_source: None },
        Box::new(move |json: String| sink.lock().unwrap().push(serde_json::from_str(&json).unwrap())),
    )
    .unwrap();
    Harness { core, sock, snapshots }
}

impl Harness {
    /// Run the hook binary like Claude Code would; returns (stdout, elapsed).
    fn hook(&self, fixture_name: &str, payload_patch: Value) -> (String, Duration) {
        self.hook_env(fixture_name, payload_patch, &[])
    }

    fn hook_env(&self, fixture_name: &str, payload_patch: Value, extra_env: &[(&str, &str)]) -> (String, Duration) {
        let f = fixture(fixture_name);
        let mut payload = f["payload"].clone();
        for (k, v) in payload_patch.as_object().unwrap() {
            payload[k] = v.clone();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_island-hook"));
        cmd.arg("claude").env_clear().env("ISLAND_SOCKET", &self.sock);
        keep_system_env(&mut cmd);
        for (k, v) in f["env"].as_object().unwrap() {
            cmd.env(k, v.as_str().unwrap());
        }
        // The captured agent is long gone; stand in with a live process (this test runner).
        cmd.env("CLAUDE_PID", std::process::id().to_string());
        cmd.envs(extra_env.iter().copied());
        let t = Instant::now();
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "hook must always exit 0");
        (String::from_utf8(out.stdout).unwrap(), t.elapsed())
    }

    fn last(&self) -> Value {
        self.snapshots.lock().unwrap().last().cloned().unwrap_or(Value::Null)
    }
}

#[test]
fn new_session_reaches_the_island_well_under_a_second() {
    let h = start("latency");
    let (out, elapsed) = h.hook("SessionStart", serde_json::json!({}));
    assert_eq!(out, "", "non-blocking events print nothing");
    assert!(elapsed < Duration::from_millis(1000), "took {elapsed:?}");
    let snap = h.last();
    assert_eq!(snap["sessions"][0]["project"], "proj");
    assert_eq!(snap["sessions"][0]["state"], "idle");
    assert_eq!(snap["sessions"][0]["pid"], std::process::id());
}

#[test]
fn the_islands_own_headless_runs_never_become_sessions() {
    let h = start("internal");
    h.hook_env("SessionStart", serde_json::json!({"session_id": "writer"}), &[("AGENT_ISLAND_INTERNAL", "1")]);
    h.hook("SessionStart", serde_json::json!({}));
    let ids: Vec<Value> = h.last()["sessions"].as_array().unwrap().iter().map(|s| s["id"].clone()).collect();
    assert_eq!(ids.len(), 1);
    assert_ne!(ids[0], "writer");
}

#[test]
fn cursors_agent_never_becomes_a_session() {
    let h = start("cursor");
    h.hook("SessionStart", serde_json::json!({"session_id": "cur", "cursor_version": "2026.10.01", "hook_event_name": "sessionStart"}));
    h.hook("SessionStart", serde_json::json!({}));
    let ids: Vec<Value> = h.last()["sessions"].as_array().unwrap().iter().map(|s| s["id"].clone()).collect();
    assert_eq!(ids.len(), 1);
    assert_ne!(ids[0], "cur");
}

#[test]
fn ephemeral_codex_runs_never_become_sessions() {
    let h = start("ephemeral");
    let f = fixture("SessionStart");
    let mut payload = f["payload"].clone();
    payload["session_id"] = "eph".into();
    payload["transcript_path"] = Value::Null;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_island-hook"));
    cmd.arg("codex").env_clear().env("ISLAND_SOCKET", &h.sock).stdin(Stdio::piped()).stdout(Stdio::piped());
    keep_system_env(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    child.wait().unwrap();
    h.hook("SessionStart", serde_json::json!({}));
    let ids: Vec<Value> = h.last()["sessions"].as_array().unwrap().iter().map(|s| s["id"].clone()).collect();
    assert_eq!(ids.len(), 1);
    assert_ne!(ids[0], "eph");
}

#[test]
fn hook_captures_terminal_identity_from_its_environment() {
    let h = start("identity");
    h.hook("UserPromptSubmit", serde_json::json!({}));
    let t = &h.last()["sessions"][0]["terminal"];
    assert_eq!(t["tmuxPane"], "%0");
    assert!(t["pids"].as_array().unwrap().len() >= 2, "process chain captured: {t}");
}

#[test]
fn hook_fails_open_when_the_island_is_not_running() {
    let h = start("failopen");
    let sock = h.sock.clone();
    drop(h);
    let mut child = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("claude")
        .env("ISLAND_SOCKET", sock)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(fixture("PermissionRequest-Bash")["payload"].to_string().as_bytes()).unwrap();
    let t = Instant::now();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    // Must not wait for the island's 2 s reply timeout. (Spawning from the cargo test process adds
    // ~150 ms of exec overhead before main(); the hook itself takes <1 ms, measured in production at 3.4 ms median.)
    assert!(t.elapsed() < Duration::from_millis(1000), "took {:?}", t.elapsed());
}

#[test]
fn status_subcommand_returns_the_live_snapshot() {
    let h = start("status");
    h.hook("SessionStart", serde_json::json!({}));
    let out = Command::new(env!("CARGO_BIN_EXE_island-hook")).arg("status").env("ISLAND_SOCKET", &h.sock).output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["sessions"][0]["project"], "proj");
}

/// A status line that echoes its input, then a marker, in the shell the hook will pick.
#[cfg(unix)]
const ECHO_STATUS_LINE: &str = "cat; echo ' <- original'";
#[cfg(windows)]
const ECHO_STATUS_LINE: &str = "findstr \"^\" & echo  -- original";

/// A process that stays alive for about thirty seconds.
fn sleeper() -> std::process::Child {
    #[cfg(unix)]
    let child = Command::new("sleep").arg("30").spawn();
    #[cfg(windows)]
    let child = Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn();
    child.unwrap()
}

/// A live process whose exit we may not watch: launchd on macOS (kevent says EPERM), System on Windows.
#[cfg(unix)]
const UNWATCHABLE_PID: &str = "1";
#[cfg(windows)]
const UNWATCHABLE_PID: &str = "4";

#[test]
fn statusline_passthrough_prints_the_original_output_and_feeds_usage() {
    let h = start("statusline");
    let mut child = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .args(["statusline", "--", ECHO_STATUS_LINE])
        .env_remove("MSYSTEM")
        .env_remove("SHELL")
        .env("ISLAND_SOCKET", &h.sock)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let resets = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 3600;
    let input = format!(r#"{{"rate_limits":{{"five_hour":{{"used_percentage":12,"resets_at":{resets}}}}}}}"#);
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let printed = String::from_utf8(out.stdout).unwrap();
    if cfg!(windows) {
        // findstr may or may not end an unterminated last line, so line breaks don't count here.
        assert_eq!(printed.replace(['\r', '\n'], ""), format!("{input} -- original"));
    } else {
        assert_eq!(printed.trim_end(), format!("{input} <- original"));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.last()["usage"]["claude"]["windows"][0]["usedPercent"], 12.0);
}

#[test]
fn a_dead_agent_process_ends_its_session() {
    let h = start("pidexit");
    let mut sleeper = sleeper();
    let pid = sleeper.id().to_string();
    // Same fixture, but pretend the agent is our sleeper process.
    let f = fixture("UserPromptSubmit");
    let mut child = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("claude")
        .env("ISLAND_SOCKET", &h.sock)
        .env("CLAUDE_PID", &pid)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(f["payload"].to_string().as_bytes()).unwrap();
    child.wait().unwrap();
    assert_eq!(h.last()["sessions"][0]["state"], "working");
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    let t = Instant::now();
    while h.last()["sessions"][0]["state"] != "error" && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(h.last()["sessions"][0]["state"], "error", "killed mid-turn");
    let _ = &h.core;
}

#[test]
fn an_unwatchable_but_live_pid_is_not_treated_as_exited() {
    let h = start("eperm");
    let f = fixture("UserPromptSubmit");
    let mut child = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("claude")
        .env("ISLAND_SOCKET", &h.sock)
        .env("CLAUDE_PID", UNWATCHABLE_PID)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(f["payload"].to_string().as_bytes()).unwrap();
    child.wait().unwrap();
    assert_eq!(h.last()["sessions"][0]["state"], "working");
}


/// Start the hook like Claude would, without waiting for it.
fn spawn_hook(h: &Harness, fixture_name: &str) -> std::process::Child {
    let f = fixture(fixture_name);
    let mut child = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("claude")
        .env("ISLAND_SOCKET", &h.sock)
        .env("CLAUDE_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(f["payload"].to_string().as_bytes()).unwrap();
    child
}

fn wait_for(h: &Harness, pred: impl Fn(&Value) -> bool) -> Value {
    let t = Instant::now();
    loop {
        let s = h.last();
        if pred(&s) || t.elapsed() > Duration::from_secs(3) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn approval_waits_for_the_island_and_prints_claudes_decision() {
    let h = start("approve");
    let child = spawn_hook(&h, "PermissionRequest-Bash");
    let snap = wait_for(&h, |s| s["attention"] == 1);
    let card = &snap["sessions"][0]["pending"][0];
    assert_eq!(card["held"], true);
    std::thread::sleep(Duration::from_millis(100));
    h.core.send(&serde_json::json!({"type":"answer","id":card["id"],"decision":"allow"}));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["decision"]["behavior"], "allow");
    assert_eq!(wait_for(&h, |s| s["attention"] == 0)["attention"], 0);
}

#[test]
fn answering_in_the_terminal_releases_the_hook_with_no_decision() {
    let h = start("terminal-answer");
    let child = spawn_hook(&h, "PermissionRequest-Bash");
    wait_for(&h, |s| s["attention"] == 1);
    h.hook("PostToolUse-Bash", serde_json::json!({}));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty(), "no decision: the terminal already answered");
    assert_eq!(h.last()["attention"], 0);
}

#[test]
fn a_killed_hook_withdraws_the_card() {
    let h = start("killed");
    let mut child = spawn_hook(&h, "PermissionRequest-Bash");
    wait_for(&h, |s| s["attention"] == 1);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(wait_for(&h, |s| s["attention"] == 0)["attention"], 0);
}

#[test]
fn while_paused_approvals_fall_through_to_the_agent_immediately() {
    let h = start("paused");
    h.core.send(&serde_json::json!({"type":"pause","paused":true}));
    let t = Instant::now();
    let out = spawn_hook(&h, "PermissionRequest-Bash").wait_with_output().unwrap();
    assert!(out.stdout.is_empty());
    assert!(t.elapsed() < Duration::from_millis(1000));
}

// ---- Codex: a fake app-server daemon (WebSocket over UDS) to exercise attach → request → answer.

struct FakeDaemon {
    to_client: std::sync::mpsc::Sender<Value>,
    from_client: std::sync::mpsc::Receiver<Value>,
}

fn ws_read(s: &mut island_ipc::Stream) -> Option<Value> {
    use std::io::Read;
    let mut h = [0u8; 2];
    s.read_exact(&mut h).ok()?;
    let mut len = (h[1] & 0x7f) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        s.read_exact(&mut b).ok()?;
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        s.read_exact(&mut b).ok()?;
        len = u64::from_be_bytes(b) as usize;
    }
    let mut mask = [0u8; 4];
    s.read_exact(&mut mask).ok()?;
    let mut p = vec![0u8; len];
    s.read_exact(&mut p).ok()?;
    p.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    serde_json::from_slice(&p).ok()
}

fn ws_write(s: &mut island_ipc::Stream, v: &Value) {
    let p = v.to_string().into_bytes();
    let mut f = vec![0x81];
    if p.len() < 126 {
        f.push(p.len() as u8);
    } else {
        f.push(126);
        f.extend_from_slice(&(p.len() as u16).to_be_bytes());
    }
    f.extend_from_slice(&p);
    s.write_all(&f).unwrap();
}

/// Windows needs `SystemRoot` to start Winsock, even in a cleared environment.
fn keep_system_env(cmd: &mut Command) {
    if cfg!(windows) {
        for k in ["SystemRoot", "SystemDrive"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
    }
}

/// A short absolute folder for socket paths: `/tmp` on macOS, the temp folder (with a drive) on Windows.
fn short_tmp(name: &str) -> std::path::PathBuf {
    if cfg!(windows) { std::env::temp_dir().join(name) } else { std::path::PathBuf::from("/tmp").join(name) }
}

fn fake_daemon(codex_home: &std::path::Path) -> FakeDaemon {
    use std::io::{BufRead, BufReader};
    let dir = codex_home.join("app-server-control");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = island_ipc::Listener::bind(dir.join("app-server-control.sock")).unwrap();
    let (to_client, rx) = std::sync::mpsc::channel::<Value>();
    let (tx, from_client) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        loop {
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            if l == "\r\n" { break; }
        }
        s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
        let mut w = s.try_clone().unwrap();
        std::thread::spawn(move || {
            for v in rx { ws_write(&mut w, &v); }
        });
        let mut rs = r.into_inner();
        while let Some(v) = ws_read(&mut rs) {
            if tx.send(v).is_err() { break; }
        }
    });
    FakeDaemon { to_client, from_client }
}

impl FakeDaemon {
    fn expect(&self, method: &str) -> Value {
        loop {
            let v = self.from_client.recv_timeout(Duration::from_secs(3)).expect(method);
            if v["method"] == method { return v; }
        }
    }
}

fn codex_fixture(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{}/../../fixtures/codex/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
}

fn codex_hook(h: &Harness, home: &std::path::Path, name: &str) -> String {
    codex_hook_payload(h, home, &codex_fixture(name)["payload"])
}

fn codex_hook_payload(h: &Harness, home: &std::path::Path, payload: &Value) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("codex")
        .current_dir(h.sock.parent().unwrap())
        .env("ISLAND_SOCKET", &h.sock)
        .env("CODEX_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn codex_titles_follow_the_session_index_without_another_hook() {
    use serde_json::json;
    let h = start("codex-titles");
    let home = h.sock.parent().unwrap().join("launch-directory/custom-codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let index = home.join("session_index.jsonl");
    let mut payload = codex_fixture("SessionStart")["payload"].clone();
    payload["transcript_path"] = json!(home.join("sessions/2026/11/17/rollout.jsonl"));
    codex_hook_payload(&h, std::path::Path::new("custom-codex-home"), &payload);
    let snapshot = h.last();
    let session = &snapshot["sessions"][0];
    let id = session["id"].as_str().unwrap();
    let lookup = |revision: &Value| h.core.call(&json!({
        "op": "codexTitles", "codexHome": session["codexHome"], "ids": [id], "revision": revision
    }))["ok"].clone();
    assert_eq!(session["codexHome"], home.to_str().unwrap());
    let missing = lookup(&Value::Null);
    assert_eq!(missing["titles"], json!({}), "the index may not exist yet");

    let mut file = std::fs::File::create(&index).unwrap();
    writeln!(file, "{}", json!({"id": id, "thread_name": "Original chat title"})).unwrap();
    let original = lookup(&missing["revision"]);
    assert_eq!(original["titles"], json!({ (id): "Original chat title" }));
    assert_eq!(lookup(&original["revision"]), Value::Null, "an unchanged lookup has no payload");
    writeln!(file, "{}", json!({"id": "other", "thread_name": "Unrelated chat"})).unwrap();
    writeln!(file, "{}", json!({"id": id, "thread_name": "Updated chat title"})).unwrap();
    writeln!(file, "{{").unwrap();
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(lookup(&original["revision"]), Value::Null, "an unreadable index should be retried");
        file.set_permissions(std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let renamed = lookup(&original["revision"]);
    assert_eq!(renamed["titles"], json!({ (id): "Updated chat title" }));
    writeln!(file, "{}", json!({"id": id, "thread_name": "  "})).unwrap();
    assert_eq!(lookup(&renamed["revision"])["titles"], json!({}), "an empty name falls back in the panel");
}

#[test]
fn codex_session_attaches_to_its_daemon_and_answers_inline() {
    let h = start("codex-inline");
    let home = short_tmp(&format!("isl-cx-{}", std::process::id())); // short: UDS paths are limited to 104 bytes
    let _ = std::fs::remove_dir_all(&home);
    let d = fake_daemon(&home);

    codex_hook(&h, &home, "SessionStart");
    let init = d.expect("initialize");
    assert_eq!(init["params"]["capabilities"]["experimentalApi"], true);
    d.to_client.send(serde_json::json!({"id": init["id"], "result": {"userAgent": "fake"}})).unwrap();
    d.expect("initialized");
    let resume = d.expect("thread/resume");
    assert_eq!(resume["params"]["threadId"], "01a12fc4-413a-7d30-8744-8d3dc1664395");
    d.to_client.send(serde_json::json!({"id": resume["id"], "result": {"thread": {}}})).unwrap();
    assert_eq!(wait_for(&h, |s| s["sessions"][0]["inline"] == true)["sessions"][0]["inline"], true);

    // The hook never blocks Codex, and adds no card for an attached session.
    assert_eq!(codex_hook(&h, &home, "PermissionRequest-Bash"), "");
    d.to_client.send(codex_fixture("appserver-commandApproval")).unwrap();
    let snap = wait_for(&h, |s| s["attention"] == 1);
    let card = &snap["sessions"][0]["pending"][0];
    assert_eq!(card["detail"], "touch codex-approve.txt");
    h.core.send(&serde_json::json!({"type":"answer","id":card["id"],"decision":"allowSession"}));
    let reply = loop {
        let v = d.from_client.recv_timeout(Duration::from_secs(3)).unwrap();
        if v.get("result").is_some() { break v; }
    };
    assert_eq!(reply, serde_json::json!({"id": 0, "result": {"decision": "acceptForSession"}}));

    // Rate limits arrive as notifications. Shift the recorded reset times into the future, or
    // the core (correctly) drops them as expired and this test ages out.
    let mut limits = codex_fixture("appserver-rateLimits");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    limits["params"]["rateLimits"]["primary"]["resetsAt"] = (now + 3600).into();
    limits["params"]["rateLimits"]["secondary"]["resetsAt"] = (now + 5 * 86400).into();
    d.to_client.send(limits).unwrap();
    let snap = wait_for(&h, |s| !s["usage"]["codex"].is_null());
    assert_eq!(snap["usage"]["codex"]["windows"][1]["label"], "wk");
}

#[test]
fn codex_without_a_daemon_waits_until_released_to_its_own_prompt() {
    let h = start("codex-hold");
    let home = short_tmp(&format!("isl-cx-none-{}", std::process::id()));
    codex_hook(&h, &home, "SessionStart");
    let f = codex_fixture("PermissionRequest-Bash");
    let mut c = Command::new(env!("CARGO_BIN_EXE_island-hook"))
        .arg("codex").env("ISLAND_SOCKET", &h.sock).env("CODEX_HOME", &home)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(f["payload"].to_string().as_bytes()).unwrap();
    let card = wait_for(&h, |s| s["attention"] == 1)["sessions"][0]["pending"][0].clone();
    assert_eq!((card["held"].clone(), card["releasable"].clone()), (Value::Bool(true), Value::Bool(true)));
    h.core.send(&serde_json::json!({"type":"release","id":card["id"]}));
    let out = c.wait_with_output().unwrap();
    assert!(out.stdout.is_empty(), "released with no decision");
    assert_eq!(h.last()["sessions"][0]["pending"][0]["held"], false);
}
