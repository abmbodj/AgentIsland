//! What the hook does differently on each system: where the island's socket is, how it reads its
//! ancestors, and which shell runs a wrapped status line.
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

pub use imp::{default_socket, process_chain, shells};
