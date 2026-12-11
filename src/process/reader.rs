//! Linux: a small reading helper that holds `CAP_SYS_PTRACE`, so the main program does not need
//! the capability and can update itself freely (replacing a file drops its capability).
//!
//! The helper is a copy of this program at [`READER_PATH`], owned by root, started as
//! `larp-rpc-reader --reader`. It answers requests on stdin/stdout and only for processes of the
//! user who started it that run larp.exe and are not set-id or otherwise protected (see
//! [`super::is_users_game`]). The protocol is fixed (version 1), so a newer main program works
//! with an older helper.
//!
//! Request: `u8 op, u32 pid, u64 addr, u32 len`. Reply: `u32 errno (0 = ok), u32 len, bytes`.

use super::{parse_maps, Memory, Region};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

pub const READER_PATH: &str = "/usr/local/libexec/larp-rpc/larp-rpc-reader";
pub const READER_FLAG: &str = "--reader";
const PROTOCOL: u32 = 1;
const OP_HELLO: u8 = 0;
const OP_READ: u8 = 1;
const OP_MAPS: u8 = 2;
const MAX_READ: u32 = 64 << 20;

/// Serves requests until the input ends. `allow` decides which pids may be read.
pub fn serve(input: impl Read, output: impl Write, allow: impl Fn(u32) -> bool) -> io::Result<()> {
    let (mut input, mut output) = (input, io::BufWriter::new(output));
    let mut open: HashMap<u32, File> = HashMap::new();
    loop {
        let mut req = [0u8; 17];
        match input.read_exact(&mut req) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            r => r?,
        }
        let op = req[0];
        let pid = u32::from_le_bytes(req[1..5].try_into().unwrap());
        let addr = u64::from_le_bytes(req[5..13].try_into().unwrap());
        let len = u32::from_le_bytes(req[13..17].try_into().unwrap()).min(MAX_READ);
        let reply: Result<Vec<u8>, i32> = match op {
            OP_HELLO => Ok(PROTOCOL.to_le_bytes().to_vec()),
            OP_READ | OP_MAPS if !allow(pid) => Err(libc::EPERM),
            OP_READ => {
                let file = match open.get(&pid) {
                    Some(f) => Ok(f),
                    None => File::open(format!("/proc/{pid}/mem"))
                        .map(|f| &*open.entry(pid).or_insert(f))
                        .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO)),
                };
                file.and_then(|f| {
                    let mut buf = vec![0; len as usize];
                    match f.read_at(&mut buf, addr) {
                        Ok(n) => {
                            buf.truncate(n);
                            Ok(buf)
                        }
                        Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(Vec::new()),
                        Err(e) => Err(e.raw_os_error().unwrap_or(libc::EIO)),
                    }
                })
            }
            OP_MAPS => std::fs::read(format!("/proc/{pid}/maps"))
                .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO)),
            _ => Err(libc::EINVAL),
        };
        let (code, data) = match reply {
            Ok(d) => (0i32, d),
            Err(e) => (e, Vec::new()),
        };
        output.write_all(&code.to_le_bytes())?;
        output.write_all(&(data.len() as u32).to_le_bytes())?;
        output.write_all(&data)?;
        output.flush()?;
    }
}

/// The main program's side: one helper process, shared by every reader of the game.
pub struct Client {
    io: Mutex<(Box<dyn Write + Send>, Box<dyn Read + Send>)>,
    child: Mutex<Option<Child>>,
}

impl Client {
    /// Starts the installed helper, if it is there and speaks our protocol.
    pub fn spawn() -> io::Result<Arc<Client>> {
        if !Path::new(READER_PATH).is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no reading helper installed",
            ));
        }
        let mut child = Command::new(READER_PATH)
            .arg(READER_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin: ChildStdin = child.stdin.take().unwrap();
        let stdout: ChildStdout = child.stdout.take().unwrap();
        let c = Arc::new(Client::over(Box::new(stdin), Box::new(stdout), Some(child)));
        let hello = c.call(OP_HELLO, 0, 0, 0)?;
        if hello != PROTOCOL.to_le_bytes() {
            return Err(io::Error::other(
                "the reading helper speaks another protocol",
            ));
        }
        Ok(c)
    }

    fn over(w: Box<dyn Write + Send>, r: Box<dyn Read + Send>, child: Option<Child>) -> Client {
        Client {
            io: Mutex::new((w, r)),
            child: Mutex::new(child),
        }
    }

    fn call(&self, op: u8, pid: u32, addr: u64, len: u32) -> io::Result<Vec<u8>> {
        let mut io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        let mut req = [0u8; 17];
        req[0] = op;
        req[1..5].copy_from_slice(&pid.to_le_bytes());
        req[5..13].copy_from_slice(&addr.to_le_bytes());
        req[13..17].copy_from_slice(&len.to_le_bytes());
        io.0.write_all(&req)?;
        io.0.flush()?;
        let mut head = [0u8; 8];
        io.1.read_exact(&mut head)?;
        let code = i32::from_le_bytes(head[..4].try_into().unwrap());
        let n = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
        let mut data = vec![0; n];
        io.1.read_exact(&mut data)?;
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(data)
    }

    /// False once the helper process has ended.
    pub fn alive(&self) -> bool {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    /// Memory of `pid` through the helper, if it may read it (it checks that itself).
    pub fn open(self: &Arc<Client>, pid: u32) -> io::Result<Arc<dyn Memory>> {
        self.call(OP_MAPS, pid, 0, 0)?;
        Ok(Arc::new(ReaderMem {
            client: self.clone(),
            pid,
        }))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

struct ReaderMem {
    client: Arc<Client>,
    pid: u32,
}

impl Memory for ReaderMem {
    fn read_some(&self, addr: u64, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(MAX_READ as usize) as u32;
        let data = self.client.call(OP_READ, self.pid, addr, len)?;
        buf[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }

    fn regions(&self) -> io::Result<Vec<Region>> {
        let maps = self.client.call(OP_MAPS, self.pid, 0, 0)?;
        Ok(parse_maps(&String::from_utf8_lossy(&maps)))
    }
}

/// Whether the helper is installed with the capability (without starting it).
pub fn installed() -> bool {
    let Ok(path) = std::ffi::CString::new(READER_PATH) else {
        return false;
    };
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"security.capability".as_ptr(),
            std::ptr::null_mut(),
            0,
        )
    };
    n > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn protocol_round_trip() {
        let me = std::process::id();
        let (a, b) = UnixStream::pair().unwrap();
        let (a2, b2) = (a.try_clone().unwrap(), b.try_clone().unwrap());
        let server = std::thread::spawn(move || serve(b, b2, move |pid| pid == me));
        let client = Arc::new(Client::over(Box::new(a), Box::new(a2), None));
        assert_eq!(
            client.call(OP_HELLO, 0, 0, 0).unwrap(),
            PROTOCOL.to_le_bytes()
        );

        let marker = b"reader marker 51c2".to_vec();
        let mem = client.open(me).unwrap();
        let mut buf = vec![0; marker.len()];
        mem.read(marker.as_ptr() as u64, &mut buf).unwrap();
        assert_eq!(buf, marker);
        assert!(mem
            .regions()
            .unwrap()
            .iter()
            .any(|r| r.start <= marker.as_ptr() as u64 && (marker.as_ptr() as u64) < r.end));
        // unmapped memory reads as nothing, not as an error
        assert_eq!(mem.read_some(0x10, &mut buf).unwrap(), 0);
        // another pid is refused by the helper
        let refused = client.open(1).err().unwrap();
        assert_eq!(refused.raw_os_error(), Some(libc::EPERM));
        drop((mem, client));
        server.join().unwrap().unwrap();
    }
}
