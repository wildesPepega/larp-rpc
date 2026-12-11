//! Windows: `OpenProcess` + `ReadProcessMemory`. A process of the same user may read larp.exe
//! without administrator rights or a debugger.

use super::{Candidate, Memory, Region};
use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY,
};
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

const STILL_ACTIVE: u32 = 259;
/// The top of the user address space on x64.
const USER_TOP: u64 = 0x7FFF_FFFF_0000;

struct Handle(HANDLE);

// A process handle may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Handle {
    fn open(pid: u32, access: u32) -> io::Result<Handle> {
        let h = unsafe { OpenProcess(access, 0, pid) };
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(h))
        }
    }
}

struct Proc(Handle);

impl Memory for Proc {
    fn read_some(&self, addr: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0usize;
        let ok = unsafe {
            ReadProcessMemory(
                self.0 .0,
                addr as usize as *const c_void,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut n,
            )
        };
        // ERROR_PARTIAL_COPY still reports how much was read; nothing at all reads as 0
        if ok == 0 && n == 0 {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(299) {
                Ok(0)
            } else {
                Err(e)
            };
        }
        Ok(n)
    }

    fn regions(&self) -> io::Result<Vec<Region>> {
        let mut out = Vec::new();
        let mut addr = 0u64;
        while addr < USER_TOP {
            let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
            let got = unsafe {
                VirtualQueryEx(
                    self.0 .0,
                    addr as usize as *const c_void,
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if got == 0 || mbi.RegionSize == 0 {
                break;
            }
            let start = mbi.BaseAddress as usize as u64;
            let end = start + mbi.RegionSize as u64;
            if mbi.State == MEM_COMMIT {
                if let Some(perms) = perms(mbi.Protect) {
                    let image_start = mbi.AllocationBase == mbi.BaseAddress;
                    let path = if image_start && (mbi.Type == MEM_IMAGE || mbi.Type == MEM_MAPPED) {
                        self.mapped_file(start)
                    } else {
                        String::new()
                    };
                    out.push(Region {
                        start,
                        end,
                        perms: perms.to_string(),
                        path,
                        image_start,
                    });
                }
            }
            addr = end;
        }
        Ok(out)
    }
}

impl Proc {
    fn mapped_file(&self, addr: u64) -> String {
        let mut buf = [0u16; 1024];
        let n = unsafe {
            K32GetMappedFileNameW(
                self.0 .0,
                addr as usize as *const c_void,
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        };
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn perms(protect: u32) -> Option<&'static str> {
    if protect & PAGE_GUARD != 0 {
        return None;
    }
    Some(match protect & 0xFF {
        PAGE_READONLY => "r--",
        PAGE_READWRITE | PAGE_WRITECOPY => "rw-",
        PAGE_EXECUTE_READ => "r-x",
        PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY => "rwx",
        _ => return None,
    })
}

pub fn find_candidates(_ancestor: Option<u32>) -> Vec<Candidate> {
    let mut out = Vec::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let snap = Handle(snap);
    let mut e: PROCESSENTRY32W = unsafe { zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    while ok {
        let len = e
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(e.szExeFile.len());
        let name = String::from_utf16_lossy(&e.szExeFile[..len]);
        if name.eq_ignore_ascii_case("larp.exe") {
            let pid = e.th32ProcessID;
            let info = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok();
            let started = info
                .as_ref()
                .and_then(creation_time)
                .unwrap_or_else(crate::log::now);
            let data_dir = info.as_ref().and_then(image_path).and_then(|exe| {
                // the package's launcher sets LARP_DATA_DIR to <package>\data, larp.exe is in bin\
                let package = exe.parent()?.parent()?.to_path_buf();
                Some(package.join("data")).filter(|d| d.is_dir())
            });
            let mem = Handle::open(pid, PROCESS_VM_READ | PROCESS_QUERY_INFORMATION)
                .map(|h| Arc::new(Proc(h)) as Arc<dyn Memory>);
            out.push(Candidate {
                pid,
                started,
                likely: true,
                mem,
                data_dir,
            });
        }
        ok = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    out
}

/// Whether the process `pid` that started at `started` still runs.
pub fn alive(pid: u32, started: u64) -> bool {
    let Ok(h) = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(h.0, &mut code) } == 0 || code != STILL_ACTIVE {
        return false;
    }
    creation_time(&h) == Some(started)
}

/// This process's own memory (for the tests).
#[cfg(test)]
pub fn open_self() -> io::Result<Arc<dyn Memory>> {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let pid = unsafe { GetCurrentProcessId() };
    Ok(Arc::new(Proc(Handle::open(
        pid,
        PROCESS_VM_READ | PROCESS_QUERY_INFORMATION,
    )?)))
}

/// Windows needs nothing special to read a process of the same user.
pub fn access_problem() -> Option<String> {
    None
}

fn creation_time(h: &Handle) -> Option<u64> {
    let mut t: [FILETIME; 4] = unsafe { zeroed() };
    let [c, e, k, u] = &mut t;
    if unsafe { GetProcessTimes(h.0, c, e, k, u) } == 0 {
        return None;
    }
    let ticks = (u64::from(t[0].dwHighDateTime) << 32) | u64::from(t[0].dwLowDateTime);
    // 100 ns ticks since 1601-01-01
    (ticks / 10_000_000).checked_sub(11_644_473_600)
}

fn image_path(h: &Handle) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) }
        == 0
    {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}
