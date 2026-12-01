//! Self-extracting archive trailer format (`SCSETUP1`) for scrippiscrappa Windows installers and portable executables.

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

pub const MAGIC: &[u8; 8] = b"SCSETUP1";
pub const TRAILER_LEN: i64 = 8 + 4 + 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleManifest {
    pub app_name: String,
    pub version: String,
    pub install_dir_name: String,
    pub entry_exe: String,
    pub shortcut_name: String,
    pub uninstall_key: String,
    #[serde(default)]
    pub payload_id: String,
    #[serde(default)]
    pub total_files: usize,
    #[serde(default)]
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct AttachedBundle {
    pub manifest: BundleManifest,
    pub payload_offset: u64,
    pub payload_len: u64,
}

/// Packs `source_dir` into a self-extracting executable by appending a tar.gz payload,
/// JSON manifest, and `SCSETUP1` trailer onto `stub_path`.
pub fn pack_bundle(
    stub_path: &Path,
    source_dir: &Path,
    out_path: &Path,
    mut manifest: BundleManifest,
) -> io::Result<AttachedBundle> {
    let stub_bytes = fs::read(stub_path)?;

    let mut files = Vec::new();
    collect_files(source_dir, source_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let total_bytes: u64 = files
        .iter()
        .map(|(_, full)| fs::metadata(full).map(|m| m.len()).unwrap_or(0))
        .sum();
    manifest.total_files = files.len();
    manifest.total_bytes = total_bytes;

    let mut payload_buf = Vec::new();
    {
        let gz = GzEncoder::new(&mut payload_buf, Compression::default());
        let mut tar = tar::Builder::new(gz);
        for (rel, full) in &files {
            tar.append_path_with_name(full, rel)?;
        }
        let gz = tar.into_inner()?;
        gz.finish()?;
    }

    let payload_len = payload_buf.len() as u64;
    if manifest.payload_id.is_empty() {
        manifest.payload_id = format!("{:016x}", fnv1a64(&payload_buf));
    }

    let manifest_bytes =
        serde_json::to_vec(&manifest).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let manifest_len = u32::try_from(manifest_bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "manifest too large"))?;

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = File::create(out_path)?;
    out.write_all(&stub_bytes)?;
    let payload_offset = stub_bytes.len() as u64;
    out.write_all(&payload_buf)?;
    out.write_all(&manifest_bytes)?;
    out.write_all(&payload_len.to_le_bytes())?;
    out.write_all(&manifest_len.to_le_bytes())?;
    out.write_all(MAGIC)?;
    out.flush()?;

    Ok(AttachedBundle {
        manifest,
        payload_offset,
        payload_len,
    })
}

/// Reads the `SCSETUP1` trailer from an executable, if present.
pub fn read_attached_bundle(exe_path: &Path) -> io::Result<Option<AttachedBundle>> {
    let mut f = File::open(exe_path)?;
    let file_len = f.metadata()?.len();
    if file_len < TRAILER_LEN as u64 {
        return Ok(None);
    }

    f.seek(SeekFrom::End(-TRAILER_LEN))?;
    let mut trailer = [0u8; 20];
    f.read_exact(&mut trailer)?;
    if &trailer[12..20] != MAGIC {
        return Ok(None);
    }

    let payload_len = u64::from_le_bytes(trailer[0..8].try_into().unwrap());
    let manifest_len = u32::from_le_bytes(trailer[8..12].try_into().unwrap()) as u64;
    let total_appended = payload_len
        .checked_add(manifest_len)
        .and_then(|v| v.checked_add(TRAILER_LEN as u64))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt bundle lengths"))?;
    if total_appended > file_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "corrupt bundle offsets",
        ));
    }

    let payload_offset = file_len - total_appended;
    let manifest_offset = payload_offset + payload_len;
    f.seek(SeekFrom::Start(manifest_offset))?;
    let mut manifest_bytes = vec![0u8; manifest_len as usize];
    f.read_exact(&mut manifest_bytes)?;
    let manifest: BundleManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    Ok(Some(AttachedBundle {
        manifest,
        payload_offset,
        payload_len,
    }))
}

/// Extracts the embedded tar.gz payload safely into `dest_dir`, invoking `on_progress(done, total, name)`.
pub fn extract_bundle<F>(
    exe_path: &Path,
    bundle: &AttachedBundle,
    dest_dir: &Path,
    mut on_progress: F,
) -> io::Result<()>
where
    F: FnMut(usize, usize, &str),
{
    fs::create_dir_all(dest_dir)?;
    let mut f = File::open(exe_path)?;
    f.seek(SeekFrom::Start(bundle.payload_offset))?;
    let limited = f.take(bundle.payload_len);
    let gz = GzDecoder::new(limited);
    let mut archive = tar::Archive::new(gz);

    let total = bundle.manifest.total_files.max(1);
    let mut count = 0usize;

    for entry in archive.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsafe path in bundle: {}", rel.display()),
            ));
        }

        let target = dest_dir.join(&rel);
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&target)?;
        count += 1;
        let label = rel.to_string_lossy();
        on_progress(count.min(total), total, &label);
    }

    Ok(())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(io::Error::other)?
                .to_path_buf();
            out.push((rel, path));
        }
    }
    Ok(())
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_pack_read_and_extract() {
        let tmp =
            std::env::temp_dir().join(format!("scrippiscrappa-bundle-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("dst");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("hello.txt"), b"hello world").unwrap();
        fs::write(src.join("nested/sub.bin"), vec![42u8; 4096]).unwrap();

        let stub = tmp.join("stub.exe");
        fs::write(&stub, b"MZ-fake-stub-header").unwrap();
        let out = tmp.join("setup.exe");

        let manifest = BundleManifest {
            app_name: "scrippiscrappa".into(),
            version: "1.0.0".into(),
            install_dir_name: "scrippiscrappa".into(),
            entry_exe: "scrippiscrappa-desktop.exe".into(),
            shortcut_name: "scrippiscrappa".into(),
            uninstall_key: "scrippiscrappa".into(),
            payload_id: String::new(),
            total_files: 0,
            total_bytes: 0,
        };

        let packed = pack_bundle(&stub, &src, &out, manifest).unwrap();
        assert_eq!(packed.manifest.total_files, 2);

        let read = read_attached_bundle(&out).unwrap().unwrap();
        assert_eq!(read.manifest.app_name, "scrippiscrappa");
        assert_eq!(read.manifest.total_files, 2);
        assert_eq!(read.payload_len, packed.payload_len);

        let mut seen = 0usize;
        extract_bundle(&out, &read, &dst, |_, _, _| seen += 1).unwrap();
        assert_eq!(seen, 2);
        assert_eq!(fs::read(dst.join("hello.txt")).unwrap(), b"hello world");
        assert_eq!(
            fs::read(dst.join("nested/sub.bin")).unwrap(),
            vec![42u8; 4096]
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
