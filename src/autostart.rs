//! Starting with the desktop session: an XDG autostart entry on Linux, the `Run` registry key on
//! Windows. Either starts this executable, at the path it has now.

use std::io;

#[cfg(target_os = "linux")]
fn entry() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| crate::config::home().map(|h| h.join(".config")))?;
    Some(base.join("autostart").join("larp-rpc.desktop"))
}

#[cfg(target_os = "linux")]
pub fn enabled() -> bool {
    entry().is_some_and(|p| p.is_file())
}

#[cfg(target_os = "linux")]
pub fn set(on: bool) -> io::Result<String> {
    let path = entry().ok_or_else(|| io::Error::other("no home folder"))?;
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok("larp-rpc no longer starts on login".into()),
        };
    }
    let exe = std::env::current_exe()?;
    // desktop entry quoting: inside "...", escape \ " ` $
    let mut quoted = String::from("\"");
    for c in exe.to_string_lossy().chars() {
        if matches!(c, '\\' | '"' | '`' | '$') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=larp-rpc\n\
         Comment=Discord Rich Presence for GTA VI under larp\nExec={quoted}\n\
         Terminal=false\nX-GNOME-Autostart-enabled=true\nX-KDE-autostart-after=panel\n"
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, text)?;
    Ok(format!("larp-rpc starts on login ({})", path.display()))
}

#[cfg(windows)]
mod reg {
    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    pub const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const NAME: &str = "larp-rpc";
}

#[cfg(windows)]
pub fn enabled() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let (key, name) = (reg::wide(reg::KEY), reg::wide(reg::NAME));
    let mut len = 0u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut len,
        )
    };
    err == 0
}

#[cfg(windows)]
pub fn set(on: bool) -> io::Result<String> {
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    };
    let (key, name) = (reg::wide(reg::KEY), reg::wide(reg::NAME));
    if on {
        let cmd = format!("\"{}\"", std::env::current_exe()?.display());
        let data = reg::wide(&cmd);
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
        Ok("larp-rpc no longer starts with Windows".into())
    }
}
