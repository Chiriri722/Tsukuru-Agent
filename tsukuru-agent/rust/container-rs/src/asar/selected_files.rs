//! A read-only view of inspected ASAR files for compact translation packs.
use super::{
    assess_asar_entry, build_header_lookup, read_asar_header, AsarEntryAssessment, AsarHeaderEntry,
};
use crate::archive_policy::is_unsafe_archive_entry;
use crate::types::ContainerInfo;
use core_policy_rs::path_safety::{find_linked_path_component, is_symlink_or_reparse};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub struct SelectedFiles<'a> {
    path: &'a Path,
    archive: File,
    data_start: u64,
    archive_size: u64,
    inspected: HashSet<&'a str>,
    header: HashMap<String, AsarHeaderEntry>,
}

impl<'a> SelectedFiles<'a> {
    pub fn open(info: &'a ContainerInfo) -> Result<Self, String> {
        let archive = info.archive.as_ref().ok_or("ASAR 경로가 없습니다")?;
        let path = Path::new(info.archive_path.as_deref().ok_or("ASAR 경로가 없습니다")?);
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file()
            || is_symlink_or_reparse(&meta)
            || find_linked_path_component(path)
                .map_err(|e| e.to_string())?
                .is_some()
        {
            return Err(format!(
                "ASAR 경로가 일반 파일이 아닙니다: {}",
                path.display()
            ));
        }
        let parsed = read_asar_header(path, meta.len())?;
        Ok(Self {
            path,
            archive: File::open(path).map_err(|e| e.to_string())?,
            data_start: parsed.data_start,
            archive_size: meta.len(),
            inspected: archive.file_entries.iter().map(String::as_str).collect(),
            header: build_header_lookup(&parsed)?,
        })
    }

    fn entry(&self, relative: &str) -> Result<(u64, u64, bool), String> {
        if is_unsafe_archive_entry(relative)
            || relative.contains('\\')
            || !self.inspected.contains(relative)
        {
            return Err("ASAR에서 추출 입력을 찾지 못했습니다".into());
        }
        let node = self
            .header
            .get(relative)
            .ok_or("ASAR에서 추출 입력을 찾지 못했습니다")?;
        let AsarHeaderEntry::File {
            offset: Some(offset),
            ..
        } = node
        else {
            return Err(format!(
                "유효하지 않은 ASAR 파일 메타데이터입니다: {relative}"
            ));
        };
        match assess_asar_entry(
            self.path,
            relative,
            node,
            self.data_start,
            self.archive_size,
        ) {
            AsarEntryAssessment::File { size, unpacked } => Ok((size, *offset, unpacked)),
            _ => Err(format!(
                "유효하지 않은 ASAR 파일 메타데이터입니다: {relative}"
            )),
        }
    }

    pub fn size(&self, relative: &str) -> Result<u64, String> {
        self.entry(relative).map(|(size, _, _)| size)
    }

    pub fn copy_to(&mut self, relative: &str, writer: &mut impl Write) -> Result<(), String> {
        let (size, offset, unpacked) = self.entry(relative)?;
        let copied = if unpacked {
            let mut root = self.path.as_os_str().to_owned();
            root.push(".unpacked");
            let file = File::open(Path::new(&root).join(relative)).map_err(|e| e.to_string())?;
            io::copy(&mut file.take(size), writer)
        } else {
            self.archive
                .seek(SeekFrom::Start(self.data_start + offset))
                .map_err(|e| e.to_string())?;
            io::copy(&mut (&mut self.archive).take(size), writer)
        }
        .map_err(|e| e.to_string())?;
        if copied != size {
            return Err("ASAR 파일 추출 중 예기치 않은 EOF가 발생했습니다".into());
        }
        Ok(())
    }
}
