//! What differs between Linux and Windows outside of memory access: one instance at a time,
//! starting the launcher in `run` mode, and (Windows) autostart and running without a console.

use std::ffi::OsString;
use std::io;
use std::time::{Duration, Instant};

/// Held while this process shows the presence; a second watcher steps aside.
pub struct InstanceLock {
    #[cfg(target_os = "linux")]
    _socket: std::os::unix::net::UnixListener,
    #[cfg(windows)]
    _mutex: windows_sys::Win32::Foundation::HANDLE,
}

impl InstanceLock {
    #[cfg(target_os = "linux")]
    pub fn acquire() -> Option<InstanceLock> {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixListener};
        // an abstract socket: gone with the process, no file to clean up
        let name = format!("larp-rpc-{}", unsafe { libc::getuid() });
        let addr = SocketAddr::from_abstract_name(name.as_bytes()).ok()?;
        UnixListener::bind_addr(&addr)
            .ok()
            .map(|s| InstanceLock { _socket: s })
    }

    #[cfg(windows)]
    pub fn acquire() -> Option<InstanceLock> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name: Vec<u16> = "Local\\larp-rpc\0".encode_utf16().collect();
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if h.is_null() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(InstanceLock { _mutex: h })
    }
}

/// The launcher started by `larp-rpc run`.
pub struct Launch {
    pub started: u64,
    exit: Option<i32>,
    #[cfg(target_os = "linux")]
    pid: i32,
    #[cfg(windows)]
    child: std::process::Child,
}

#[cfg(target_os = "linux")]
mod sig {
    use std::sync::atomic::{AtomicI32, Ordering};
    pub static PENDING: AtomicI32 = AtomicI32::new(0);
    extern "C" fn on_signal(sig: libc::c_int) {
        PENDING.store(sig, Ordering::SeqCst);
    }
    pub fn install() {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            let handler: extern "C" fn(libc::c_int) = on_signal;
            unsafe { libc::signal(s, handler as libc::sighandler_t) };
        }
    }
    pub fn take() -> i32 {
        PENDING.swap(0, Ordering::SeqCst)
    }
}

impl Launch {
    /// Starts `cmd`. On Linux this process becomes a child subreaper first, so the processes Wine
    /// detaches stay its descendants and their memory stays readable without a capability.
    pub fn spawn(cmd: &[OsString]) -> io::Result<Launch> {
        let started = crate::log::now();
        #[cfg(target_os = "linux")]
        {
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
            let child = std::process::Command::new(&cmd[0])
                .args(&cmd[1..])
                .spawn()?;
            sig::install();
            Ok(Launch {
                started,
                exit: None,
                pid: child.id() as i32,
            })
        }
        #[cfg(windows)]
        {
            let child = std::process::Command::new(&cmd[0])
                .args(&cmd[1..])
                .spawn()?;
            Ok(Launch {
                started,
                exit: None,
                child,
            })
        }
    }

    /// The launcher's exit code once it has ended. On Linux this also reaps the orphans handed to
    /// this process and passes on SIGINT, SIGTERM and SIGHUP.
    pub fn poll(&mut self) -> Option<i32> {
        #[cfg(target_os = "linux")]
        {
            let s = sig::take();
            if s != 0 && self.exit.is_none() {
                unsafe { libc::kill(self.pid, s) };
            }
            loop {
                let mut status = 0;
                let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
                if pid <= 0 {
                    break;
                }
                if pid == self.pid {
                    self.exit = Some(if libc::WIFEXITED(status) {
                        libc::WEXITSTATUS(status)
                    } else {
                        128 + libc::WTERMSIG(status)
                    });
                }
            }
        }
        #[cfg(windows)]
        if self.exit.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit = Some(status.code().unwrap_or(1));
            }
        }
        self.exit
    }

    /// Sleeps `d`, waking early to pass on signals.
    pub fn nap(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
            #[cfg(target_os = "linux")]
            if sig::PENDING.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                self.poll();
            }
        }
    }
}

/// Runs `cmd` to its end without watching (another instance shows the presence).
pub fn run_plain(cmd: &[OsString]) -> io::Result<i32> {
    let status = std::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .status()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(s) = status.signal() {
            return Ok(128 + s);
        }
    }
    Ok(status.code().unwrap_or(1))
}

/// Starts this program again without a console window and with the same arguments, minus
/// `--background`.
#[cfg(windows)]
pub fn relaunch_in_background(args: &[OsString]) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    Command::new(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(drop)
}

/// Adds or removes larp-rpc in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
#[cfg(windows)]
pub fn autostart(on: bool) -> io::Result<String> {
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide("larp-rpc");
    if on {
        let exe = std::env::current_exe()?;
        let cmd = format!("\"{}\" --background", exe.display());
        let data = wide(&cmd);
        let err = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Ok(format!("larp-rpc starts with Windows: {cmd}"))
    } else {
        let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        if err != 0 && err != 2 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Ok("larp-rpc no longer starts with Windows".to_string())
    }
}
