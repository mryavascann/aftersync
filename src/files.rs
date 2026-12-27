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

/// The first block of a log, and of what is written to one that was opened from the pool, holds nothing of the machine's.
pub const HEAD: u64 = 4096;

/// Where the log ends here and how much of it the pool has, in bytes of the log.
pub fn found(directory: &Path) -> anyhow::Result<(u64, u64)> {
    let (own, pushed) = marks(directory)?;
    Ok((written(directory, own)?, pushed.max(own.saturating_add(HEAD))))
}

/// Where this server's own part of the log begins, and how much of the log the storage server has marked as in the pool.
fn marks(directory: &Path) -> anyhow::Result<(u64, u64)> {
    let own = read(&directory.join("layer"))?.and_then(|record| begins(&record)).unwrap_or(0);
    let pushed = read(&directory.join("pushed"))?.and_then(|mark| through(&mark)).unwrap_or(0);
    Ok((own, pushed))
}

/// Whether the pool has some of a layer, as far as its files say. That it was opened from the pool says so as well, unless it
/// is one whose record we left ([`without_files`]).
pub fn is_begun(directory: &Path, ours: bool) -> anyhow::Result<bool> {
    let (own, pushed) = marks(directory)?;
    Ok(pushed > own.saturating_add(HEAD) || (own > 0 && !ours))
}

/// A log is a row of files of one size, named by number and made full size at once: what was written ends where the last
/// one's data ends. What is in the files before `own` was read back from the pool.
fn written(directory: &Path, own: u64) -> anyhow::Result<u64> {
    let mut ordinals = ordinals(directory)?;
    ordinals.sort_unstable();
    for ordinal in ordinals.into_iter().rev() {
        let at = directory.join(ordinal.to_string());
        let file = match File::open(&at) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| at.display().to_string()),
        };
        let size = file.metadata()?.len();
        if ordinal * size >= own
            && let Some(data) = data_end(&file, size)?
        {
            return Ok(ordinal * size + data);
        }
    }
    Ok(0)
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

fn read(file: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match std::fs::read(file) {
        Ok(what) => Ok(Some(what)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| file.display().to_string()),
    }
}

/// Where this server's own part of a log begins, by the layer's record: 0, or behind all that the pool had when the layer was
/// opened from there, or behind what was dropped here since. None when it is not a record we know.
pub fn begins(record: &[u8]) -> Option<u64> {
    let from = record.get(24..32)?.try_into().ok()?;
    record.starts_with(b"VXLL\x01\0").then(|| u64::from_le_bytes(from))
}

/// The record to leave of a layer whose files are taken away, when nothing is known to be in the pool of it: this server's own
/// part begins behind the first so many `files`. Then virtax reads what the pool has, be it nothing, some of it or all, and
/// does not look here for what is gone. None when the record says so already.
pub fn without_files(record: &[u8], files: u64) -> Option<Vec<u8>> {
    let (body, sum) = record.split_at_checked(record.len().checked_sub(4)?)?;
    let segment = u64::from_le_bytes(body.get(8..16)?.try_into().ok()?);
    let own = files.checked_mul(segment)?;
    if begins(record)? >= own || crc32c(body).to_le_bytes() != sum {
        return None;
    }
    let mut body = body.to_vec();
    body[24..32].copy_from_slice(&own.to_le_bytes());
    let sum = crc32c(&body);
    Some([body, sum.to_le_bytes().to_vec()].concat())
}

/// The sum virtax's records end with.
fn crc32c(bytes: &[u8]) -> u32 {
    let step = |sum: u32, _| (sum >> 1) ^ (0x82f6_3b78 & (sum & 1).wrapping_neg());
    !bytes.iter().fold(!0, |sum, byte| (0..8).fold(sum ^ u32::from(*byte), step))
}

/// The names of the directories of the layers that are here.
pub fn layers(layers: &Path) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for layer in std::fs::read_dir(layers).with_context(|| layers.display().to_string())? {
        // The storage server's own corners are named as no layer is.
        names.extend(layer?.file_name().into_string().ok().filter(|name| !name.starts_with('%')));
    }
    names.sort();
    Ok(names)
}

/// The number of the last file of a log that is here.
pub fn last(directory: &Path) -> anyhow::Result<Option<u64>> {
    Ok(ordinals(directory)?.into_iter().max())
}

fn ordinals(directory: &Path) -> anyhow::Result<Vec<u64>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| directory.display().to_string()),
    };
    let mut ordinals = Vec::new();
    for entry in entries {
        ordinals.extend(entry?.file_name().to_str().and_then(|name| name.parse::<u64>().ok()));
    }
    Ok(ordinals)
}

/// How much of the log the pool has, by what the storage server's own mark says; None when it is not a mark we know.
pub fn through(mark: &[u8]) -> Option<u64> {
    let through = mark.get(16..24)?.try_into().ok()?;
    mark.starts_with(b"VXPU\x01\0\0\0").then(|| u64::from_le_bytes(through))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::FileExt;

    use super::*;

    #[test]
    fn a_log_ends_where_the_data_of_its_last_file_ends() {
        let at = std::env::temp_dir().join(format!("aftersync-files-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        assert_eq!(found(&at.join("none")).unwrap(), (0, HEAD));
        for ordinal in 0..3 {
            File::create(at.join(ordinal.to_string())).unwrap().set_len(1 << 20).unwrap();
        }
        assert_eq!(found(&at).unwrap(), (0, HEAD));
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
            [b"VXPU\x01\0\0\0tagtagta".as_slice(), &7777u64.to_le_bytes(), &[0; 64]].concat(),
        )
        .unwrap();
        assert_eq!(found(&at).unwrap().1, 7777);

        // Opened from the pool, with two files of it read back.
        std::fs::write(at.join("layer"), record(2 << 20)).unwrap();
        assert_eq!(found(&at).unwrap(), (0, (2 << 20) + HEAD));
        write(2, 4096);
        assert_eq!(found(&at).unwrap(), ((2 << 20) + 8192, (2 << 20) + HEAD));
        std::fs::remove_dir_all(&at).unwrap();
    }

    /// A record as virtax 0.1.18 writes it.
    pub fn record(own: u64) -> Vec<u8> {
        let mut record = b"VXLL\x01\0\x05\0".to_vec();
        for number in [SEGMENT, 4 << 20, own] {
            record.extend(number.to_le_bytes());
        }
        record.extend(b"lyr_a");
        record.extend(crc32c(&record).to_le_bytes());
        record
    }

    #[test]
    fn a_record_without_its_files_says_that_what_was_in_them_is_not_here() {
        assert_eq!(crc32c(b"123456789"), 0xe306_9283, "as the sum's own standard has it");
        assert_eq!(without_files(&record(0), 1), Some(record(SEGMENT)));
        assert_eq!(without_files(&record(0), 0), None);
        assert_eq!(without_files(&record(SEGMENT), 1), None, "it was left by us before");
        assert_eq!(without_files(&record(SEGMENT), 3), Some(record(3 * SEGMENT)));
        assert_eq!(without_files(&record(u64::MAX), 3), None, "all of it is in the pool");
        let mut torn = record(0);
        torn[33] = b'x';
        assert_eq!(without_files(&torn, 1), None, "no sum of ours makes it whole");
        assert_eq!(without_files(b"VXL", 1), None);
    }

    #[test]
    fn whether_the_pool_has_some_of_a_layer_is_read_from_its_marks() {
        let at = std::env::temp_dir().join(format!("aftersync-begun-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let pushed = |through: u64| {
            let mark = [b"VXPU\x01\0\0\0tagtagta".as_slice(), &through.to_le_bytes(), &[0; 64]].concat();
            std::fs::write(at.join("pushed"), mark).unwrap();
        };
        let begun = || [true, false].map(|ours| is_begun(&at, ours).unwrap());
        assert_eq!(begun(), [false, false]);
        pushed(HEAD);
        assert_eq!(begun(), [false, false], "an empty log has a first block");
        pushed(HEAD + 512);
        assert_eq!(begun(), [true, true]);
        std::fs::write(at.join("layer"), record(SEGMENT)).unwrap();
        assert_eq!(begun(), [false, true], "the pool had it before, or it is a record we left");
        pushed(SEGMENT + 8192);
        assert_eq!(begun(), [true, true]);
        std::fs::write(at.join("layer"), record(u64::MAX)).unwrap();
        assert_eq!(found(&at).unwrap(), (0, u64::MAX), "all of it is in the pool");
        std::fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_name_is_spelled_as_the_storage_server_spells_it() {
        assert_eq!(spelled("dsk_4f-a.18f3"), "dsk_4f-a%2e18f3");
    }
}
