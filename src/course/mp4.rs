//! A small ISO base media (MP4) metadata reader: container brand, presentation
//! duration and displayed size. It reads box headers and the few small boxes it
//! needs and seeks past media data, so large recordings cost a few reads.

use std::io::{Read, Seek, SeekFrom};

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Track {
    pub handler: String,
    /// Displayed width and height from the track header, after rotation.
    pub width: u32,
    pub height: u32,
    pub rotated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Info {
    pub major_brand: String,
    pub compatible_brands: Vec<String>,
    /// Movie timescale (units per second) and duration in those units.
    /// `None` when the file does not state a duration.
    pub timescale: u32,
    pub duration: Option<u64>,
    /// Fragmented files carry the duration in `mehd`, or not at all.
    pub fragmented: bool,
    pub tracks: Vec<Track>,
}

impl Info {
    pub fn is_quicktime(&self) -> bool {
        self.major_brand == "qt  "
    }

    pub fn video(&self) -> Option<&Track> {
        self.tracks.iter().find(|t| t.handler == "vide")
    }

    pub fn has_audio(&self) -> bool {
        self.tracks.iter().any(|t| t.handler == "soun")
    }

    /// Duration in seconds, for display only; compare with [`Self::exceeds`].
    pub fn seconds(&self) -> Option<f64> {
        let d = self.duration?;
        (self.timescale > 0).then(|| d as f64 / f64::from(self.timescale))
    }

    /// Exact comparison against a limit in milliseconds: no rounding.
    pub fn exceeds(&self, limit_ms: u64) -> Option<bool> {
        let d = u128::from(self.duration?);
        let ts = u128::from(self.timescale);
        (ts > 0).then(|| d * 1000 > u128::from(limit_ms) * ts)
    }

    /// The duration as `num/den s` and as decimal seconds rounded up to the
    /// millisecond, so a display never shows a long file as within a limit.
    pub fn display(&self) -> Option<String> {
        let d = u128::from(self.duration?);
        let ts = u128::from(self.timescale);
        if ts == 0 {
            return None;
        }
        let ms = (d * 1000).div_ceil(ts);
        let exact = d * 1000 % ts == 0;
        Some(format!("{}{}.{:03} s ({d}/{ts})", if exact { "" } else { "just over " }, ms / 1000, ms % 1000))
    }
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    NotMp4(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::NotMp4(m) => f.write_str(m),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

const MAX_BOXES: usize = 100_000;
const MAX_SMALL_BOX: u64 = 1 << 20;

struct Header {
    kind: [u8; 4],
    /// Payload start and end in the file.
    start: u64,
    end: u64,
}

fn header<R: Read + Seek>(r: &mut R, at: u64, limit: u64) -> Result<Option<Header>, Error> {
    if at + 8 > limit {
        return Ok(None);
    }
    r.seek(SeekFrom::Start(at))?;
    let mut h = [0u8; 8];
    r.read_exact(&mut h)?;
    let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let kind = [h[4], h[5], h[6], h[7]];
    let (size, start) = match size32 {
        0 => (limit - at, at + 8),
        1 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            (u64::from_be_bytes(b), at + 16)
        }
        n => (u64::from(n), at + 8),
    };
    let end = at.checked_add(size).filter(|&e| e <= limit && e >= start);
    match end {
        Some(end) => Ok(Some(Header { kind, start, end })),
        None => Err(Error::NotMp4(format!(
            "box {} at byte {at} runs past its container",
            String::from_utf8_lossy(&kind)
        ))),
    }
}

fn children<R: Read + Seek>(r: &mut R, start: u64, end: u64, seen: &mut usize) -> Result<Vec<Header>, Error> {
    let mut out = Vec::new();
    let mut at = start;
    while let Some(h) = header(r, at, end)? {
        *seen += 1;
        if *seen > MAX_BOXES {
            return Err(Error::NotMp4("too many boxes".into()));
        }
        at = h.end;
        out.push(h);
    }
    Ok(out)
}

fn payload<R: Read + Seek>(r: &mut R, h: &Header) -> Result<Vec<u8>, Error> {
    let len = h.end - h.start;
    if len > MAX_SMALL_BOX {
        return Err(Error::NotMp4(format!("{} box is too large", String::from_utf8_lossy(&h.kind))));
    }
    r.seek(SeekFrom::Start(h.start))?;
    let mut b = vec![0u8; usize::try_from(len).unwrap_or(0)];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap_or_default()))
}

fn short(what: &str) -> Error {
    Error::NotMp4(format!("{what} box is truncated"))
}

/// Reads the metadata of an MP4, M4V or QuickTime file.
pub fn read<R: Read + Seek>(r: &mut R) -> Result<Info, Error> {
    let len = r.seek(SeekFrom::End(0))?;
    let mut seen = 0;
    let top = children(r, 0, len, &mut seen)?;
    let ftyp = top.iter().find(|h| &h.kind == b"ftyp");
    let Some(ftyp) = ftyp else {
        return Err(Error::NotMp4("no ftyp box: not an MP4 file".into()));
    };
    let f = payload(r, ftyp)?;
    if f.len() < 8 {
        return Err(short("ftyp"));
    }
    let major_brand = String::from_utf8_lossy(&f[..4]).into_owned();
    let compatible_brands =
        f[8..].as_chunks::<4>().0.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    let moov = top
        .iter()
        .find(|h| &h.kind == b"moov")
        .ok_or_else(|| Error::NotMp4("no moov box: the recording has no index (was it finished?)".into()))?;
    let fragmented = top.iter().any(|h| &h.kind == b"moof");
    let mut info =
        Info { major_brand, compatible_brands, timescale: 0, duration: None, fragmented, tracks: Vec::new() };
    let mut fragment_duration = None;
    for h in children(r, moov.start, moov.end, &mut seen)? {
        match &h.kind {
            b"mvhd" => {
                let b = payload(r, &h)?;
                let v = *b.first().ok_or_else(|| short("mvhd"))?;
                let (ts, dur) = if v == 1 {
                    (be32(&b, 20), be64(&b, 24))
                } else {
                    (be32(&b, 12), be32(&b, 16).map(u64::from))
                };
                info.timescale = ts.ok_or_else(|| short("mvhd"))?;
                let dur = dur.ok_or_else(|| short("mvhd"))?;
                // All ones means "unknown"; zero is what fragmented files write.
                let unknown =
                    dur == 0 || (v == 1 && dur == u64::MAX) || (v == 0 && dur == u64::from(u32::MAX));
                info.duration = (!unknown).then_some(dur);
            }
            b"mvex" => {
                for m in children(r, h.start, h.end, &mut seen)? {
                    if &m.kind == b"mehd" {
                        let b = payload(r, &m)?;
                        fragment_duration =
                            if b.first() == Some(&1) { be64(&b, 4) } else { be32(&b, 4).map(u64::from) };
                    }
                }
            }
            b"trak" => {
                let mut track = Track { handler: String::new(), width: 0, height: 0, rotated: false };
                for t in children(r, h.start, h.end, &mut seen)? {
                    match &t.kind {
                        b"tkhd" => {
                            let b = payload(r, &t)?;
                            let v = *b.first().ok_or_else(|| short("tkhd"))?;
                            let base = if v == 1 { 4 + 32 } else { 4 + 20 };
                            // reserved(8) layer(2) alt(2) volume(2) reserved(2) matrix(36) width height
                            let m = base + 16;
                            let a = be32(&b, m).ok_or_else(|| short("tkhd"))? as i32;
                            let bb = be32(&b, m + 4).ok_or_else(|| short("tkhd"))? as i32;
                            let w = be32(&b, m + 36).ok_or_else(|| short("tkhd"))? >> 16;
                            let hh = be32(&b, m + 40).ok_or_else(|| short("tkhd"))? >> 16;
                            track.rotated = a == 0 && bb != 0;
                            (track.width, track.height) = if track.rotated { (hh, w) } else { (w, hh) };
                        }
                        b"mdia" => {
                            for d in children(r, t.start, t.end, &mut seen)? {
                                if &d.kind == b"hdlr" {
                                    let b = payload(r, &d)?;
                                    track.handler = b
                                        .get(8..12)
                                        .map(|s| String::from_utf8_lossy(s).into_owned())
                                        .ok_or_else(|| short("hdlr"))?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                info.tracks.push(track);
            }
            _ => {}
        }
    }
    if info.duration.is_none() {
        info.duration = fragment_duration.filter(|&d| d != 0);
    }
    if info.timescale == 0 {
        return Err(Error::NotMp4("no movie header (mvhd)".into()));
    }
    Ok(info)
}

/// Builds a minimal MP4 for tests and fixtures: one video track of the given
/// display size and, optionally, one audio track.
pub fn synthetic(timescale: u32, duration: u64, width: u32, height: u32, audio: bool) -> Vec<u8> {
    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }
    fn matrix() -> Vec<u8> {
        let mut m = Vec::new();
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            m.extend_from_slice(&v.to_be_bytes());
        }
        m
    }
    fn trak(handler: &[u8; 4], w: u32, h: u32, dur: u64) -> Vec<u8> {
        let mut tk = vec![1, 0, 0, 3];
        tk.extend_from_slice(&[0; 16]); // creation, modification
        tk.extend_from_slice(&1u32.to_be_bytes()); // track id
        tk.extend_from_slice(&[0; 4]);
        tk.extend_from_slice(&dur.to_be_bytes());
        tk.extend_from_slice(&[0; 16]);
        tk.extend_from_slice(&matrix());
        tk.extend_from_slice(&(w << 16).to_be_bytes());
        tk.extend_from_slice(&(h << 16).to_be_bytes());
        let mut hd = vec![0; 8];
        hd.extend_from_slice(handler);
        hd.extend_from_slice(&[0; 13]);
        let mut t = bx(b"tkhd", &tk);
        t.extend(bx(b"mdia", &bx(b"hdlr", &hd)));
        bx(b"trak", &t)
    }
    let mut ft = b"isom".to_vec();
    ft.extend_from_slice(&512u32.to_be_bytes());
    ft.extend_from_slice(b"isomiso2avc1mp41");
    let mut mv = vec![1, 0, 0, 0];
    mv.extend_from_slice(&[0; 16]);
    mv.extend_from_slice(&timescale.to_be_bytes());
    mv.extend_from_slice(&duration.to_be_bytes());
    mv.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    mv.extend_from_slice(&[1, 0]);
    mv.extend_from_slice(&[0; 10]);
    mv.extend_from_slice(&matrix());
    mv.extend_from_slice(&[0; 24]);
    mv.extend_from_slice(&3u32.to_be_bytes());
    let mut moov = bx(b"mvhd", &mv);
    moov.extend(trak(b"vide", width, height, duration));
    if audio {
        moov.extend(trak(b"soun", 0, 0, duration));
    }
    let mut out = bx(b"ftyp", &ft);
    out.extend(bx(b"moov", &moov));
    out.extend(bx(b"mdat", &[0; 16]));
    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn reads_duration_and_size() {
        let i = read(&mut Cursor::new(synthetic(1000, 159_000, 1920, 1080, true))).unwrap();
        assert_eq!(i.major_brand, "isom");
        assert_eq!(i.seconds(), Some(159.0));
        assert_eq!(i.video().map(|v| (v.width, v.height)), Some((1920, 1080)));
        assert!(i.has_audio());
        assert_eq!(i.exceeds(180_000), Some(false));
    }

    #[test]
    fn limit_is_exact() {
        let at = read(&mut Cursor::new(synthetic(90_000, 180 * 90_000, 1280, 720, true))).unwrap();
        assert_eq!(at.exceeds(180_000), Some(false));
        let over = read(&mut Cursor::new(synthetic(90_000, 180 * 90_000 + 1, 1280, 720, true))).unwrap();
        assert_eq!(over.exceeds(180_000), Some(true));
        assert_eq!(over.display().unwrap(), "just over 180.001 s (16200001/90000)");
    }

    #[test]
    fn rejects_other_files() {
        assert!(read(&mut Cursor::new(b"\x89PNG\r\n\x1a\n........".to_vec())).is_err());
        let mut cut = synthetic(1000, 1000, 640, 360, false);
        cut.truncate(40);
        assert!(read(&mut Cursor::new(cut)).is_err());
    }
}
