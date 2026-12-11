//! A read-only memory search and dump on request, for finding new things to show.
//!
//! While the game is readable, put `<state>/dbg/request.json` there:
//! `{"search": [{"text": "..."}, {"u32": 123}, {"u64": 456}], "max": 200, "context": 64,
//!   "dump": [[address, length], ...]}`
//! larp-rpc takes it (renames it to `request.json.taken`) and writes `dbg/result.json` and
//! `dbg/dump-<address>.bin`. It never writes to the game.

use crate::process::Memory;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

pub fn pending(dir: &Path) -> bool {
    dir.join("request.json").is_file()
}

pub fn serve(dir: &Path, mem: Arc<dyn Memory>, pid: u32, base: u64) {
    let req_path = dir.join("request.json");
    let Ok(text) = fs::read(&req_path) else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<Value>(&text) else {
        log!("debug: request.json is not valid JSON");
        let _ = fs::rename(&req_path, dir.join("request.json.bad"));
        return;
    };
    let _ = fs::rename(&req_path, dir.join("request.json.taken"));
    let t0 = Instant::now();
    let mut res = json!({
        "t": crate::log::now(), "pid": pid, "base": format!("{base:#x}"), "request": req.clone(),
    });

    let mut dump_errors = Vec::new();
    for item in req["dump"].as_array().into_iter().flatten() {
        let (Some(addr), Some(len)) = (item[0].as_u64(), item[1].as_u64()) else {
            continue;
        };
        let mut buf = vec![0; len.min(256 << 20) as usize];
        let written = mem
            .read(addr, &mut buf)
            .and_then(|()| fs::write(dir.join(format!("dump-{addr:x}.bin")), &buf));
        if let Err(e) = written {
            dump_errors.push(json!([format!("{addr:#x}"), e.to_string()]));
        }
    }
    if !dump_errors.is_empty() {
        res["dump_errors"] = dump_errors.into();
    }

    let needles = needles(&req["search"]);
    if !needles.is_empty() {
        match search(&*mem, base, &needles, &req) {
            Ok(hits) => res["hits"] = hits.into(),
            Err(e) => res["error"] = e.to_string().into(),
        }
    }
    let seconds = t0.elapsed().as_secs_f64();
    res["seconds"] = ((seconds * 10.0).round() / 10.0).into();
    let tmp = dir.join("result.json.tmp");
    let out = serde_json::to_vec_pretty(&res).unwrap_or_default();
    if fs::write(&tmp, out)
        .and_then(|()| fs::rename(&tmp, dir.join("result.json")))
        .is_ok()
    {
        log!("debug: request done in {seconds:.1} s");
    }
}

fn needles(search: &Value) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for it in search.as_array().into_iter().flatten() {
        if let Some(text) = it["text"].as_str() {
            let encs: Vec<&str> = match it["enc"].as_array() {
                Some(a) => a.iter().filter_map(Value::as_str).collect(),
                None => vec!["utf-8", "utf-16-le"],
            };
            for enc in encs {
                let bytes = match enc {
                    "utf-8" => text.as_bytes().to_vec(),
                    "utf-16-le" => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                    _ => continue,
                };
                out.push((format!("{text}|{enc}"), bytes));
            }
        }
        if let Some(n) = it["u32"].as_u64() {
            out.push((format!("u32:{n:#x}"), (n as u32).to_le_bytes().to_vec()));
        }
        if let Some(n) = it["u64"].as_u64() {
            out.push((format!("u64:{n:#x}"), n.to_le_bytes().to_vec()));
        }
    }
    out.retain(|(_, b)| !b.is_empty());
    out
}

fn search(
    mem: &dyn Memory,
    base: u64,
    needles: &[(String, Vec<u8>)],
    req: &Value,
) -> std::io::Result<Vec<Value>> {
    const CHUNK: u64 = 16 << 20;
    let cap = req["max"].as_u64().unwrap_or(200) as usize;
    let ctx = req["context"].as_u64().unwrap_or(64) as usize;
    let longest = needles.iter().map(|(_, b)| b.len()).max().unwrap_or(0);
    let mut hits = Vec::new();
    let mut buf = Vec::new();
    'regions: for r in mem.regions()? {
        let mut pos = r.start;
        while pos < r.end {
            let n = CHUNK.min(r.end - pos) as usize;
            buf.resize(n + longest, 0);
            let Ok(got) = mem.read_some(pos, &mut buf) else {
                break;
            };
            if got == 0 {
                break;
            }
            let data = &buf[..got];
            for (name, nb) in needles {
                let mut from = 0;
                while let Some(i) = find(&data[from..], nb).map(|i| i + from) {
                    if i >= n {
                        break; // in the overlap; the next chunk reports it
                    }
                    let lo = i.saturating_sub(ctx);
                    let hi = (i + nb.len() + ctx).min(data.len());
                    let addr = pos + i as u64;
                    hits.push(json!({
                        "needle": name, "addr": format!("{addr:#x}"),
                        "rva": format!("{:#x}", addr.wrapping_sub(base)),
                        "region": [format!("{:#x}", r.start), format!("{:#x}", r.end), r.perms, r.path],
                        "before": hex(&data[lo..i]), "after": hex(&data[i..hi]),
                    }));
                    if hits.len() >= cap {
                        break 'regions;
                    }
                    from = i + 1;
                }
            }
            pos += n as u64;
        }
    }
    Ok(hits)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_own_memory() {
        let marker = b"larp-rpc debug marker 7f3a".to_vec();
        let mem = crate::process::open_self().unwrap();
        let req = json!({"search": [{"text": "larp-rpc debug marker 7f3a", "enc": ["utf-8"]}], "max": 1000});
        let hits = search(&*mem, 0, &needles(&req["search"]), &req).unwrap();
        let want = format!("{:#x}", marker.as_ptr() as u64);
        assert!(
            hits.iter().any(|h| h["addr"] == want),
            "marker at {want} not among {} hits",
            hits.len()
        );
    }
}
