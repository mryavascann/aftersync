//! What a layer's own files say, for what was written before we could see it being written.
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use anyhow::Context;

/// The size of each file of a log.
pub const SEGMENT: u64 = 64 << 20;

/// How the storage server spells a layer's name as a directory's.
pub fn spelled(layer: &str) -> String {
    layer
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02x}")
            }
        })
        .collect()
}

pub fn directory(layers: &Path, layer: &str) -> PathBuf {
    layers.join(spelled(layer))
}

/// Where the log ends here and how much of it the pool has, in bytes of the log. A layer without files has 0 of each.
pub fn found(directory: &Path) -> anyhow::Result<(u64, u64)> {
    Ok((written(directory)?, pushed(directory)?))
}

/// A log is a row of files of one size, named by number and made full size at once: what was written ends where the last
/// one's data ends.
fn written(directory: &Path) -> anyhow::Result<u64> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error).with_context(|| directory.display().to_string()),
    };
    let mut end = 0;
    for entry in entries {
        let entry = entry?;
        let Some(ordinal) = entry.file_name().to_str().and_then(|name| name.parse::<u64>().ok()) else {
            continue;
        };
        let file = match File::open(entry.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| entry.path().display().to_string()),
        };
        let size = file.metadata()?.len();
        if let Some(data) = data_end(&file, size)? {
            end = end.max(ordinal * size + data);
        }
    }
    Ok(end)
}

fn data_end(file: &File, size: u64) -> anyhow::Result<Option<u64>> {
    let seek = |from: u64, what| {
        // SAFETY: a plain call on a descriptor that is ours.
        let at = unsafe { libc::lseek(file.as_raw_fd(), from as libc::off_t, what) };
        match at {
            0.. => Ok(Some(at as u64)),
            _ => match std::io::Error::last_os_error() {
                error if error.raw_os_error() == Some(libc::ENXIO) => Ok(None),
                error => Err(error),
            },
        }
    };
    let mut end = None;
    let mut from = 0;
    while from < size {
        let Some(data) = seek(from, libc::SEEK_DATA)? else {
            break;
        };
        from = seek(data, libc::SEEK_HOLE)?.unwrap_or(size);
        end = Some(from);
    }
    Ok(end)
}

fn pushed(directory: &Path) -> anyhow::Result<u64> {
    let mark = match std::fs::read(directory.join("pushed")) {
        Ok(mark) => mark,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error).with_context(|| directory.display().to_string()),
    };
    Ok(through(&mark).unwrap_or(0))
}

/// How much of the log the pool has, by what the storage server's own mark says; None when it is not a mark we know.
pub fn through(mark: &[u8]) -> Option<u64> {
    let through = mark.get(16..24)?.try_into().ok()?;
    mark.starts_with(b"VXPU\x01\0\0\0").then(|| u64::from_le_bytes(through))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::FileExt;

    use super::*;

    #[test]
    fn a_log_ends_where_the_data_of_its_last_file_ends() {
        let at = std::env::temp_dir().join(format!("aftersync-files-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        assert_eq!(found(&at.join("none")).unwrap(), (0, 0));
        for ordinal in 0..3 {
            File::create(at.join(ordinal.to_string())).unwrap().set_len(1 << 20).unwrap();
        }
        std::fs::write(at.join("layer"), [1; 4096]).unwrap();
        assert_eq!(found(&at).unwrap(), (0, 0));
        let write = |ordinal: u64, offset| {
            File::options()
                .write(true)
                .open(at.join(ordinal.to_string()))
                .unwrap()
                .write_all_at(&[1; 4096], offset)
                .unwrap()
        };
        write(0, (1 << 20) - 4096);
        write(1, 0);
        write(1, 16384);
        assert_eq!(found(&at).unwrap().0, (1 << 20) + 20480);
        std::fs::write(
            at.join("pushed"),
            [b"VXPU\x01\0\0\0tagtagta".as_slice(), &77u64.to_le_bytes(), &[0; 64]].concat(),
        )
        .unwrap();
        assert_eq!(found(&at).unwrap().1, 77);
        std::fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_name_is_spelled_as_the_storage_server_spells_it() {
        assert_eq!(spelled("dsk_4f-a.18f3"), "dsk_4f-a%2e18f3");
    }
}
