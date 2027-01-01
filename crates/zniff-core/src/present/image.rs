//! Image format sniffing, pixel dimensions, preview sizing, and ICO-to-PNG decoding.

use crate::i18n::Lang;

/// Pretty mode draws the image and a byte count. Raw keeps the hex text.
pub struct ImageBody {
    pub text: String,
    pub note: String,
    pub caption: String,
}

pub fn image_body(
    pretty: bool,
    has_preview: bool,
    text: String,
    note: String,
    bytes: usize,
    lang: Lang,
) -> ImageBody {
    if !pretty || !has_preview {
        return ImageBody {
            text,
            note,
            caption: String::new(),
        };
    }
    let caption = match lang {
        Lang::Zh => format!("共 {bytes} 字节"),
        Lang::En => format!("{bytes} bytes"),
    };
    ImageBody {
        text: String::new(),
        note: without_hex_cap_note(&note),
        caption,
    }
}

/// The hex-window note belongs on the raw dump. A decoded preview drops it
/// and keeps every other note, such as a failed decompression.
pub fn without_hex_cap_note(note: &str) -> String {
    note.lines()
        .filter(|line| !is_hex_cap_note(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_hex_cap_note(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("十六进制只显示前 ") || line.starts_with("Hex shows the first ")
}

/// Pixel size of a PNG, JPEG, GIF, WebP, or ICO body. Unknown bytes are skipped.
pub fn image_pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    png_size(bytes)
        .or_else(|| gif_size(bytes))
        .or_else(|| webp_size(bytes))
        .or_else(|| jpeg_size(bytes))
        .or_else(|| ico_size(bytes))
        .filter(|&(w, h)| w > 0 && h > 0 && w <= 32_768 && h <= 32_768)
}

pub fn sniff_raster_extension(bytes: &[u8]) -> Option<&'static str> {
    if png_size(bytes).is_some() {
        Some("png")
    } else if gif_size(bytes).is_some() {
        Some("gif")
    } else if webp_size(bytes).is_some() {
        Some("webp")
    } else if jpeg_size(bytes).is_some() {
        Some("jpg")
    } else {
        None
    }
}

/// Display size. A small icon stays at its own pixels. A larger picture
/// shrinks so neither side passes 200.
pub fn preview_box(width: u32, height: u32) -> (u32, u32) {
    const MAX: f32 = 200.0;
    if width == 0 || height == 0 {
        return (160, 160);
    }
    let scale = (MAX / width as f32).min(MAX / height as f32).min(1.0);
    let w = ((width as f32) * scale).round().max(1.0) as u32;
    let h = ((height as f32) * scale).round().max(1.0) as u32;
    (w, h)
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some((
        u32::from_be_bytes(bytes[16..20].try_into().ok()?),
        u32::from_be_bytes(bytes[20..24].try_into().ok()?),
    ))
}

fn gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    Some((
        u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32,
        u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32,
    ))
}

fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || !bytes.starts_with(b"RIFF") || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => Some((
            1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]),
            1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]),
        )),
        b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] => Some((
            u16::from_le_bytes(bytes[26..28].try_into().ok()?) as u32 & 0x3fff,
            u16::from_le_bytes(bytes[28..30].try_into().ok()?) as u32 & 0x3fff,
        )),
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        _ => None,
    }
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut i = 2;
    while i + 8 < bytes.len() {
        if bytes[i] != 0xff {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xd8 || marker == 0xd9 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if i + 1 >= bytes.len() {
            break;
        }
        let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if len < 2 || i + len > bytes.len() {
            break;
        }
        let sof = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if sof && len >= 7 {
            let height = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Some((width, height));
        }
        i += len;
    }
    None
}

pub fn image_extension(content_type: &str) -> Option<&'static str> {
    let base = content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim()
        .to_ascii_lowercase();
    if base.contains("png") {
        Some("png")
    } else if base.contains("jpeg") || base.contains("jpg") {
        Some("jpg")
    } else if base.contains("webp") {
        Some("webp")
    } else if base.contains("gif") {
        Some("gif")
    } else if base.contains("svg") {
        Some("svg")
    } else if base.contains("x-icon")
        || base.contains("vnd.microsoft.icon")
        || matches!(base.as_str(), "image/ico" | "image/icon")
    {
        Some("ico")
    } else {
        None
    }
}

fn ico_size(bytes: &[u8]) -> Option<(u32, u32)> {
    best_ico_entry(bytes).map(|entry| (entry.width, entry.height))
}

/// Converts a Windows `.ico` body (or raw PNG bytes served as `image/x-icon`)
/// into a standard PNG buffer so every platform's `image` view can render it.
pub fn ico_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if png_size(bytes).is_some() {
        return Some(bytes.to_vec());
    }
    let entry = best_ico_entry(bytes)?;
    if png_size(entry.data).is_some() {
        return Some(entry.data.to_vec());
    }
    let (width, height, rgba) = decode_ico_dib(&entry)?;
    png_rgba(width, height, &rgba)
}

struct IcoEntry<'a> {
    width: u32,
    height: u32,
    bpp: u16,
    dir_height: u32,
    data: &'a [u8],
}

fn best_ico_entry(bytes: &[u8]) -> Option<IcoEntry<'_>> {
    if bytes.len() < 6 || bytes[0..2] != [0, 0] {
        return None;
    }
    if u16::from_le_bytes([bytes[2], bytes[3]]) != 1 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if count == 0 || count > 256 || 6usize.checked_add(count * 16)? > bytes.len() {
        return None;
    }
    let mut best: Option<IcoEntry<'_>> = None;
    for idx in 0..count {
        let base = 6 + idx * 16;
        let dir_w = if bytes[base] == 0 {
            256
        } else {
            u32::from(bytes[base])
        };
        let dir_h = if bytes[base + 1] == 0 {
            256
        } else {
            u32::from(bytes[base + 1])
        };
        let size = u32::from_le_bytes(bytes[base + 8..base + 12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(bytes[base + 12..base + 16].try_into().ok()?) as usize;
        if size == 0 || offset.checked_add(size).is_none_or(|end| end > bytes.len()) {
            continue;
        }
        let data = &bytes[offset..offset + size];
        let Some((width, height, bpp)) = ico_entry_meta(dir_w, dir_h, data) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some(cur) => {
                (u64::from(width) * u64::from(height), bpp)
                    > (u64::from(cur.width) * u64::from(cur.height), cur.bpp)
            }
        };
        if replace {
            best = Some(IcoEntry {
                width,
                height,
                bpp,
                dir_height: dir_h,
                data,
            });
        }
    }
    best
}

fn ico_entry_meta(_dir_w: u32, dir_h: u32, data: &[u8]) -> Option<(u32, u32, u16)> {
    if let Some((w, h)) = png_size(data) {
        if w > 0 && h > 0 && w <= 1024 && h <= 1024 {
            return Some((w, h, 32));
        }
        return None;
    }
    let dib = parse_ico_dib_header(dir_h, data)?;
    Some((dib.width, dib.height, dib.bpp))
}

struct DibHeader {
    header_size: usize,
    width: u32,
    height: u32,
    top_down: bool,
    bpp: u16,
    palette_colors: usize,
    xor_offset: usize,
    xor_stride: usize,
    xor_len: usize,
}

fn parse_ico_dib_header(dir_h: u32, data: &[u8]) -> Option<DibHeader> {
    if data.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(data[0..4].try_into().ok()?) as usize;
    if !(40..=data.len()).contains(&header_size) {
        return None;
    }
    let raw_w = i32::from_le_bytes(data[4..8].try_into().ok()?);
    let raw_h = i32::from_le_bytes(data[8..12].try_into().ok()?);
    if raw_w <= 0 || raw_w > 1024 || raw_h == 0 || raw_h == i32::MIN {
        return None;
    }
    let width = raw_w as u32;
    let abs_h = raw_h.unsigned_abs();
    let height = if abs_h == dir_h { dir_h } else { abs_h / 2 };
    if height == 0 || height > 1024 {
        return None;
    }
    let bpp = u16::from_le_bytes(data[14..16].try_into().ok()?);
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let compression = u32::from_le_bytes(data[16..20].try_into().ok()?);
    if compression != 0 {
        return None;
    }
    let clr_used = u32::from_le_bytes(data[32..36].try_into().ok()?) as usize;
    let palette_colors = if bpp <= 8 {
        let max_colors = 1usize << bpp;
        if clr_used == 0 {
            max_colors
        } else {
            clr_used.min(max_colors)
        }
    } else {
        clr_used.min(256)
    };
    let xor_offset = header_size.checked_add(palette_colors * 4)?;
    let xor_stride = (width as usize * bpp as usize).div_ceil(32) * 4;
    let xor_len = xor_stride.checked_mul(height as usize)?;
    if xor_offset.checked_add(xor_len)? > data.len() {
        return None;
    }
    Some(DibHeader {
        header_size,
        width,
        height,
        top_down: raw_h < 0,
        bpp,
        palette_colors,
        xor_offset,
        xor_stride,
        xor_len,
    })
}

fn decode_ico_dib(entry: &IcoEntry<'_>) -> Option<(u32, u32, Vec<u8>)> {
    let data = entry.data;
    let dib = parse_ico_dib_header(entry.dir_height, data)?;
    let w = dib.width as usize;
    let h = dib.height as usize;
    let palette = &data[dib.header_size..dib.xor_offset];
    let xor_data = &data[dib.xor_offset..dib.xor_offset + dib.xor_len];
    let and_offset = dib.xor_offset + dib.xor_len;
    let and_stride = w.div_ceil(32) * 4;
    let and_data = and_stride
        .checked_mul(h)
        .and_then(|len| and_offset.checked_add(len))
        .and_then(|end| data.get(and_offset..end));

    let mut rgba = Vec::with_capacity(w * h * 4);
    let mut any_alpha = false;
    for y in 0..h {
        let src_y = if dib.top_down { y } else { h - 1 - y };
        let row = &xor_data[src_y * dib.xor_stride..(src_y + 1) * dib.xor_stride];
        let and_row = and_data.map(|m| &m[src_y * and_stride..(src_y + 1) * and_stride]);
        for x in 0..w {
            let masked = and_row.is_some_and(|mr| (mr[x / 8] >> (7 - (x % 8))) & 1 != 0);
            let mask_alpha = if masked { 0 } else { 255 };
            let px = decode_dib_pixel(row, x, &dib, palette, mask_alpha, &mut any_alpha)?;
            rgba.extend_from_slice(&px);
        }
    }
    if dib.bpp == 32 && !any_alpha {
        apply_fallback_and_mask(&mut rgba, w, h, dib.top_down, and_data, and_stride);
    }
    Some((dib.width, dib.height, rgba))
}

fn decode_dib_pixel(
    row: &[u8],
    x: usize,
    dib: &DibHeader,
    palette: &[u8],
    mask_alpha: u8,
    any_alpha: &mut bool,
) -> Option<[u8; 4]> {
    let pixel = match dib.bpp {
        32 => {
            let p = x * 4;
            let a = row[p + 3];
            if a != 0 {
                *any_alpha = true;
            }
            [row[p + 2], row[p + 1], row[p], a]
        }
        24 => {
            let p = x * 3;
            [row[p + 2], row[p + 1], row[p], mask_alpha]
        }
        16 => {
            let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
            let r = (((v >> 10) & 0x1f) * 255 / 31) as u8;
            let g = (((v >> 5) & 0x1f) * 255 / 31) as u8;
            let b = ((v & 0x1f) * 255 / 31) as u8;
            [r, g, b, mask_alpha]
        }
        8 => {
            let (r, g, b) = palette_rgb(palette, dib.palette_colors, row[x] as usize);
            [r, g, b, mask_alpha]
        }
        4 => {
            let byte = row[x / 2];
            let idx = if x.is_multiple_of(2) {
                (byte >> 4) & 0x0f
            } else {
                byte & 0x0f
            } as usize;
            let (r, g, b) = palette_rgb(palette, dib.palette_colors, idx);
            [r, g, b, mask_alpha]
        }
        1 => {
            let idx = ((row[x / 8] >> (7 - (x % 8))) & 1) as usize;
            let (r, g, b) = palette_rgb(palette, dib.palette_colors, idx);
            [r, g, b, mask_alpha]
        }
        _ => return None,
    };
    Some(pixel)
}

fn apply_fallback_and_mask(
    rgba: &mut [u8],
    w: usize,
    h: usize,
    top_down: bool,
    and_data: Option<&[u8]>,
    and_stride: usize,
) {
    if let Some(mask) = and_data {
        for y in 0..h {
            let src_y = if top_down { y } else { h - 1 - y };
            let and_row = &mask[src_y * and_stride..(src_y + 1) * and_stride];
            for x in 0..w {
                let masked = (and_row[x / 8] >> (7 - (x % 8))) & 1 != 0;
                rgba[(y * w + x) * 4 + 3] = if masked { 0 } else { 255 };
            }
        }
    } else {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
}

fn palette_rgb(palette: &[u8], colors: usize, idx: usize) -> (u8, u8, u8) {
    if idx < colors {
        let p = idx * 4;
        (palette[p + 2], palette[p + 1], palette[p])
    } else {
        (0, 0, 0)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn png_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let row_bytes = width as usize * 4;
    if rgba.len() != row_bytes * height as usize {
        return None;
    }
    let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
    for row in rgba.chunks_exact(row_bytes) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&raw).ok()?;
    let zlib_data = encoder.finish().ok()?;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = Vec::with_capacity(64 + zlib_data.len());
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &zlib_data));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    Some(out)
}

pub fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + data.len());
    body.extend_from_slice(kind);
    body.extend_from_slice(data);
    let crc = crc32(&body);
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}
