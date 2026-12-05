use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

pub fn default_socket() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData\\Local")))
        .unwrap_or_default();
    local.join("AgentIsland\\island.sock")
}

/// Claude Code runs hooks from Git Bash, which provides `sh`; outside it, cmd runs the status line. A
/// `SHELL` set by some other tool with no `sh` on PATH falls through to cmd.
pub fn shells(line: &str) -> Vec<Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/C").raw_arg(line).creation_flags(CREATE_NO_WINDOW);
    if std::env::var_os("MSYSTEM").is_none() && std::env::var_os("SHELL").is_none() {
        return vec![cmd];
    }
    let mut sh = Command::new("sh");
    sh.arg("-c").arg(line).creation_flags(CREATE_NO_WINDOW);
    vec![sh, cmd]
}

/// Every process's parent and name, from one snapshot.
fn processes() -> HashMap<u32, (u32, String)> {
    let mut out = HashMap::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while ok {
        let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(&name).to_string();
        out.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
        ok = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snap) };
    out
}

/// When a process started, in FILETIME ticks; `None` when it can't be opened.
fn started(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe { GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
    unsafe { CloseHandle(h) };
    ok.then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// Our ancestors, nearest first. Windows consoles have no tty. A parent id outlives its process and can be
/// reused by a newer, unrelated one, so the walk stops at a parent that started after its child, and at
/// the first repeat.
pub fn process_chain() -> (Vec<Value>, Option<String>) {
    let table = processes();
    let mut pids = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut pid = std::process::id();
    let mut child_started = started(pid);
    for _ in 0..32 {
        let Some((ppid, comm)) = table.get(&pid) else { break };
        if !seen.insert(pid) {
            break;
        }
        pids.push(json!({"pid": pid, "comm": comm}));
        if *ppid == 0 {
            break;
        }
        let parent_started = started(*ppid);
        if let (Some(parent), Some(child)) = (parent_started, child_started) {
            if parent > child {
                break;
            }
        }
        pid = *ppid;
        child_started = parent_started;
    }
    (pids, None)
}
