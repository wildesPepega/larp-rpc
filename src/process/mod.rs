//! Finding the larp process and reading its memory. Everything here is read-only: nothing is ever
//! written to the game, no code is injected and no debugger is attached.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "linux")]
pub mod reader;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("larp-rpc supports Linux and Windows");

/// A readable range of the process's address space.
#[derive(Debug, Clone)]
pub struct Region {
    pub start: u64,
    pub end: u64,
    /// `rwx`-style, for the debug channel's output.
    pub perms: String,
    /// The mapped file, if any.
    pub path: String,
    /// Could hold the start of a mapped image (Linux: file offset 0; Windows: allocation base).
    pub image_start: bool,
}

pub trait Memory: Send + Sync {
    /// Reads as many bytes as are mapped from `addr` on, at most `buf.len()`.
    fn read_some(&self, addr: u64, buf: &mut [u8]) -> io::Result<usize>;

    /// The readable regions, in address order.
    fn regions(&self) -> io::Result<Vec<Region>>;

    /// Fills all of `buf` or fails.
    fn read(&self, addr: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let at = addr.wrapping_add(done as u64);
            match self.read_some(at, &mut buf[done..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("nothing readable at {at:#x}"),
                    ))
                }
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// A process that runs larp.exe.
pub struct Candidate {
    pub pid: u32,
    /// Start time, Unix seconds.
    pub started: u64,
    /// The process image itself is larp.exe (not a launcher that has it on its command line).
    pub likely: bool,
    /// Its memory, or why it cannot be read.
    pub mem: Result<Arc<dyn Memory>, io::Error>,
    /// larp's data folder as the process sees it (`LARP_DATA_DIR` or next to the package).
    pub data_dir: Option<PathBuf>,
}

/// The candidates, `likely` ones first; with `ancestor`, only its descendants (Linux).
pub fn find(ancestor: Option<u32>) -> Vec<Candidate> {
    let mut found = find_candidates(ancestor);
    found.sort_by_key(|c| !c.likely);
    found
}
