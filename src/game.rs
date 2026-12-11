//! What larp-rpc reads from the game, and where.
//!
//! Supported build: GTA VI for Xbox Series (930.048.020), `game_scarlett_master.exe` with PE
//! TimeDateStamp 0x6AF783D4 and SizeOfImage 0xB06D000. larp maps it at a varying base (a file
//! `larp-image-<hash>.dll`, preferred base 0x140000000); every address below is an RVA from that
//! base. They were found through the game's own crash-log writer:
//!
//! * MISSION block (writer 0x222a1c0, setter 0x1a3f8a0): current and last mission hash, stage, the
//!   name and state of the streamed cutscene (SRL). A mission hash is `joaat(mission id)`, e.g.
//!   `joaat("int_priso") = 0x97628e9f`, and the SRL name starts with that id. The game keeps the
//!   last mission set after it is passed.
//! * PLAYER block (writer 0x222ae20, updater 0x88b5e0): position, wanted level, health, vehicle.
//! * Game clock (MISC writer 0x2228fd0): hour, minute.
//! * Current protagonist (getter 0xbf0840 -> 0x51ccaf0): the character manager keeps a hash map of
//!   groups (0x1710 bytes: 16 control bytes, 0x80 = empty, then 16 slots of 0x170). Slot +8 is the
//!   ped's pool handle, +0xc the character hash. The slot whose ped is the player's wins.
//! * Text (lookup 0xb85cf0 -> 0x37580d0 -> 0x3758400 -> 0x4ffe10): every text table lives in a
//!   store; a table is a swiss hash map. A mission's title uses the mission hash as its label, so
//!   titles come out in the game's language.

use crate::process::{Memory, Region};
use serde_json::{json, Value};
use std::io;
use std::sync::Arc;

pub const BUILD_STAMP: u32 = 0x6AF7_83D4;
pub const BUILD_SIZE: u32 = 0x0B06_D000;

const MISSION_BLOCK: u64 = 0x745_0D50; // u32 lock, cur, cur_frame, last, stage, ...
const MISSION_LEN: usize = 0x100;
const PLAYER_BLOCK: u64 = 0x744_6530;
const PLAYER_LEN: usize = 0xF0;
const CLOCK: u64 = 0xAB5_CDD0; // u32 hour, u32 minute
const PLAYER_PED: u64 = 0xAB5_6E38; // CPed*
const CHAR_MGR: u64 = 0xA94_B7A8; // +0x148 group count, +0x150 table
const PED_POOL: u64 = 0xABB_6918; // +0 base, +8 u32 stride
const TEXT_STORE: u64 = 0xAB4_4380; // +0x38 base, +0x40 stride, +0x44 count, +0x60 valid bitmap

/// Protagonists by `joaat(name)`. The names are also the Discord asset names.
pub const CHARACTERS: [(u32, &str); 2] = [(0x257E_5BAC, "jason"), (0x2FE5_AF54, "lucia")];

pub fn character_name(hash: u32) -> Option<&'static str> {
    CHARACTERS.iter().find(|(h, _)| *h == hash).map(|(_, n)| *n)
}

/// Jenkins one-at-a-time hash of the lowercased string, as the game hashes names.
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for c in s.to_lowercase().bytes() {
        h = h.wrapping_add(u32::from(c));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

pub enum Locate {
    Found(u64),
    /// A larp title image with another TimeDateStamp.
    OtherBuild(u32),
    Missing,
}

/// Finds the title image: first among mappings named `larp-image-*`, then (if `everywhere`) at the
/// start of every readable region.
pub fn locate(mem: &dyn Memory, everywhere: bool) -> io::Result<Locate> {
    let regions = mem.regions()?;
    let named = |r: &Region| r.path.to_ascii_lowercase().contains("larp-image-");
    let mut other = None;
    for r in regions.iter().filter(|r| r.image_start && named(r)) {
        match pe_header(mem, r.start) {
            Some((BUILD_STAMP, BUILD_SIZE)) => return Ok(Locate::Found(r.start)),
            Some((stamp, _)) => other = Some(stamp),
            None => {}
        }
    }
    if everywhere {
        for r in regions.iter().filter(|r| r.image_start && !named(r)) {
            if pe_header(mem, r.start) == Some((BUILD_STAMP, BUILD_SIZE)) {
                return Ok(Locate::Found(r.start));
            }
        }
    }
    Ok(other.map_or(Locate::Missing, Locate::OtherBuild))
}

/// (TimeDateStamp, SizeOfImage) of a PE image mapped at `addr`.
fn pe_header(mem: &dyn Memory, addr: u64) -> Option<(u32, u32)> {
    let mut h = [0u8; 0x400];
    mem.read(addr, &mut h).ok()?;
    if &h[..2] != b"MZ" {
        return None;
    }
    let pe = le32(&h, 0x3C) as usize;
    if pe + 0x18 + 0x3C > h.len() || &h[pe..pe + 4] != b"PE\0\0" {
        return None;
    }
    Some((le32(&h, pe + 8), le32(&h, pe + 0x18 + 0x38)))
}

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn le64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

fn f32le(b: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

/// A string stored as u16 length + bytes, at most `cap` bytes, cut at the first NUL.
fn counted(b: &[u8], off: usize, cap: usize) -> String {
    let n = (u16::from_le_bytes([b[off], b[off + 1]]) as usize).min(cap);
    let raw = &b[off + 2..off + 2 + n];
    let raw = raw.split(|&c| c == 0).next().unwrap_or_default();
    raw.iter().map(|&c| c as char).collect() // Latin-1
}

/// What one poll reads.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub mission: u32,
    pub last: u32,
    pub stage: u32,
    pub srl: String,
    pub srl_state: String,
    pub pos: [f32; 3],
    pub wanted: u32,
    pub health: f32,
    pub health_max: f32,
    pub vehicle: String,
    /// In-game time (hour, minute).
    pub clock: Option<(u32, u32)>,
    pub character: u32,
}

impl State {
    /// In the menu or a loading screen: nothing placed yet and no mission.
    pub fn in_menu(&self) -> bool {
        self.pos == [0.0; 3] && self.mission == 0
    }

    pub fn clock_text(&self) -> Option<String> {
        self.clock.map(|(h, m)| format!("{h:02}:{m:02}"))
    }

    /// The fields whose change is worth a trace line.
    pub fn key(&self) -> (u32, u32, u32, &str, &str, u32, &str, u32) {
        (
            self.mission,
            self.last,
            self.stage,
            &self.srl,
            &self.srl_state,
            self.wanted,
            &self.vehicle,
            self.character,
        )
    }

    pub fn to_json(&self) -> Value {
        let r = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        json!({
            "mission": self.mission, "last": self.last, "stage": self.stage,
            "srl": self.srl, "srl_state": self.srl_state,
            "pos": [r(self.pos[0]), r(self.pos[1]), r(self.pos[2])],
            "wanted": self.wanted, "health": r(self.health), "health_max": r(self.health_max),
            "vehicle": self.vehicle, "clock": self.clock_text().unwrap_or_default(),
            "char": self.character,
        })
    }
}

/// The game's memory and the base of the title image in it.
#[derive(Clone)]
pub struct Game {
    pub mem: Arc<dyn Memory>,
    pub base: u64,
}

impl Game {
    fn bytes(&self, addr: u64, n: usize) -> io::Result<Vec<u8>> {
        let mut b = vec![0; n];
        self.mem.read(addr, &mut b)?;
        Ok(b)
    }

    fn at(&self, rva: u64) -> u64 {
        self.base.wrapping_add(rva)
    }

    fn u32(&self, addr: u64) -> io::Result<u32> {
        Ok(le32(&self.bytes(addr, 4)?, 0))
    }

    fn ptr(&self, addr: u64) -> io::Result<u64> {
        Ok(le64(&self.bytes(addr, 8)?, 0))
    }

    pub fn state(&self) -> io::Result<State> {
        let m = self.bytes(self.at(MISSION_BLOCK), MISSION_LEN)?;
        let p = self.bytes(self.at(PLAYER_BLOCK), PLAYER_LEN)?;
        let c = self.bytes(self.at(CLOCK), 8)?;
        let (hour, minute) = (le32(&c, 0), le32(&c, 4));
        Ok(State {
            mission: le32(&m, 0x04),
            last: le32(&m, 0x0C),
            stage: le32(&m, 0x10),
            srl: counted(&m, 0x20, 0x7F),
            srl_state: counted(&m, 0xB0, 0x3F),
            pos: [f32le(&p, 0x10), f32le(&p, 0x14), f32le(&p, 0x18)],
            wanted: le32(&p, 0x28),
            health: f32le(&p, 0x58),
            health_max: f32le(&p, 0x68),
            vehicle: counted(&p, 0x78, 0x3F),
            clock: (hour < 24 && minute < 60).then_some((hour, minute)),
            character: self.character(),
        })
    }

    /// Hash of the protagonist the player controls, or 0.
    pub fn character(&self) -> u32 {
        self.try_character().unwrap_or(0)
    }

    fn try_character(&self) -> io::Result<u32> {
        let ped = self.ptr(self.at(PLAYER_PED))?;
        let mgr = self.ptr(self.at(CHAR_MGR))?;
        let pool = self.ptr(self.at(PED_POOL))?;
        if ped == 0 || mgr == 0 || pool == 0 {
            return Ok(0);
        }
        let groups = self.u32(mgr + 0x148)? & 0x0FFF_FFFF;
        let table = self.ptr(mgr + 0x150)?;
        let pool_base = self.ptr(pool)?;
        let stride = u64::from(self.u32(pool + 8)?);
        for g in 0..u64::from(groups.min(16)) {
            let blk = self.bytes(table.wrapping_add(g * 0x1710), 0x1710)?;
            for i in 0..16 {
                if blk[i] == 0x80 {
                    continue;
                }
                let slot = 0x10 + i * 0x170;
                let (handle, hash) = (le32(&blk, slot + 8), le32(&blk, slot + 0xC));
                let addr = pool_base.wrapping_add(u64::from(handle & 0x1FFFF).wrapping_mul(stride));
                if handle != 0x1FFFF && addr == ped {
                    return Ok(hash);
                }
            }
        }
        Ok(0)
    }

    /// The game's text for label hash `h` in the game's language, if loaded.
    pub fn text(&self, h: u32) -> Option<String> {
        self.try_text(h).ok().flatten()
    }

    /// Every table in the store is a swiss hash map: u32 group count (a power of two), then a
    /// pointer to groups of 0x110 bytes (16 control bytes = hash & 0x7f, then 16 slots
    /// {u32 hash, u32, obj*}), probed linearly from group `hash >> 7`. obj is {vtable, char*}.
    fn try_text(&self, h: u32) -> io::Result<Option<String>> {
        let s = self.bytes(self.at(TEXT_STORE), 0x68)?;
        let (base, stride, count, bitmap) = (
            le64(&s, 0x38),
            u64::from(le32(&s, 0x40)),
            le32(&s, 0x44),
            le64(&s, 0x60),
        );
        if base == 0 || bitmap == 0 || count == 0 || count > 4096 {
            return Ok(None);
        }
        let bits = self.bytes(bitmap, count.div_ceil(8) as usize)?;
        for i in 0..count as usize {
            if bits[i >> 3] >> (i & 7) & 1 == 0 {
                continue;
            }
            let holder = self.ptr(base.wrapping_add(i as u64 * stride))?;
            let table = if holder == 0 { 0 } else { self.ptr(holder)? };
            if table == 0 {
                continue;
            }
            let n = self.u32(table)?;
            let groups = self.ptr(table + 8)?;
            if groups == 0 || n == 0 || !n.is_power_of_two() || n > 1 << 20 {
                continue;
            }
            let mut g = (h >> 7) & (n - 1);
            for _ in 0..n {
                let grp = self.bytes(groups.wrapping_add(u64::from(g) * 0x110), 0x110)?;
                for j in 0..16 {
                    if grp[j] != (h & 0x7F) as u8 || le32(&grp, 0x10 + j * 16) != h {
                        continue;
                    }
                    let obj = le64(&grp, 0x18 + j * 16);
                    if obj == 0 {
                        continue;
                    }
                    let sp = self.ptr(obj + 8)?;
                    // a string near the end of a mapping cannot be read 160 bytes long
                    let raw = self.bytes(sp, 160).or_else(|_| self.bytes(sp, 48))?;
                    let raw = raw.split(|&c| c == 0).next().unwrap_or_default();
                    let text = String::from_utf8_lossy(raw).trim().to_string();
                    return Ok((!text.is_empty()).then_some(text));
                }
                // an empty slot ends the probe (the game tests for exactly 0x80)
                if grp[..16].contains(&0x80) {
                    break;
                }
                g = (g + 1) & (n - 1);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::open_self;

    #[test]
    fn hashes() {
        assert_eq!(joaat("int_priso"), 0x97628e9f);
        assert_eq!(joaat("com_kbos_plndate"), 0x4cb8cc47);
        assert_eq!(joaat("INT_PRISO"), 0x97628e9f);
        for (hash, name) in CHARACTERS {
            assert_eq!(joaat(name), hash);
        }
    }

    /// A buffer in this process standing in for the part of the title image the RVAs point into.
    struct Fake {
        image: Vec<u8>,
        keep: Vec<Vec<u8>>,
    }

    const LOW: u64 = CHAR_MGR;
    const HIGH: u64 = PED_POOL + 8;

    impl Fake {
        fn new() -> Fake {
            Fake {
                image: vec![0; (HIGH - LOW) as usize],
                keep: Vec::new(),
            }
        }
        fn base(&self) -> u64 {
            (self.image.as_ptr() as u64).wrapping_sub(LOW)
        }
        fn put(&mut self, rva: u64, bytes: &[u8]) {
            let off = (rva - LOW) as usize;
            self.image[off..off + bytes.len()].copy_from_slice(bytes);
        }
        /// Keeps `bytes` alive and returns its address.
        fn alloc(&mut self, bytes: Vec<u8>) -> u64 {
            let addr = bytes.as_ptr() as u64;
            self.keep.push(bytes);
            addr
        }
        fn game(&self) -> Game {
            Game {
                mem: open_self().unwrap(),
                base: self.base(),
            }
        }
    }

    fn put(buf: &mut [u8], off: usize, bytes: &[u8]) {
        buf[off..off + bytes.len()].copy_from_slice(bytes);
    }

    #[test]
    fn reads_text_through_a_probed_swiss_table() {
        let h = joaat("csc_trh_chart"); // a label in group (h >> 7) & 1
        let mut f = Fake::new();
        let mut s = b"Island Dreams".to_vec();
        s.resize(200, 0);
        let s = f.alloc(s);
        let mut obj = vec![0; 16];
        put(&mut obj, 8, &s.to_le_bytes());
        let obj = f.alloc(obj);

        // two groups: the home group is full of other labels, the label sits in the next one
        let home = ((h >> 7) & 1) as usize;
        let mut groups = vec![0x80; 2 * 0x110];
        for j in 0..16 {
            groups[home * 0x110 + j] = 0x01;
        }
        let next = (home + 1) & 1;
        groups[next * 0x110 + 5] = (h & 0x7F) as u8;
        let slot = next * 0x110 + 0x10 + 5 * 16;
        put(&mut groups, slot, &h.to_le_bytes());
        put(&mut groups, slot + 8, &obj.to_le_bytes());
        let groups = f.alloc(groups);

        let mut table = vec![0; 16];
        put(&mut table, 0, &2u32.to_le_bytes());
        put(&mut table, 8, &groups.to_le_bytes());
        let table = f.alloc(table);
        let holder = f.alloc(table.to_le_bytes().to_vec());
        // element 0 is unused (bit clear), element 1 holds the table
        let mut elems = vec![0; 16];
        put(&mut elems, 8, &holder.to_le_bytes());
        let elems = f.alloc(elems);
        let bitmap = f.alloc(vec![0b10]);

        let mut store = vec![0; 0x68];
        put(&mut store, 0x38, &elems.to_le_bytes());
        put(&mut store, 0x40, &8u32.to_le_bytes());
        put(&mut store, 0x44, &2u32.to_le_bytes());
        put(&mut store, 0x60, &bitmap.to_le_bytes());
        f.put(TEXT_STORE, &store);

        let game = f.game();
        assert_eq!(game.text(h).as_deref(), Some("Island Dreams"));
        assert_eq!(game.text(h ^ 0x100), None); // same control byte, other hash
    }

    #[test]
    fn finds_the_players_character() {
        let mut f = Fake::new();
        let stride = 0x40u32;
        let pool_base = f.alloc(vec![0; 16 * stride as usize]);
        let mut pool = vec![0; 16];
        put(&mut pool, 0, &pool_base.to_le_bytes());
        put(&mut pool, 8, &stride.to_le_bytes());
        let pool = f.alloc(pool);

        let mut table = vec![0x80; 0x1710];
        for (i, handle, hash) in [(1usize, 3u32, 0x257E_5BACu32), (4, 5, 0x2FE5_AF54)] {
            table[i] = (hash & 0x7F) as u8;
            let slot = 0x10 + i * 0x170;
            put(&mut table, slot + 8, &handle.to_le_bytes());
            put(&mut table, slot + 0xC, &hash.to_le_bytes());
        }
        let table = f.alloc(table);
        let mut mgr = vec![0; 0x158];
        put(&mut mgr, 0x148, &1u32.to_le_bytes());
        put(&mut mgr, 0x150, &table.to_le_bytes());
        let mgr = f.alloc(mgr);

        let ped = pool_base + 5 * u64::from(stride);
        f.put(PLAYER_PED, &ped.to_le_bytes());
        f.put(CHAR_MGR, &mgr.to_le_bytes());
        f.put(PED_POOL, &pool.to_le_bytes());
        assert_eq!(character_name(f.game().character()), Some("lucia"));

        f.put(
            PLAYER_PED,
            &(pool_base + 3 * u64::from(stride)).to_le_bytes(),
        );
        assert_eq!(character_name(f.game().character()), Some("jason"));

        f.put(PLAYER_PED, &0u64.to_le_bytes());
        assert_eq!(f.game().character(), 0);
    }

    #[test]
    fn locates_a_mapped_title_image() {
        let mem = open_self().unwrap();
        let image = test_mapping::Mapping::new(0x2000);
        let mut h = vec![0u8; 0x400];
        h[..2].copy_from_slice(b"MZ");
        put(&mut h, 0x3C, &0x80u32.to_le_bytes());
        put(&mut h, 0x80, b"PE\0\0");
        put(&mut h, 0x88, &BUILD_STAMP.to_le_bytes());
        put(&mut h, 0x80 + 0x18 + 0x38, &BUILD_SIZE.to_le_bytes());
        image.write(&h);
        match locate(&*mem, true).unwrap() {
            Locate::Found(base) => assert_eq!(base, image.addr()),
            _ => panic!("the fake title image was not found"),
        }
        // with another TimeDateStamp it is not taken for the title
        put(&mut h, 0x88, &1u32.to_le_bytes());
        image.write(&h);
        assert!(!matches!(locate(&*mem, true).unwrap(), Locate::Found(_)));
    }

    /// A mapping of its own, so it starts a region (as larp's title image does).
    #[cfg(target_os = "linux")]
    mod test_mapping {
        pub struct Mapping(*mut u8, usize);
        impl Mapping {
            pub fn new(len: usize) -> Mapping {
                unsafe {
                    // a named memfd: its own mapping, never merged with a neighbour, and named
                    // like larp's file so the fast path is taken
                    let fd = libc::memfd_create(c"larp-image-test.dll".as_ptr(), 0);
                    assert!(fd >= 0);
                    assert_eq!(libc::ftruncate(fd, len as libc::off_t), 0);
                    let p = libc::mmap(
                        std::ptr::null_mut(),
                        len,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_SHARED,
                        fd,
                        0,
                    );
                    libc::close(fd);
                    assert_ne!(p, libc::MAP_FAILED);
                    Mapping(p.cast(), len)
                }
            }
            pub fn addr(&self) -> u64 {
                self.0 as u64
            }
            pub fn write(&self, b: &[u8]) {
                unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), self.0, b.len()) }
            }
        }
        impl Drop for Mapping {
            fn drop(&mut self) {
                unsafe { libc::munmap(self.0.cast(), self.1) };
            }
        }
    }

    #[cfg(windows)]
    mod test_mapping {
        use windows_sys::Win32::System::Memory::{
            VirtualAlloc, VirtualFree, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
        };
        pub struct Mapping(*mut u8);
        impl Mapping {
            pub fn new(len: usize) -> Mapping {
                let p = unsafe {
                    VirtualAlloc(
                        std::ptr::null(),
                        len,
                        MEM_RESERVE | MEM_COMMIT,
                        PAGE_READWRITE,
                    )
                };
                assert!(!p.is_null());
                Mapping(p.cast())
            }
            pub fn addr(&self) -> u64 {
                self.0 as u64
            }
            pub fn write(&self, b: &[u8]) {
                unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), self.0, b.len()) }
            }
        }
        impl Drop for Mapping {
            fn drop(&mut self) {
                unsafe { VirtualFree(self.0.cast(), 0, MEM_RELEASE) };
            }
        }
    }
}
