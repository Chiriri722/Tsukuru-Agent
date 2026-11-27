use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const MAX_EOCD_SEARCH: u64 = 22 + 0xffff;
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NwAppendedZipInspection {
    pub prefix_bytes: u64,
    pub prefix_sha256: String,
    pub zip_offset_delta: u64,
    pub central_directory_offset: u64,
    pub central_directory_bytes: u64,
    pub eocd_offset: u64,
    pub entry_count: u16,
    pub pe_format: String,
    pub signature: String,
    pub safe_to_repack: bool,
    pub reason: Option<String>,
}

fn read_exact_at(file: &mut File, pos: u64, len: usize) -> Result<Vec<u8>, String> {
    file.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

fn u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn sha256_prefix(file: &mut File, length: u64) -> Result<String, String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let chunk_cap = (1024 * 1024).min(length.max(1) as usize);
    let mut buf = vec![0u8; chunk_cap];
    let mut remaining = length;
    while remaining > 0 {
        let to_read = (buf.len() as u64).min(remaining) as usize;
        let n = file.read(&mut buf[..to_read]).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("실행 파일 prefix 해시 중 예기치 않은 EOF가 발생했습니다".to_string());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn find_eocd(tail: &[u8], tail_start: u64) -> Option<u64> {
    if tail.len() < 22 {
        return None;
    }
    for offset in (0..=tail.len() - 22).rev() {
        if u32_le(tail, offset) != EOCD_SIGNATURE {
            continue;
        }
        let comment_bytes = u16_le(tail, offset + 20) as usize;
        if offset + 22 + comment_bytes == tail.len() {
            return Some(tail_start + offset as u64);
        }
    }
    None
}

struct PeHeaderSummary {
    format: &'static str,
    signature: &'static str,
    reason: Option<String>,
}

fn inspect_pe_header(file: &mut File, prefix_bytes: u64) -> Option<PeHeaderSummary> {
    if prefix_bytes < 64 {
        return None;
    }
    let dos = read_exact_at(file, 0, 64).ok()?;
    if &dos[0..2] != b"MZ" {
        return None;
    }
    let pe_offset = u64::from(u32_le(&dos, 0x3c));
    if pe_offset.checked_add(24)? > prefix_bytes {
        return None;
    }
    let pe_and_coff = read_exact_at(file, pe_offset, 24).ok()?;
    if u32_le(&pe_and_coff, 0) != 0x0000_4550 {
        return None;
    }
    let optional_bytes = usize::from(u16_le(&pe_and_coff, 20));
    let optional_offset = pe_offset + 24;
    if optional_bytes < 2 || optional_offset.checked_add(optional_bytes as u64)? > prefix_bytes {
        return None;
    }
    let optional = read_exact_at(file, optional_offset, optional_bytes).ok()?;
    let magic = u16_le(&optional, 0);
    let format = match magic {
        0x10b => "pe32",
        0x20b => "pe32+",
        _ => return None,
    };
    let (count_offset, directories_offset) = if format == "pe32" {
        (92usize, 96usize)
    } else {
        (108usize, 112usize)
    };
    if optional.len() < count_offset + 4 {
        return Some(PeHeaderSummary {
            format,
            signature: "invalid",
            reason: Some("PE optional header에 data directory 개수가 없습니다".to_string()),
        });
    }
    let directory_count = u32_le(&optional, count_offset);
    if directory_count <= 4 {
        return Some(PeHeaderSummary {
            format,
            signature: "absent",
            reason: None,
        });
    }
    let cert_offset = directories_offset + 4 * 8;
    if optional.len() < cert_offset + 8 {
        return Some(PeHeaderSummary {
            format,
            signature: "invalid",
            reason: Some("PE certificate directory가 optional header 범위를 벗어납니다".to_string()),
        });
    }
    let cert_file_offset = u64::from(u32_le(&optional, cert_offset));
    let cert_bytes = u64::from(u32_le(&optional, cert_offset + 4));
    if cert_file_offset == 0 && cert_bytes == 0 {
        return Some(PeHeaderSummary {
            format,
            signature: "absent",
            reason: None,
        });
    }
    let cert_end = cert_file_offset.saturating_add(cert_bytes);
    if cert_file_offset == 0 || cert_bytes == 0 || cert_end > prefix_bytes {
        return Some(PeHeaderSummary {
            format,
            signature: "invalid",
            reason: Some(
                "PE certificate table 범위가 appended ZIP prefix와 일치하지 않습니다".to_string(),
            ),
        });
    }
    Some(PeHeaderSummary {
        format,
        signature: "present",
        reason: Some("Authenticode certificate table이 있어 재패키징하지 않습니다".to_string()),
    })
}

pub fn inspect_nw_appended_zip(file_path: &Path) -> Option<NwAppendedZipInspection> {
    let mut file = File::open(file_path).ok()?;
    let size = file.metadata().ok()?.len();
    if size < 22 {
        return None;
    }
    let tail_bytes = size.min(MAX_EOCD_SEARCH) as usize;
    let tail_start = size - tail_bytes as u64;
    let tail = read_exact_at(&mut file, tail_start, tail_bytes).ok()?;
    let eocd_offset = find_eocd(&tail, tail_start)?;
    let eocd = read_exact_at(&mut file, eocd_offset, 22).ok()?;
    let disk = u16_le(&eocd, 4);
    let central_disk = u16_le(&eocd, 6);
    let disk_entries = u16_le(&eocd, 8);
    let entry_count = u16_le(&eocd, 10);
    let central_bytes = u64::from(u32_le(&eocd, 12));
    let stored_central_offset = u64::from(u32_le(&eocd, 16));

    if disk != 0 || central_disk != 0 || disk_entries != entry_count {
        return None;
    }
    if entry_count == 0xffff
        || central_bytes == 0xffff_ffff
        || stored_central_offset == 0xffff_ffff
    {
        return None;
    }
    if central_bytes > MAX_CENTRAL_DIRECTORY_BYTES || central_bytes > eocd_offset {
        return None;
    }
    let physical_central_offset = eocd_offset - central_bytes;
    let zip_offset_delta = physical_central_offset.checked_sub(stored_central_offset)?;

    let central = read_exact_at(&mut file, physical_central_offset, central_bytes as usize).ok()?;
    let mut cursor = 0usize;
    let mut minimum_local_offset = u64::MAX;

    for _ in 0..entry_count {
        if cursor + 46 > central.len() || u32_le(&central, cursor) != CENTRAL_SIGNATURE {
            return None;
        }
        let name_bytes = usize::from(u16_le(&central, cursor + 28));
        let extra_bytes = usize::from(u16_le(&central, cursor + 30));
        let comment_bytes = usize::from(u16_le(&central, cursor + 32));
        let stored_local_offset = u32_le(&central, cursor + 42);
        if stored_local_offset == 0xffff_ffff {
            return None;
        }
        let physical_local_offset = u64::from(stored_local_offset).checked_add(zip_offset_delta)?;
        if physical_local_offset.checked_add(4)? > physical_central_offset {
            return None;
        }
        let local_sig = read_exact_at(&mut file, physical_local_offset, 4).ok()?;
        if u32_le(&local_sig, 0) != LOCAL_SIGNATURE {
            return None;
        }
        minimum_local_offset = minimum_local_offset.min(physical_local_offset);
        cursor = cursor
            .checked_add(46)?
            .checked_add(name_bytes)?
            .checked_add(extra_bytes)?
            .checked_add(comment_bytes)?;
    }

    if cursor != central.len() || minimum_local_offset == u64::MAX || minimum_local_offset == 0 {
        return None;
    }
    let pe = inspect_pe_header(&mut file, minimum_local_offset)?;
    let prefix_sha256 = sha256_prefix(&mut file, minimum_local_offset).ok()?;
    Some(NwAppendedZipInspection {
        prefix_bytes: minimum_local_offset,
        prefix_sha256,
        zip_offset_delta,
        central_directory_offset: physical_central_offset,
        central_directory_bytes: central_bytes,
        eocd_offset,
        entry_count,
        pe_format: pe.format.to_string(),
        signature: pe.signature.to_string(),
        safe_to_repack: pe.signature == "absent",
        reason: pe.reason,
    })
}
