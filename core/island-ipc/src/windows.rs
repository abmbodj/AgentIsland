//! AF_UNIX stream sockets on Winsock, shaped like `std::os::unix::net` so callers don't care which they hold.
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::Networking::WinSock as ws;

const AF_UNIX: u16 = 1;
const PATH_MAX: usize = 108;

#[repr(C)]
struct SockAddrUn {
    family: u16,
    path: [u8; PATH_MAX],
}

struct Socket(ws::SOCKET);

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe { ws::closesocket(self.0) };
    }
}

/// Winsock starts once per process. It fails without `SystemRoot` in the environment, and that error is
/// kept so every later call reports it instead of a confusing "not initialized".
fn startup() -> io::Result<()> {
    static RESULT: OnceLock<i32> = OnceLock::new();
    let code = *RESULT.get_or_init(|| {
        let mut data = unsafe { std::mem::zeroed() };
        unsafe { ws::WSAStartup(0x202, &mut data) }
    });
    if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code)) }
}

fn last_error() -> io::Error {
    io::Error::from_raw_os_error(unsafe { ws::WSAGetLastError() })
}

fn check(result: i32) -> io::Result<()> {
    if result == ws::SOCKET_ERROR { Err(last_error()) } else { Ok(()) }
}

/// A socket that child processes can't inherit (Rust's `Command` spawns with inheritable handles on).
fn socket() -> io::Result<Socket> {
    startup()?;
    let s = unsafe { ws::WSASocketW(AF_UNIX as i32, ws::SOCK_STREAM, 0, std::ptr::null(), 0, ws::WSA_FLAG_NO_HANDLE_INHERIT) };
    if s == ws::INVALID_SOCKET { Err(last_error()) } else { Ok(Socket(s)) }
}

/// Winsock reads `sun_path` as bytes, so a non-ASCII profile folder is swapped for its 8.3 short name.
fn address(path: &Path) -> io::Result<(SockAddrUn, i32)> {
    let path = if path.to_str().is_some_and(str::is_ascii) { path.to_path_buf() } else { short_path(path)? };
    let bytes = path.to_str().filter(|p| p.is_ascii()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no ASCII form"))?.as_bytes();
    if bytes.len() >= PATH_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("socket path is longer than {} bytes", PATH_MAX - 1)));
    }
    let mut addr = SockAddrUn { family: AF_UNIX, path: [0; PATH_MAX] };
    addr.path[..bytes.len()].copy_from_slice(bytes);
    Ok((addr, (2 + bytes.len() + 1) as i32))
}

fn short_path(path: &Path) -> io::Result<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Ok(path.to_path_buf()) };
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut out = vec![0u16; 1024];
    let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(wide.as_ptr(), out.as_mut_ptr(), out.len() as u32) } as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if n >= out.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket folder path is too long"));
    }
    out.truncate(n);
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&out)).join(name))
}

pub struct Listener(Socket);

impl Listener {
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Listener> {
        let s = socket()?;
        let (addr, len) = address(path.as_ref())?;
        check(unsafe { ws::bind(s.0, (&addr as *const SockAddrUn).cast(), len) })?;
        check(unsafe { ws::listen(s.0, 128) })?;
        Ok(Listener(s))
    }

    pub fn accept(&self) -> io::Result<(Stream, ())> {
        let s = unsafe { ws::accept(self.0.0, std::ptr::null_mut(), std::ptr::null_mut()) };
        if s == ws::INVALID_SOCKET {
            return Err(last_error());
        }
        unsafe { SetHandleInformation(s as HANDLE, HANDLE_FLAG_INHERIT, 0) };
        Ok((Stream(Arc::new(Socket(s))), ()))
    }

    pub fn incoming(&self) -> impl Iterator<Item = io::Result<Stream>> + '_ {
        std::iter::repeat_with(|| self.accept().map(|(s, _)| s))
    }
}

/// Clones share one socket, so a reader thread and a writer can hold it at once, as with `UnixStream`.
pub struct Stream(Arc<Socket>);

impl Stream {
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Stream> {
        let s = socket()?;
        let (addr, len) = address(path.as_ref())?;
        check(unsafe { ws::connect(s.0, (&addr as *const SockAddrUn).cast(), len) })?;
        Ok(Stream(Arc::new(s)))
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        Ok(Stream(self.0.clone()))
    }

    fn timeout(&self, option: i32, timeout: Option<Duration>) -> io::Result<()> {
        let ms: u32 = match timeout {
            Some(d) if d.is_zero() => return Err(io::Error::new(io::ErrorKind::InvalidInput, "zero timeout")),
            Some(d) => d.as_millis().clamp(1, u32::MAX as u128) as u32,
            None => 0,
        };
        check(unsafe { ws::setsockopt(self.0.0, ws::SOL_SOCKET, option, (&ms as *const u32).cast(), 4) })
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.timeout(ws::SO_RCVTIMEO, timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.timeout(ws::SO_SNDTIMEO, timeout)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        let how = match how {
            Shutdown::Read => ws::SD_RECEIVE,
            Shutdown::Write => ws::SD_SEND,
            Shutdown::Both => ws::SD_BOTH,
        };
        check(unsafe { ws::shutdown(self.0.0, how) })
    }
}

impl Read for &Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { ws::recv(self.0.0, buf.as_mut_ptr(), buf.len().min(i32::MAX as usize) as i32, 0) };
        if n < 0 { Err(last_error()) } else { Ok(n as usize) }
    }
}

impl Write for &Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = unsafe { ws::send(self.0.0, buf.as_ptr(), buf.len().min(i32::MAX as usize) as i32, 0) };
        if n < 0 { Err(last_error()) } else { Ok(n as usize) }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn a_line_round_trips_and_eof_follows_shutdown() {
        let dir = std::env::temp_dir().join(format!("island-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let _ = std::fs::remove_file(&path);
        let listener = Listener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            (&stream).write_all(line.to_uppercase().as_bytes()).unwrap();
            stream.shutdown(Shutdown::Both).unwrap();
        });
        let client = Stream::connect(&path).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        (&client).write_all(b"hello\n").unwrap();
        let mut reply = String::new();
        (&client).read_to_string(&mut reply).unwrap();
        server.join().unwrap();
        assert_eq!(reply, "HELLO\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connecting_to_a_missing_socket_fails() {
        assert!(Stream::connect(std::env::temp_dir().join("island-ipc-missing.sock")).is_err());
    }
}
