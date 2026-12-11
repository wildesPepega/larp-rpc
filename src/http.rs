//! HTTPS GET for the updater, without a TLS library of our own: WinHTTP on Windows (part of
//! every Windows, uses the system's certificates and proxy), curl or wget on Linux.

use std::io;

fn user_agent() -> String {
    format!("larp-rpc/{}", env!("CARGO_PKG_VERSION"))
}

#[cfg(target_os = "linux")]
pub fn get(url: &str) -> io::Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    let ua = user_agent();
    let tries: [(&str, Vec<&str>); 2] = [
        (
            "curl",
            vec![
                "-fsSL",
                "--retry",
                "2",
                "--connect-timeout",
                "20",
                "--max-time",
                "300",
                "-H",
                "Accept: application/vnd.github+json",
                "-A",
                &ua,
                url,
            ],
        ),
        ("wget", vec!["-q", "-T", "60", "-U", &ua, "-O", "-", url]),
    ];
    let mut last = io::Error::new(
        io::ErrorKind::NotFound,
        "neither curl nor wget is installed",
    );
    for (tool, args) in tries {
        match Command::new(tool)
            .args(&args)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(out) if out.status.success() => return Ok(out.stdout),
            Ok(out) => {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(io::Error::other(format!("{tool}: {} {msg}", out.status)));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(windows)]
pub fn get(url: &str) -> io::Result<Vec<u8>> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;

    struct H(*mut c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let fail = |what: &str| io::Error::other(format!("{what}: {}", io::Error::last_os_error()));

    // https only; plain http only to this machine (for testing the updater)
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url
        .strip_prefix("http://")
        .filter(|r| r.starts_with("127.0.0.1") || r.starts_with("localhost"))
    {
        (false, r)
    } else {
        return Err(io::Error::other(format!("not an https URL: {url}")));
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = if path.is_empty() { "/" } else { path };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>().map_err(|_| io::Error::other("bad port"))?,
        ),
        None => (authority, if secure { 443 } else { 80 }),
    };

    let ua = wide(&user_agent());
    unsafe {
        // the system's proxy settings (Windows 8.1 and later), else WinHTTP's own
        let mut session = H(WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ));
        if session.0.is_null() {
            session = H(WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                null(),
                null(),
                0,
            ));
        }
        if session.0.is_null() {
            return Err(fail("WinHttpOpen"));
        }
        let conn = H(WinHttpConnect(session.0, wide(host).as_ptr(), port, 0));
        if conn.0.is_null() {
            return Err(fail("WinHttpConnect"));
        }
        let verb = wide("GET");
        let req = H(WinHttpOpenRequest(
            conn.0,
            verb.as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        ));
        if req.0.is_null() {
            return Err(fail("WinHttpOpenRequest"));
        }
        let headers = wide("Accept: application/vnd.github+json");
        if WinHttpSendRequest(req.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0) == 0 {
            return Err(fail("WinHttpSendRequest"));
        }
        if WinHttpReceiveResponse(req.0, null_mut()) == 0 {
            return Err(fail("WinHttpReceiveResponse"));
        }
        let mut code = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut size,
            null_mut(),
        );
        let mut body = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(fail("WinHttpQueryDataAvailable"));
            }
            if avail == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + avail as usize, 0);
            let mut got = 0u32;
            if WinHttpReadData(req.0, body[start..].as_mut_ptr().cast(), avail, &mut got) == 0 {
                return Err(fail("WinHttpReadData"));
            }
            body.truncate(start + got as usize);
        }
        if !(200..300).contains(&code) {
            return Err(io::Error::other(format!("HTTP {code} for {url}")));
        }
        Ok(body)
    }
}
