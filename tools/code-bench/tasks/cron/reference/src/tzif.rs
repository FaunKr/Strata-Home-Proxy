//! The zone's UTC offsets, read from the machine's TZif files.

use std::fs;

pub struct Tzif {
    transitions: Vec<i64>,
    offsets: Vec<i32>,
    fallback: i32,
}

pub enum Zone {
    Utc,
    Tz(Tzif),
}

struct Header {
    version: u8,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at + 4)
        .map(|four| u32::from_be_bytes([four[0], four[1], four[2], four[3]]))
        .ok_or_else(|| "the zone file ends early".to_string())
}

fn be64(bytes: &[u8], at: usize) -> Result<i64, String> {
    bytes
        .get(at..at + 8)
        .map(|eight| {
            let mut all = [0u8; 8];
            all.copy_from_slice(eight);
            i64::from_be_bytes(all)
        })
        .ok_or_else(|| "the zone file ends early".to_string())
}

fn header(bytes: &[u8], at: usize) -> Result<Header, String> {
    if bytes.get(at..at + 4) != Some(b"TZif") {
        return Err("not a zone file".into());
    }
    let version = *bytes.get(at + 4).ok_or("the zone file ends early")?;
    let counts = at + 20;
    let isutcnt = be32(bytes, counts)? as usize;
    let isstdcnt = be32(bytes, counts + 4)? as usize;
    let leapcnt = be32(bytes, counts + 8)? as usize;
    let timecnt = be32(bytes, counts + 12)? as usize;
    let typecnt = be32(bytes, counts + 16)? as usize;
    let charcnt = be32(bytes, counts + 20)? as usize;
    if typecnt == 0 || typecnt > 256 || timecnt > 100_000 || charcnt > 1_000_000 {
        return Err("the zone file's counts are not sane".into());
    }
    Ok(Header {
        version,
        isutcnt,
        isstdcnt,
        leapcnt,
        timecnt,
        typecnt,
        charcnt,
    })
}

fn data_len(header: &Header, width: usize) -> usize {
    header.timecnt * width
        + header.timecnt
        + header.typecnt * 6
        + header.charcnt
        + header.leapcnt * (width + 4)
        + header.isstdcnt
        + header.isutcnt
}

impl Tzif {
    fn parse(bytes: &[u8]) -> Result<Tzif, String> {
        let first = header(bytes, 0)?;
        // A version 2 or later file repeats its data with 64-bit times after
        // the 32-bit block; the second block is the one to use.
        let (start, width) = if first.version == 0 || first.version == b'1' {
            (44, 4)
        } else {
            (44 + data_len(&first, 4), 8)
        };
        let current = header(bytes, start)?;
        let data = start + 44;
        let times_at = data;
        let indices_at = times_at + current.timecnt * width;
        let types_at = indices_at + current.timecnt;
        let mut offsets = Vec::with_capacity(current.typecnt);
        let mut fallback = None;
        for index in 0..current.typecnt {
            let at = types_at + index * 6;
            let offset = be32(bytes, at)? as i32;
            let is_dst = *bytes.get(at + 4).ok_or("the zone file ends early")?;
            offsets.push(offset);
            if is_dst == 0 && fallback.is_none() {
                fallback = Some(offset);
            }
        }
        let fallback = fallback.unwrap_or(offsets[0]);
        let mut transitions = Vec::with_capacity(current.timecnt);
        let mut per_transition = Vec::with_capacity(current.timecnt);
        for index in 0..current.timecnt {
            let time = if width == 8 {
                be64(bytes, times_at + index * 8)?
            } else {
                i64::from(be32(bytes, times_at + index * 4)? as i32)
            };
            let kind = *bytes
                .get(indices_at + index)
                .ok_or("the zone file ends early")? as usize;
            let offset = *offsets
                .get(kind)
                .ok_or("the zone file names an unknown type")?;
            transitions.push(time);
            per_transition.push(offset);
        }
        Ok(Tzif {
            transitions,
            offsets: per_transition,
            fallback,
        })
    }

    fn offset_at(&self, instant: i64) -> i32 {
        match self.transitions.binary_search(&instant) {
            Ok(index) => self.offsets[index],
            Err(0) => self.fallback,
            Err(index) => self.offsets[index - 1],
        }
    }
}

impl Zone {
    pub fn load(name: &str) -> Result<Zone, String> {
        if name == "UTC" || name == "Etc/UTC" {
            return Ok(Zone::Utc);
        }
        if name.is_empty()
            || name.starts_with('/')
            || name.contains("..")
            || name.contains('\\')
            || name.contains('\0')
        {
            return Err(format!("{name:?} is not a zone name"));
        }
        let path = format!("/usr/share/zoneinfo/{name}");
        let bytes = fs::read(&path).map_err(|_| format!("{name:?} is not a zone"))?;
        Tzif::parse(&bytes)
            .map(Zone::Tz)
            .map_err(|why| format!("{name:?}: {why}"))
    }

    pub fn offset_at(&self, instant: i64) -> i32 {
        match self {
            Zone::Utc => 0,
            Zone::Tz(zone) => zone.offset_at(instant),
        }
    }
}
