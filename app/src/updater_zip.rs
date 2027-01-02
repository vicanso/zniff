use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::Crc;
use flate2::read::DeflateDecoder;

const EOCD_SIG: &[u8; 4] = b"PK\x05\x06";
const CDFH_SIG: &[u8; 4] = b"PK\x01\x02";
const LFH_SIG: &[u8; 4] = b"PK\x03\x04";
const MAX_EXTRACT_BYTES: u64 = super::MAX_DOWNLOAD;

#[derive(Debug)]
pub(super) enum ZipExtractError {
    Unsupported(String),
    Invalid(String),
}

struct ZipCdEntry {
    rel_path: Option<PathBuf>,
    is_dir: bool,
    method: u16,
    crc32: u32,
    comp_size: usize,
    uncomp_size: u32,
    local_offset: usize,
}

pub(super) fn extract_zip_archive(archive: &Path, dest: &Path) -> Result<(), ZipExtractError> {
    let data = fs::read(archive)
        .map_err(|e| ZipExtractError::Invalid(format!("could not read archive: {e}")))?;
    let (cd_offset, cd_size, entries_total) = find_eocd(&data)?;
    let cd_end = cd_offset + cd_size;
    let mut cursor = cd_offset;
    let mut total_written = 0u64;

    for _ in 0..entries_total {
        let (entry, next_cursor) = parse_cd_entry(&data, cursor, cd_end)?;
        cursor = next_cursor;
        let Some(ref rel_path) = entry.rel_path else {
            continue;
        };
        let target = dest.join(rel_path);
        if entry.is_dir {
            fs::create_dir_all(&target).map_err(|e| {
                ZipExtractError::Invalid(format!("could not create {}: {e}", target.display()))
            })?;
            continue;
        }
        let payload = local_entry_payload(&data, &entry, cd_offset)?;
        total_written = total_written.saturating_add(u64::from(entry.uncomp_size));
        if total_written > MAX_EXTRACT_BYTES {
            return Err(ZipExtractError::Invalid(
                "uncompressed archive exceeds size cap".into(),
            ));
        }
        write_zip_payload(
            &target,
            entry.method,
            payload,
            entry.uncomp_size,
            entry.crc32,
        )?;
    }
    Ok(())
}

fn find_eocd(data: &[u8]) -> Result<(usize, usize, usize), ZipExtractError> {
    if data.len() < 22 {
        return Err(ZipExtractError::Invalid(
            "archive is too short to be a zip file".into(),
        ));
    }
    let min_pos = data.len().saturating_sub(22 + u16::MAX as usize);
    let max_pos = data.len() - 22;
    for pos in (min_pos..=max_pos).rev() {
        if &data[pos..pos + 4] != EOCD_SIG {
            continue;
        }
        let comment_len = read_le_u16(data, pos + 20) as usize;
        if pos + 22 + comment_len != data.len() {
            continue;
        }
        let disk = read_le_u16(data, pos + 4);
        let cd_disk = read_le_u16(data, pos + 6);
        let entries_disk = read_le_u16(data, pos + 8);
        let entries_total = read_le_u16(data, pos + 10);
        let cd_size = read_le_u32(data, pos + 12);
        let cd_offset = read_le_u32(data, pos + 16);
        if disk == u16::MAX
            || cd_disk == u16::MAX
            || entries_disk == u16::MAX
            || entries_total == u16::MAX
            || cd_size == u32::MAX
            || cd_offset == u32::MAX
        {
            return Err(ZipExtractError::Unsupported("ZIP64 archive".into()));
        }
        if disk != 0 || cd_disk != 0 || entries_disk != entries_total {
            return Err(ZipExtractError::Unsupported("multi-disk zip".into()));
        }
        let cd_off = cd_offset as usize;
        let cd_len = cd_size as usize;
        let Some(end) = cd_off.checked_add(cd_len) else {
            return Err(ZipExtractError::Invalid(
                "zip central directory overflows".into(),
            ));
        };
        if end > pos {
            return Err(ZipExtractError::Invalid(
                "zip central directory extends past EOCD".into(),
            ));
        }
        return Ok((cd_off, cd_len, entries_total as usize));
    }
    Err(ZipExtractError::Invalid(
        "could not locate zip central directory".into(),
    ))
}

fn parse_cd_entry(
    data: &[u8],
    cursor: usize,
    cd_end: usize,
) -> Result<(ZipCdEntry, usize), ZipExtractError> {
    if cursor + 46 > cd_end || &data[cursor..cursor + 4] != CDFH_SIG {
        return Err(ZipExtractError::Invalid(
            "corrupt zip central directory header".into(),
        ));
    }
    let made_by = read_le_u16(data, cursor + 4);
    let gp_flags = read_le_u16(data, cursor + 8);
    let method = read_le_u16(data, cursor + 10);
    let crc32 = read_le_u32(data, cursor + 16);
    let comp_size = read_le_u32(data, cursor + 20);
    let uncomp_size = read_le_u32(data, cursor + 24);
    let name_len = read_le_u16(data, cursor + 28) as usize;
    let extra_len = read_le_u16(data, cursor + 30) as usize;
    let comment_len = read_le_u16(data, cursor + 32) as usize;
    let ext_attrs = read_le_u32(data, cursor + 38);
    let local_offset = read_le_u32(data, cursor + 42);

    let next_cursor = cursor + 46 + name_len + extra_len + comment_len;
    if next_cursor > cd_end {
        return Err(ZipExtractError::Invalid(
            "zip central directory entry truncated".into(),
        ));
    }
    if (gp_flags & 0x0001) != 0 {
        return Err(ZipExtractError::Unsupported("encrypted zip entry".into()));
    }
    if comp_size == u32::MAX || uncomp_size == u32::MAX || local_offset == u32::MAX {
        return Err(ZipExtractError::Unsupported("ZIP64 entry".into()));
    }
    let host_os = made_by >> 8;
    if matches!(host_os, 3 | 19) && ((ext_attrs >> 16) & 0o170000) == 0o120000 {
        return Err(ZipExtractError::Invalid(
            "symlinks are not allowed in update archives".into(),
        ));
    }
    let raw_name = std::str::from_utf8(&data[cursor + 46..cursor + 46 + name_len])
        .map_err(|_| ZipExtractError::Invalid("non-UTF-8 zip entry name".into()))?;
    let is_dir = raw_name.ends_with(['/', '\\']) || ((ext_attrs & 0x10) != 0 && uncomp_size == 0);
    let rel_path = sanitize_zip_entry_path(raw_name)?;
    Ok((
        ZipCdEntry {
            rel_path,
            is_dir,
            method,
            crc32,
            comp_size: comp_size as usize,
            uncomp_size,
            local_offset: local_offset as usize,
        },
        next_cursor,
    ))
}

fn sanitize_zip_entry_path(raw_name: &str) -> Result<Option<PathBuf>, ZipExtractError> {
    if raw_name.contains('\0') {
        return Err(ZipExtractError::Invalid(
            "NUL byte in zip entry name".into(),
        ));
    }
    let normalized = raw_name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(ZipExtractError::Invalid(format!(
            "unsafe absolute path in zip entry: {raw_name}"
        )));
    }
    let mut clean = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(ZipExtractError::Invalid(format!(
                "zip entry escapes staging directory: {raw_name}"
            )));
        }
        clean.push(segment);
    }
    if !clean
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(ZipExtractError::Invalid(format!(
            "invalid path component in zip entry: {raw_name}"
        )));
    }
    Ok((!clean.as_os_str().is_empty()).then_some(clean))
}

fn local_entry_payload<'a>(
    data: &'a [u8],
    entry: &ZipCdEntry,
    cd_offset: usize,
) -> Result<&'a [u8], ZipExtractError> {
    let off = entry.local_offset;
    if off.saturating_add(30) > cd_offset || &data[off..off + 4] != LFH_SIG {
        return Err(ZipExtractError::Invalid(
            "corrupt zip local file header".into(),
        ));
    }
    let lfh_name_len = read_le_u16(data, off + 26) as usize;
    let lfh_extra_len = read_le_u16(data, off + 28) as usize;
    let Some(start) = off
        .checked_add(30)
        .and_then(|v| v.checked_add(lfh_name_len))
        .and_then(|v| v.checked_add(lfh_extra_len))
    else {
        return Err(ZipExtractError::Invalid("zip local header overflow".into()));
    };
    let Some(end) = start.checked_add(entry.comp_size) else {
        return Err(ZipExtractError::Invalid("zip payload overflow".into()));
    };
    if end > cd_offset {
        return Err(ZipExtractError::Invalid(
            "zip entry payload extends past central directory".into(),
        ));
    }
    Ok(&data[start..end])
}

fn write_zip_payload(
    dest_path: &Path,
    method: u16,
    payload: &[u8],
    expected_size: u32,
    expected_crc: u32,
) -> Result<(), ZipExtractError> {
    if !matches!(method, 0 | 8) {
        return Err(ZipExtractError::Unsupported(format!(
            "compression method {method}"
        )));
    }
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            ZipExtractError::Invalid(format!("could not create {}: {e}", parent.display()))
        })?;
    }
    let mut file = fs::File::create(dest_path).map_err(|e| {
        ZipExtractError::Invalid(format!("could not create {}: {e}", dest_path.display()))
    })?;
    let mut crc = Crc::new();

    if method == 0 {
        if payload.len() != expected_size as usize {
            return Err(ZipExtractError::Invalid(
                "stored zip entry size mismatch".into(),
            ));
        }
        file.write_all(payload)
            .map_err(|e| ZipExtractError::Invalid(format!("write failed: {e}")))?;
        crc.update(payload);
    } else {
        let mut decoder = DeflateDecoder::new(payload).take(u64::from(expected_size) + 1);
        let mut buf = [0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let n = decoder
                .read(&mut buf)
                .map_err(|e| ZipExtractError::Invalid(format!("deflate stream error: {e}")))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > u64::from(expected_size) {
                return Err(ZipExtractError::Invalid(
                    "deflated zip entry exceeded declared size".into(),
                ));
            }
            file.write_all(&buf[..n])
                .map_err(|e| ZipExtractError::Invalid(format!("write failed: {e}")))?;
            crc.update(&buf[..n]);
        }
        if written != u64::from(expected_size) {
            return Err(ZipExtractError::Invalid(format!(
                "truncated deflate entry: extracted {written} of {expected_size} bytes"
            )));
        }
    }

    if crc.sum() != expected_crc {
        return Err(ZipExtractError::Invalid(format!(
            "CRC-32 mismatch extracting {}",
            dest_path.display()
        )));
    }
    file.sync_all()
        .map_err(|e| ZipExtractError::Invalid(format!("flush failed: {e}")))?;
    Ok(())
}

#[inline]
pub(super) fn read_le_u16(data: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([data[off], data[off + 1]])
}

#[inline]
pub(super) fn read_le_u32(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}
