//! Whether the virtax that is here writes what we read in the way we read it. Asked before aftersync is put on a server, and
//! after virtax was changed: a gate that waits for something it cannot see would hold a machine's words for good.
use std::path::Path;

use anyhow::{Context, bail, ensure};

use crate::files;
use crate::keep::Places;
use crate::virtax::{Disks, Machines};

/// What was looked at, or what does not fit.
pub fn check(places: &Places) -> anyhow::Result<String> {
    let (machines, disks) = (places.machines()?, places.listing()?);
    fits(&machines, &disks, &places.layers)?;
    let live = disks.values().flatten().filter(|layer| layer.live).count();
    Ok(format!("{} machines, {} disks, {live} layers that are written", machines.len(), disks.len()))
}

fn fits(machines: &Machines, disks: &Disks, layers: &Path) -> anyhow::Result<()> {
    for (name, machine) in machines {
        for volume in &machine.volumes {
            let disk =
                disks.get(volume).with_context(|| format!("{name} has the disk {volume}, and no list has it"))?;
            ensure!(disk.iter().any(|layer| layer.live), "{name} writes to {volume}, and no layer of it is live");
        }
    }
    for layer in disks.values().flatten().filter(|layer| layer.live) {
        let at = files::directory(layers, &layer.name);
        if at.exists() {
            log(&at).with_context(|| at.display().to_string())?;
        }
    }
    Ok(())
}

/// A layer's log: files of 64 MiB named by number, and in `pushed` how much of it the pool has.
fn log(at: &Path) -> anyhow::Result<()> {
    let mut files = 0;
    for file in std::fs::read_dir(at)? {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.parse::<u64>().is_ok() {
            let size = file.metadata()?.len();
            ensure!(size == files::SEGMENT, "{name} has {size} bytes, where {} were expected", files::SEGMENT);
            files += 1;
        }
    }
    ensure!(files > 0, "there is no file of a log in it");
    if let Ok(record) = std::fs::read(at.join("layer"))
        && files::begins(&record).is_none()
    {
        bail!("`layer` does not say in a way we know where this server's own part of the log begins");
    }
    if let Ok(mark) = std::fs::read(at.join("pushed"))
        && files::through(&mark).is_none()
    {
        bail!("`pushed` does not say in a way we know how much the pool has");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::virtax::{Layer, Machine};

    #[test]
    fn a_virtax_that_writes_in_another_way_is_told_from_one_that_writes_as_we_read() {
        let layers = std::env::temp_dir().join(format!("aftersync-check-{}", std::process::id()));
        let at = layers.join("dsk_a%2e1f");
        std::fs::create_dir_all(&at).unwrap();
        let machine = Machine { taps: vec!["virtax-x1".to_owned()], volumes: vec!["dsk_a".to_owned()] };
        let machines = Machines::from([("mch_1".to_owned(), machine)]);
        let disk =
            |live| Disks::from([("dsk_a".to_owned(), vec![Layer { name: "dsk_a.1f".to_owned(), live, whole: false }])]);
        let said = |disks: &Disks| fits(&machines, disks, &layers).map_err(|error| format!("{error:#}"));

        assert!(said(&Disks::new()).unwrap_err().contains("no list has it"));
        assert!(said(&disk(false)).unwrap_err().contains("no layer of it is live"));
        assert!(said(&disk(true)).unwrap_err().contains("no file of a log"));
        File::create(at.join("0")).unwrap().set_len(files::SEGMENT).unwrap();
        said(&disk(true)).unwrap();
        std::fs::write(at.join("pushed"), [b"VXPU\x01\0\0\0tagtagta".as_slice(), &[0; 8]].concat()).unwrap();
        said(&disk(true)).unwrap();
        std::fs::write(at.join("pushed"), b"VXPV and so on and so on and so on").unwrap();
        assert!(said(&disk(true)).unwrap_err().contains("`pushed`"));
        std::fs::remove_file(at.join("pushed")).unwrap();
        File::create(at.join("1")).unwrap().set_len(1 << 20).unwrap();
        assert!(said(&disk(true)).unwrap_err().contains("bytes"));
        std::fs::remove_dir_all(&layers).unwrap();
    }
}
