//! Reads image headers and converts formats Word cannot show.
//!
//! Only headers are read for the formats that go into the package unchanged, so a
//! folder of large photographs costs neither time nor memory here.

#[cfg(feature = "svg")]
mod svg;

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder};

use crate::assets::percent_decode_bytes;

#[derive(Debug, Clone)]
pub enum Bytes {
    File(PathBuf),
    Memory(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Picture {
    /// What goes into the package; converted to PNG/JPEG where necessary.
    pub data: Bytes,
    /// `png`, `jpeg`, `gif`, `bmp`, `tiff`, `emf` or `wmf`.
    pub extension: &'static str,
    /// Natural size in points (1/72 inch), after resolution metadata and rotation.
    pub width: f32,
    pub height: f32,
    /// Vector version of a drawing for Word 2016 and later; `data` is its rendering.
    pub svg: Option<Bytes>,
}

/// JPEG quality for the few images that must be re-encoded.
const JPEG_QUALITY: u8 = 92;

type Result<T> = std::result::Result<T, String>;

/// `default_dpi` applies when the file carries no usable resolution.
pub fn from_file(path: &Path, default_dpi: f32) -> Result<Picture> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let base = path.parent();
    build(BufReader::new(file), default_dpi, base, || Bytes::File(path.to_owned()))
}

/// `data:image/png;base64,…`
pub fn from_data_uri(uri: &str, default_dpi: f32) -> Result<Picture> {
    let bytes = decode_data_uri(uri).ok_or("malformed data URI")?;
    build(Cursor::new(&bytes), default_dpi, None, || Bytes::Memory(bytes.clone()))
}

fn build<R: BufRead + Seek>(
    mut r: R,
    default_dpi: f32,
    base: Option<&Path>,
    source: impl Fn() -> Bytes,
) -> Result<Picture> {
    let header = Header::read(&mut r)?;
    let mut picture = Picture { data: source(), extension: "", width: 0.0, height: 0.0, svg: None };
    let (dpi_x, dpi_y) = header.dpi.unwrap_or((default_dpi, default_dpi));
    picture.width = header.width * 72.0 / dpi_x;
    picture.height = header.height * 72.0 / dpi_y;

    let mut load = || -> Result<Vec<u8>> {
        let mut data = Vec::new();
        r.seek(SeekFrom::Start(0)).and_then(|_| r.read_to_end(&mut data)).map_err(|e| e.to_string())?;
        Ok(data)
    };
    picture.extension = match header.format {
        Format::Native(ext) => ext,
        Format::Jpeg(orientation) => {
            if let Some(o) = Orientation::from_exif(orientation).filter(|o| *o != Orientation::NoTransforms) {
                // Word ignores the EXIF orientation. If the file cannot be decoded it
                // is embedded as it is: Word may still be able to show it.
                if let Ok(upright) = reencode(JpegDecoder::new(Cursor::new(load()?)), Some(o), true) {
                    picture.data = Bytes::Memory(upright.0);
                    if orientation >= 5 {
                        std::mem::swap(&mut picture.width, &mut picture.height);
                    }
                }
            }
            "jpeg"
        }
        Format::WebP => {
            let data = load()?;
            let lossy = data.windows(4).take(256 * 1024).any(|w| w == b"VP8 ");
            let (bytes, ext) = reencode(WebPDecoder::new(Cursor::new(data)), None, lossy)
                .map_err(|e| format!("cannot decode WebP: {e}"))?;
            picture.data = Bytes::Memory(bytes);
            ext
        }
        Format::Svg => {
            return from_svg(&load()?, base);
        }
    };
    if picture.width.is_finite() && picture.height.is_finite() && picture.width > 0.0 && picture.height > 0.0
    {
        Ok(picture)
    } else {
        Err("image has no size".into())
    }
}

/// Decode and write as JPEG (if `lossy` and opaque) or PNG, keeping the colour profile.
fn reencode<D: ImageDecoder>(
    decoder: image::ImageResult<D>,
    orientation: Option<Orientation>,
    lossy: bool,
) -> Result<(Vec<u8>, &'static str)> {
    let mut decoder = decoder.map_err(|e| e.to_string())?;
    let profile = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let mut out = Vec::new();
    let jpeg = lossy && !img.color().has_alpha();
    let result = if jpeg {
        let img = match img {
            DynamicImage::ImageLuma8(_) | DynamicImage::ImageRgb8(_) => img,
            other => DynamicImage::ImageRgb8(other.into_rgb8()),
        };
        let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
        if let Some(p) = profile {
            let _ = encoder.set_icc_profile(p);
        }
        img.write_with_encoder(encoder)
    } else {
        let mut encoder =
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
        if let Some(p) = profile {
            let _ = encoder.set_icc_profile(p);
        }
        img.write_with_encoder(encoder)
    };
    result.map_err(|e| e.to_string())?;
    Ok((out, if jpeg { "jpeg" } else { "png" }))
}

// ---------------------------------------------------------------------------
// Headers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    /// Embedded as it is, under this extension.
    Native(&'static str),
    /// With its EXIF orientation, 1 to 8.
    Jpeg(u8),
    WebP,
    Svg,
}

#[derive(Debug)]
struct Header {
    format: Format,
    /// Pixels, or points if `dpi` is 72 by definition.
    width: f32,
    height: f32,
    dpi: Option<(f32, f32)>,
}

impl Header {
    /// The content decides, not the file extension: `.png` files that are really
    /// JPEG or WebP are common.
    fn read<R: BufRead + Seek>(r: &mut R) -> Result<Self> {
        let mut head = [0u8; 64];
        let n = fill(r, &mut head)?;
        let head = &head[..n];
        r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        match head {
            [] => Err("the file is empty".into()),
            [0x89, b'P', b'N', b'G', ..] => png_header(r),
            [0xFF, 0xD8, ..] => jpeg_header(r),
            [b'G', b'I', b'F', b'8', ..] => simple(r, Format::Native("gif")),
            [b'B', b'M', ..] => {
                let mut h = simple(r, Format::Native("bmp"))?;
                if let Some(v) = head.get(38..46) {
                    h.dpi = usable_dpi(per_metre(le32(v)), per_metre(le32(&v[4..])));
                }
                Ok(h)
            }
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => simple(r, Format::Native("tiff")),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => simple(r, Format::WebP),
            [1, 0, 0, 0, ..] if head.get(40..44) == Some(b" EMF") => {
                // Frame in units of 0.01 mm.
                let edge = |i: usize| le32(&head[i..]) as i32 as f32;
                let unit = 72.0 / 2540.0;
                Ok(Self::points("emf", (edge(32) - edge(24)) * unit, (edge(36) - edge(28)) * unit))
            }
            [0xD7, 0xCD, 0xC6, 0x9A, ..] if head.len() >= 16 => {
                let v = |i: usize| f32::from(i16::from_le_bytes([head[i], head[i + 1]]));
                let unit = 72.0 / v(14).max(1.0);
                Ok(Self::points("wmf", (v(10) - v(6)).abs() * unit, (v(12) - v(8)).abs() * unit))
            }
            [_, _, _, _, b'f', b't', b'y', b'p', brand @ ..] => {
                let name = if brand.starts_with(b"avi") { "AVIF" } else { "HEIC" };
                Err(format!("{name} images are not supported; convert the file to PNG or JPEG"))
            }
            [0, 0, 1, 0, ..] => Err("icon files are not supported; convert the file to PNG".into()),
            [0x1F, 0x8B, ..] => Ok(Self::points_as(Format::Svg, 1.0, 1.0)),
            _ if looks_like_svg(r)? => Ok(Self::points_as(Format::Svg, 1.0, 1.0)),
            _ => Err("not a supported image format".into()),
        }
    }

    fn points(ext: &'static str, width: f32, height: f32) -> Self {
        Self::points_as(Format::Native(ext), width, height)
    }

    fn points_as(format: Format, width: f32, height: f32) -> Self {
        Self { format, width, height, dpi: Some((72.0, 72.0)) }
    }
}

fn simple<R: BufRead + Seek>(r: &mut R, format: Format) -> Result<Header> {
    let size = imagesize::reader_size(r).map_err(|e| e.to_string())?;
    Ok(Header { format, width: size.width as f32, height: size.height as f32, dpi: None })
}

/// Reads as much of `buf` as there is.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(n)
}

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    if fill(r, &mut b)? == N { Ok(b) } else { Err("the image file is truncated".into()) }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn per_metre(v: u32) -> f32 {
    v as f32 * 0.0254
}

/// 72 dpi is what software writes when it has no idea, and 96 is the default anyway.
fn usable_dpi(x: f32, y: f32) -> Option<(f32, f32)> {
    let ok = |v: f32| (72.5..=2400.0).contains(&v);
    (ok(x) && ok(y) && x / y < 4.0 && y / x < 4.0).then_some((x, y))
}

fn png_header<R: Read + Seek>(r: &mut R) -> Result<Header> {
    let start: [u8; 8 + 8 + 13 + 4] = read(r)?;
    if &start[12..16] != b"IHDR" {
        return Err("damaged PNG header".into());
    }
    let (width, height) = (be32(&start[16..]) as f32, be32(&start[20..]) as f32);
    let mut dpi = None;
    // `pHYs` must come before the image data.
    while let Ok(chunk) = read::<8>(r) {
        let len = be32(&chunk);
        match &chunk[4..] {
            b"IDAT" | b"IEND" => break,
            b"pHYs" if len == 9 => {
                let p: [u8; 9] = read(r)?;
                if p[8] == 1 {
                    dpi = usable_dpi(per_metre(be32(&p)), per_metre(be32(&p[4..])));
                }
                break;
            }
            _ => {}
        }
        if r.seek(SeekFrom::Current(i64::from(len) + 4)).is_err() {
            break;
        }
    }
    Ok(Header { format: Format::Native("png"), width, height, dpi })
}

fn jpeg_header<R: Read + Seek>(r: &mut R) -> Result<Header> {
    let _: [u8; 2] = read(r)?;
    let mut dpi = None;
    let mut orientation = 1;
    loop {
        let mut marker: [u8; 1] = read(r)?;
        if marker[0] != 0xFF {
            return Err("damaged JPEG header".into());
        }
        while marker[0] == 0xFF {
            marker = read(r)?; // fill bytes
        }
        let marker = marker[0];
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue; // no payload
        }
        let len: [u8; 2] = read(r)?;
        let len = usize::from(u16::from_be_bytes(len)).checked_sub(2).ok_or("damaged JPEG header")?;
        match marker {
            // Start of frame, all variants
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let f: [u8; 5] = read(r)?;
                let side = |i: usize| f32::from(u16::from_be_bytes([f[i], f[i + 1]]));
                return Ok(Header {
                    format: Format::Jpeg(orientation),
                    width: side(3),
                    height: side(1),
                    dpi,
                });
            }
            0xD9 | 0xDA => return Err("JPEG without image size".into()),
            0xE0 | 0xE1 => {
                let mut data = vec![0; len];
                let n = fill(r, &mut data)?;
                data.truncate(n);
                if marker == 0xE0 && data.starts_with(b"JFIF\0") && data.len() >= 12 {
                    let v = |i: usize| f32::from(u16::from_be_bytes([data[i], data[i + 1]]));
                    dpi = match data[7] {
                        1 => usable_dpi(v(8), v(10)),
                        2 => usable_dpi(v(8) * 2.54, v(10) * 2.54),
                        _ => None,
                    }
                    .or(dpi);
                } else if let Some(tiff) = data.strip_prefix(b"Exif\0\0") {
                    let exif = Exif::parse(tiff);
                    orientation = exif.orientation;
                    dpi = dpi.or(exif.dpi);
                }
            }
            _ => {
                r.seek(SeekFrom::Current(len as i64)).map_err(|e| e.to_string())?;
            }
        }
    }
}

/// The two facts of interest in the first directory of an EXIF block.
struct Exif {
    orientation: u8,
    dpi: Option<(f32, f32)>,
}

impl Exif {
    fn parse(t: &[u8]) -> Self {
        let mut out = Self { orientation: 1, dpi: None };
        let little = t.starts_with(b"II");
        let u16_at = |i: usize| {
            let b = t.get(i..i + 2)?;
            Some(if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
        };
        let u32_at = |i: usize| {
            let b = t.get(i..i.checked_add(4)?)?;
            Some(if little { le32(b) } else { be32(b) })
        };
        let rational = |entry: usize| {
            let at = u32_at(entry + 8)? as usize;
            let (n, d) = (u32_at(at)?, u32_at(at.checked_add(4)?)?);
            (d != 0).then(|| n as f32 / d as f32)
        };
        let Some(ifd) = u32_at(4).map(|v| v as usize) else { return out };
        let (mut x, mut y, mut unit) = (None, None, 2);
        for n in 0..usize::from(u16_at(ifd).unwrap_or(0)) {
            let entry = ifd + 2 + n * 12;
            match u16_at(entry) {
                Some(0x0112) => {
                    out.orientation =
                        u16_at(entry + 8).filter(|v| (1..=8).contains(v)).map_or(1, |v| v as u8);
                }
                Some(0x011A) => x = rational(entry),
                Some(0x011B) => y = rational(entry),
                Some(0x0128) => unit = u16_at(entry + 8).unwrap_or(2),
                Some(_) => {}
                None => break,
            }
        }
        if let (Some(x), Some(y)) = (x, y) {
            let k = if unit == 3 { 2.54 } else { 1.0 };
            out.dpi = usable_dpi(x * k, y * k);
        }
        out
    }
}

/// `<svg` near the start of what is otherwise XML.
fn looks_like_svg<R: Read + Seek>(r: &mut R) -> Result<bool> {
    r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut head = vec![0; 8192];
    let n = fill(r, &mut head)?;
    let text = String::from_utf8_lossy(&head[..n]);
    let text = text.trim_start_matches('\u{FEFF}').trim_start();
    Ok(text.starts_with('<') && text.contains("<svg"))
}

// ---------------------------------------------------------------------------
// SVG
// ---------------------------------------------------------------------------

/// Draw SVG markup; relative image paths in it start at `base`.
#[cfg(feature = "svg")]
pub fn from_svg(data: &[u8], base: Option<&Path>) -> Result<Picture> {
    let d = svg::draw(data, base)?;
    Ok(Picture {
        data: Bytes::Memory(d.png),
        extension: "png",
        width: d.width,
        height: d.height,
        svg: d.svg.map(|s| Bytes::Memory(s.into_bytes())),
    })
}

/// An SVG parsed with the fonts drawings use, text laid out.
#[cfg(feature = "svg")]
pub(crate) fn svg_tree(data: &[u8]) -> Result<resvg::usvg::Tree> {
    svg::tree(data)
}

#[cfg(not(feature = "svg"))]
pub fn from_svg(_: &[u8], _: Option<&Path>) -> Result<Picture> {
    Err("this build of mdpack has no SVG support; convert the file to PNG".into())
}

// ---------------------------------------------------------------------------
// Data URIs
// ---------------------------------------------------------------------------

fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let uri = uri.trim();
    if !uri.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (meta, payload) = uri[5..].split_once(',')?;
    let is_base64 = meta.rsplit(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("base64"));
    let payload = percent_decode_bytes(payload);
    if is_base64 { decode_base64(&payload) } else { Some(payload) }
}

/// Accepts both alphabets, missing padding and embedded whitespace.
fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in input {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::testing::TempDir;
    use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    fn encode(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn picture(data: &[u8]) -> Result<Picture> {
        build(Cursor::new(data), 96.0, None, || Bytes::Memory(data.to_vec()))
    }

    fn memory(p: &Picture) -> &[u8] {
        match &p.data {
            Bytes::Memory(v) => v,
            Bytes::File(_) => panic!("expected converted data"),
        }
    }

    /// Red on the left half, blue on the right.
    fn two_tone(w: u32, h: u32) -> DynamicImage {
        RgbImage::from_fn(w, h, |x, _| if x < w / 2 { Rgb([250, 0, 0]) } else { Rgb([0, 0, 250]) }).into()
    }

    #[test]
    fn png_size_and_resolution() {
        let png = encode(&two_tone(200, 100), ImageFormat::Png);
        let p = picture(&png).unwrap();
        assert_eq!((p.extension, p.width, p.height), ("png", 150.0, 75.0));

        // Insert pHYs (5669 px/m = 144 dpi) after IHDR; the CRC is not looked at.
        let mut retina = png[..33].to_vec();
        retina.extend([0, 0, 0, 9]);
        retina.extend(b"pHYs");
        retina.extend(5669u32.to_be_bytes().repeat(2));
        retina.extend([1, 0, 0, 0, 0]);
        retina.extend(&png[33..]);
        let p = picture(&retina).unwrap();
        assert!((p.width - 100.0).abs() < 0.05, "{}", p.width);
        assert!(picture(&png[..20]).is_err());
    }

    /// `jpeg` with an EXIF block holding only an orientation.
    fn with_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend(((exif.len() + 2) as u16).to_be_bytes());
        out.extend(exif);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn jpeg_is_kept_unless_rotated() {
        let jpeg = encode(&two_tone(64, 32), ImageFormat::Jpeg);
        let p = picture(&jpeg).unwrap();
        assert_eq!((p.extension, p.width, p.height), ("jpeg", 48.0, 24.0));
        assert_eq!(memory(&p), jpeg);

        let p = picture(&with_orientation(&jpeg, 6)).unwrap(); // rotate 90° clockwise
        assert_eq!((p.width, p.height), (24.0, 48.0));
        let upright = image::load_from_memory(memory(&p)).unwrap().into_rgb8();
        assert_eq!(upright.dimensions(), (32, 64));
        assert!(upright.get_pixel(16, 4)[0] > 200, "the red side is on top");
        assert_eq!(picture(&with_orientation(&jpeg, 1)).unwrap().width, 48.0);
    }

    #[test]
    fn webp_becomes_png() {
        let img: DynamicImage = RgbaImage::from_pixel(8, 4, Rgba([1, 2, 3, 128])).into();
        let p = picture(&encode(&img, ImageFormat::WebP)).unwrap();
        assert_eq!((p.extension, p.width, p.height), ("png", 6.0, 3.0));
        assert_eq!(image::load_from_memory(memory(&p)).unwrap().into_rgba8().get_pixel(0, 0)[3], 128);
    }

    #[test]
    fn unusual_colour_types_survive_reencoding() {
        for img in [
            DynamicImage::new_luma_a8(4, 4),
            DynamicImage::new_rgba16(4, 4),
            DynamicImage::new_luma16(4, 4),
            DynamicImage::new_rgb32f(4, 4),
        ] {
            let png = encode(&DynamicImage::ImageRgba16(img.to_rgba16()), ImageFormat::Png);
            let d = image::codecs::png::PngDecoder::new(Cursor::new(png));
            assert_eq!(reencode(d, None, true).unwrap().1, "png");
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn svg_is_rendered_and_kept() {
        let svg = br##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect width="40" height="20" fill="#f00"/><text x="2" y="12">Hi</text></svg>"##;
        let p = picture(svg).unwrap();
        assert_eq!((p.extension, p.width, p.height), ("png", 30.0, 15.0));
        let Some(Bytes::Memory(simple)) = &p.svg else { panic!("no vector version") };
        let simple = std::str::from_utf8(simple).unwrap();
        assert!(simple.contains("<path") && !simple.contains("<text"), "{simple}");
        assert_eq!(image::load_from_memory(memory(&p)).unwrap().width(), 125);
        assert!(picture(b"<svg><broken").is_err());
    }

    #[test]
    fn format_comes_from_the_content() {
        let t = TempDir::new("picture");
        let path = t.0.join("really-a-jpeg.png");
        std::fs::write(&path, encode(&two_tone(10, 10), ImageFormat::Jpeg)).unwrap();
        let p = from_file(&path, 96.0).unwrap();
        assert_eq!(p.extension, "jpeg");
        assert!(matches!(p.data, Bytes::File(f) if f == path));
        let gif = b"GIF89a\x20\0\x10\0\0\0\0;";
        assert_eq!(picture(gif).map(|p| (p.extension, p.width)).unwrap(), ("gif", 24.0));
    }

    #[test]
    fn unsupported_formats_are_named() {
        let err = |d: &[u8]| picture(d).unwrap_err();
        assert!(err(b"\0\0\0\x20ftypavif\0\0\0\0").contains("AVIF"));
        assert!(err(b"\0\0\0\x20ftypheic\0\0\0\0").contains("HEIC"));
        assert!(err(b"").contains("empty") && err(b"hello").contains("not a supported"));
    }

    #[test]
    fn data_uris() {
        let bytes = |s: &str| decode_data_uri(s);
        assert_eq!(bytes("data:image/png;base64,aGVs\n bG8=").unwrap(), b"hello");
        assert_eq!(bytes("DATA:;base64,aGVsbG8").unwrap(), b"hello");
        assert_eq!(bytes("data:x;base64,_-8%3D").unwrap(), [0xFF, 0xEF]);
        assert_eq!(bytes("data:image/svg+xml,%3Csvg%3E").unwrap(), b"<svg>");
        assert!(bytes("data:nocomma").is_none() && bytes("data:;base64,a*b").is_none());
        assert!(from_data_uri("data:image/png;base64,aGVsbG8=", 96.0).is_err());
    }
}
