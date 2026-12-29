use super::{AppPaths, Cancellation, Result, Summary, TransferError, database, migrations};
use crate::{content, filesystem};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = "wdrop-backup.json";
const MAX_MANIFEST: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    schema: u32,
    summary: Summary,
    entries: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Entry {
    bytes: u64,
    digest: String,
}

fn transfer(
    mut input: impl Read,
    mut output: impl Write,
    expected: u64,
    cancel: &Cancellation,
) -> Result<Entry> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut bytes = 0u64;
    loop {
        cancel.check()?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or(TransferError::InvalidArchive)?;
        if bytes > expected {
            return Err(TransferError::InvalidArchive);
        }
        digest.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    if bytes != expected {
        return Err(TransferError::InvalidArchive);
    }
    let digest = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(Entry { bytes, digest })
}

pub(super) struct Source<'a> {
    pub paths: &'a AppPaths,
    pub database: PathBuf,
    pub items: u64,
    pub hashes: Vec<String>,
    pub cancel: &'a Cancellation,
}

impl Source<'_> {
    pub fn write(&self, output: impl Write) -> Result<()> {
        let mut writer = ZipWriter::new_stream(output).set_auto_large_file();
        let mut manifest = Manifest {
            format: 1,
            schema: migrations::LATEST,
            summary: Summary {
                created: Utc::now(),
                items: self.items,
                bytes: 0,
            },
            entries: BTreeMap::new(),
        };
        let mut files = vec![("wdrop.sqlite".to_owned(), self.database.clone())];
        for hash in &self.hashes {
            let path = content::blob_path(&self.paths.root, hash)?;
            files.push((format!("blobs/{}/{hash}", &hash[..2]), path));
        }
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        while let Some((name, path)) = files.pop() {
            self.cancel.check()?;
            let meta = path.symlink_metadata()?;
            if meta.is_dir() {
                let directory = format!("{name}/");
                writer.add_directory(&directory, SimpleFileOptions::default())?;
                manifest.entries.insert(
                    directory,
                    Entry {
                        bytes: 0,
                        digest: String::new(),
                    },
                );
                for child in fs::read_dir(&path)? {
                    let child = child?;
                    let part = child
                        .file_name()
                        .into_string()
                        .map_err(|_| TransferError::InvalidStore)?;
                    if !valid_part(&part) {
                        return Err(TransferError::InvalidStore);
                    }
                    files.push((format!("{name}/{part}"), child.path()));
                }
            } else if meta.is_file() {
                #[cfg(unix)]
                let options = {
                    use std::os::unix::fs::PermissionsExt;
                    options.unix_permissions(meta.permissions().mode() & 0o700)
                };
                writer.start_file(&name, options.large_file(meta.len() >= u32::MAX as u64))?;
                let entry = transfer(File::open(path)?, &mut writer, meta.len(), self.cancel)?;
                manifest.summary.bytes += entry.bytes;
                manifest.entries.insert(name, entry);
            } else {
                return Err(TransferError::InvalidStore);
            }
        }
        let serialized = serde_json::to_vec(&manifest)?;
        if serialized.len() as u64 > MAX_MANIFEST {
            return Err(TransferError::InvalidArchive);
        }
        writer.start_file(MANIFEST, options)?;
        writer.write_all(&serialized)?;
        writer.finish()?;
        Ok(())
    }
}

fn valid_part(part: &str) -> bool {
    !matches!(part, "" | "." | "..") && !part.contains(['\\', ':', '\0'])
}

fn blob_name(name: &str) -> Result<&str> {
    let mut parts = name.trim_end_matches('/').split('/');
    let (Some("blobs"), Some(prefix), Some(hash)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(TransferError::InvalidArchive);
    };
    if hash.len() != 64
        || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        || prefix != &hash[..2]
        || !parts.all(valid_part)
    {
        return Err(TransferError::InvalidArchive);
    }
    Ok(hash)
}

pub(super) fn extract(file: File, root: &Path, cancel: &Cancellation) -> Result<Summary> {
    let mut archive = ZipArchive::new(file)?;
    let mut manifest: Manifest = {
        let entry = archive.by_name(MANIFEST)?;
        if entry.size() > MAX_MANIFEST || !entry.is_file() {
            return Err(TransferError::InvalidArchive);
        }
        serde_json::from_reader(entry.take(MAX_MANIFEST + 1))?
    };
    if manifest.format != 1
        || manifest.schema != migrations::LATEST
        || archive.len() != manifest.entries.len() + 1
    {
        return Err(TransferError::InvalidArchive);
    }
    let mut bytes = 0u64;
    let mut blobs = BTreeSet::new();
    let source = root.join("incoming.sqlite");
    for index in 0..archive.len() {
        cancel.check()?;
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.into_owned();
        if name == MANIFEST {
            continue;
        }
        let expected = manifest
            .entries
            .remove(&name)
            .ok_or(TransferError::InvalidArchive)?;
        if entry.enclosed_name().is_none() || entry.is_symlink() || entry.size() != expected.bytes {
            return Err(TransferError::InvalidArchive);
        }
        let destination = if name == "wdrop.sqlite" {
            source.clone()
        } else {
            blobs.insert(blob_name(&name)?.to_owned());
            root.join(&name)
        };
        if entry.is_dir() {
            if expected.bytes != 0 || !expected.digest.is_empty() {
                return Err(TransferError::InvalidArchive);
            }
            filesystem::pending::create_private_dir(&destination)?;
            continue;
        }
        bytes = bytes
            .checked_add(expected.bytes)
            .ok_or(TransferError::InvalidArchive)?;
        if bytes > manifest.summary.bytes {
            return Err(TransferError::InvalidArchive);
        }
        filesystem::pending::create_private_dir(
            destination.parent().ok_or(TransferError::InvalidArchive)?,
        )?;
        let mut output = File::create_new(&destination)?;
        if transfer(&mut entry, &mut output, expected.bytes, cancel)? != expected {
            return Err(TransferError::InvalidArchive);
        }
        #[cfg(unix)]
        if entry.unix_mode().is_some_and(|mode| mode & 0o100 != 0) && destination != source {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        output.sync_all()?;
    }
    if bytes != manifest.summary.bytes || !manifest.entries.is_empty() || !source.is_file() {
        return Err(TransferError::InvalidArchive);
    }
    let (items, hashes) = database::portable(&source, &root.join("wdrop.sqlite"))?;
    fs::remove_file(source)?;
    if items != manifest.summary.items || !hashes.into_iter().eq(blobs) {
        return Err(TransferError::InvalidArchive);
    }
    Ok(manifest.summary)
}
