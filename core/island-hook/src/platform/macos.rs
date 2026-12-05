use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;

pub fn default_socket() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/AgentIsland/island.sock")
}

/// The commands that may run the user's original status line, in order of preference.
pub fn shells(line: &str) -> Vec<Command> {
    let mut c = Command::new("sh");
    c.arg("-c").arg(line);
    vec![c]
}

unsafe extern "C" {
    fn devname(dev: libc::dev_t, kind: libc::mode_t) -> *const libc::c_char;
}

struct Proc {
    ppid: i32,
    comm: String,
    tty: Option<String>,
}

fn info(pid: i32) -> Option<Proc> {
    let mut bi: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut bi as *mut _ as *mut libc::c_void, size) };
    if n != size {
        return None;
    }
    let comm = unsafe { std::ffi::CStr::from_ptr(bi.pbi_comm.as_ptr()) }.to_string_lossy().into_owned();
    // NODEV (-1) means no controlling terminal.
    let tty = (bi.e_tdev != u32::MAX && bi.e_tdev != 0)
        .then(|| unsafe { devname(bi.e_tdev as libc::dev_t, libc::S_IFCHR) })
        .filter(|p| !p.is_null())
        .map(|p| unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned());
    Some(Proc { ppid: bi.pbi_ppid as i32, comm, tty })
}

/// Our ancestors (nearest first) and the first controlling tty found on the way up.
pub fn process_chain() -> (Vec<Value>, Option<String>) {
    let mut pids = vec![];
    let mut tty = None;
    let mut pid = std::process::id() as i32;
    for _ in 0..32 {
        let Some(p) = info(pid) else { break };
        pids.push(json!({"pid": pid, "comm": p.comm}));
        if tty.is_none() {
            tty = p.tty;
        }
        if p.ppid <= 1 {
            break;
        }
        pid = p.ppid;
    }
    (pids, tty)
}
