//! After the server died without warning: what a disk's layer has here may be shorter than what the pool has, and virtax before
//! 0.1.21 opens the one that is here, unless the pool has a later file of it. All that a machine was let say is in the pool, so
//! the layers that were open are opened from there. A newer virtax finds out itself which copy it may read, and nothing is moved.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::files;

/// How a layer that is not whole in the pool stands on this server's own disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Here {
    /// It may be short: it is still written, or was not synced. As far as we know the pool has nothing of it.
    Open,
    /// As one that is open, but frozen, and it has so many files at most: nothing is written to it once the server has died.
    Frozen(u64),
    /// It may be short as well, and the pool has the start of it.
    Begun,
    /// Frozen, and synced since: all of it is here, whatever the pool has.
    Synced,
    /// Something was said that hangs on what only this server has of it, and nobody brings that to the pool: its machine does
    /// not run.
    Left,
}

impl Here {
    pub fn may_be_short(self) -> bool {
        matches!(self, Self::Open | Self::Frozen(_) | Self::Begun)
    }
}

/// What has to be known after the server died. It is on the disk before a machine is let say anything that hangs on it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The boot the layers were open in.
    pub boot: String,
    /// By the names of their directories.
    pub layers: BTreeMap<String, Here>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mended {
    /// Virtax may open what is here: the storage server was only started again, or the server was shut down in order.
    Nothing(&'static str),
    /// These were set aside, so that they are read from the pool.
    SetAside(Vec<String>),
}

/// Why nothing is set aside while [`Home::is_loose`].
pub const LOOSE: &str = "replies left without a gate, and what is here may be all there is of what they stand for";

/// Why nothing is set aside where virtax finds that out itself: it reads what is here where the pool has less.
pub const FINDS_OUT: &str =
    "after a death this virtax finds out itself which of its own copies it may read, and none is set aside";
/// What to do when all that the storage server had here is lost.
const GONE: &str = "https://github.com/mryavascann/aftersync#when-the-storage-servers-directory-is-gone";

/// Why nothing is set aside from under a storage server that runs: aftersync was away as the server came up.
pub const AT_WORK: &str = "the storage server is at work already, with what is here";

/// How the storage server stands as aftersync looks at what is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    /// It runs already.
    AtWork,
    /// It is about to start, and opens what is here although the pool may have more of it.
    Trusts,
    /// It is about to start, and finds out itself whether what is here may be read.
    FindsOut,
}

impl Storage {
    /// The first release that finds it out.
    const SINCE: [u64; 3] = [0, 1, 21];

    /// One that is about to start, by the record that virtax's installer writes once a release is in place: its first line is
    /// the version. One that cannot be read is taken for one that trusts: setting aside loses nothing that was said.
    pub fn of(record: &str) -> Self {
        let version = record.lines().next().unwrap_or_default().trim();
        let numbers: Result<Vec<u64>, _> = version.trim_start_matches('v').split('.').map(str::parse).collect();
        match numbers {
            Ok(numbers) if numbers.len() == 3 && numbers[..] >= Self::SINCE[..] => Self::FindsOut,
            _ => Self::Trusts,
        }
    }
}

pub fn boot() -> anyhow::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim().to_owned())
}

/// Where the state is kept.
#[derive(Clone, Debug)]
pub struct Home(PathBuf);

impl Home {
    pub fn new(at: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(at).with_context(|| at.display().to_string())?;
        Ok(Self(at.to_owned()))
    }

    pub fn state(&self) -> anyhow::Result<Option<State>> {
        match std::fs::read(self.0.join("open.json")) {
            Ok(state) => Ok(Some(serde_json::from_slice(&state).context("what was open")?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).context("what was open"),
        }
    }

    /// Returns once it is on the disk.
    pub fn keep(&self, state: &State) -> anyhow::Result<()> {
        let new = self.0.join("open.json.new");
        let mut file = File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(state)?)?;
        file.sync_all()?;
        std::fs::rename(&new, self.0.join("open.json"))?;
        self.sync()
    }

    fn sync(&self) -> anyhow::Result<()> {
        Ok(File::open(&self.0)?.sync_all()?)
    }

    /// Notes that a machine may have said what hangs on writes that only this server has: it speaks without a gate, or did.
    /// Then the copies here are not set aside after a power cut, for more may be in them than in the pool.
    pub fn loosen(&self) -> anyhow::Result<()> {
        if self.is_loose() {
            return Ok(());
        }
        let note = || {
            File::create(self.0.join("loose"))?.sync_all()?;
            self.sync()
        };
        note().context("the note `loose`")
    }

    /// What cannot be noted does not keep the gates from being made, nor from being taken away.
    pub fn loosen_or_say(&self) {
        if let Err(error) = self.loosen() {
            eprintln!(
                "it is not noted that replies leave without a gate, and a power cut is mended as if none had: {error:#}"
            );
        }
    }

    /// What was open, unless the server died since and it is not mended.
    pub fn mended(&self, boot: &str) -> anyhow::Result<State> {
        let before = self.state()?.unwrap_or_default();
        ensure!(
            before.boot == boot || before.layers.is_empty(),
            "the server died, and what was open then is not mended: `aftersync mend` has to run before the storage server starts"
        );
        Ok(before)
    }

    /// As aftersync begins. Before all is mended it does not, and notes nothing: [`Home::mend`] goes by what was noted when the
    /// server died. With no gates `standing`, machines may have spoken without one.
    pub fn begin(&self, boot: &str, standing: bool) -> anyhow::Result<()> {
        self.mended(boot)?;
        if !standing {
            self.loosen_or_say();
        }
        Ok(())
    }

    pub fn is_loose(&self) -> bool {
        self.0.join("loose").exists()
    }

    /// Notes that every gate stands, and all that was said before they did is in the pool.
    pub fn tighten(&self) -> anyhow::Result<()> {
        self.remove("loose")
    }

    /// Notes that the server's owner wants no gates. Our unit does not start while the note is there.
    pub fn off(&self) -> anyhow::Result<()> {
        let note = || {
            File::create(self.0.join("off"))?.sync_all()?;
            self.sync()
        };
        note().context("the note `off`")
    }

    pub fn on(&self) -> anyhow::Result<()> {
        self.remove("off")
    }

    /// Notes that all is on this server's disk: the storage server has ended in this boot, and what it wrote is synced.
    /// With the storage server `at_work` that would not be true for long.
    pub fn close(&self, layers: &Path, boot: &str, at_work: bool) -> anyhow::Result<()> {
        ensure!(!at_work, "the storage server is at work: nothing is noted");
        let disk = File::open(layers).with_context(|| layers.display().to_string())?;
        // SAFETY: the descriptor is ours and open.
        ensure!(
            unsafe { libc::syncfs(disk.as_raw_fd()) } == 0,
            "sync {}: {}",
            layers.display(),
            std::io::Error::last_os_error()
        );
        let mut note = File::create(self.0.join("closed"))?;
        note.write_all(boot.as_bytes())?;
        note.sync_all()?;
        self.sync()
    }

    /// Before the storage server starts: sets aside what may be short, unless `storage` is at work or finds that out itself.
    /// Run twice, it does the same as once.
    pub fn mend(&self, layers: &Path, boot: &str, storage: Storage) -> anyhow::Result<Mended> {
        let Some(mut state) = self.state()? else {
            self.reopen()?;
            return Ok(Mended::Nothing("nothing was open"));
        };
        if state.boot == boot {
            self.reopen()?;
            return Ok(Mended::Nothing("the server has not been down"));
        }
        let mended = self.set_aside(layers, &mut state, storage)?;
        boot.clone_into(&mut state.boot);
        // No gate stands after a start. This comes before the note that all is mended.
        match self.loosen().and_then(|()| self.keep(&state)).and_then(|()| self.reopen()) {
            // The storage server may start all the same. Aftersync does not begin over it, and says why.
            Err(error) if matches!(mended, Mended::Nothing(why) if why != AT_WORK) => {
                eprintln!("this could not be noted: {error:#}");
            }
            noted => noted?,
        }
        Ok(mended)
    }

    /// The layers may be written again: what was noted of the last shutdown holds no more.
    fn reopen(&self) -> anyhow::Result<()> {
        self.remove("closed")
    }

    fn remove(&self, note: &str) -> anyhow::Result<()> {
        match std::fs::remove_file(self.0.join(note)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error).with_context(|| format!("the note `{note}`"))
            }
            _ => self.sync(),
        }
    }

    fn set_aside(&self, layers: &Path, state: &mut State, storage: Storage) -> anyhow::Result<Mended> {
        let closed = std::fs::read(self.0.join("closed")).is_ok_and(|boot| boot == state.boot.as_bytes());
        Ok(if closed {
            Mended::Nothing("the server was shut down in order")
        } else if storage == Storage::AtWork {
            Mended::Nothing(AT_WORK)
        } else if self.is_loose() {
            Mended::Nothing(LOOSE)
        } else if state.layers.is_empty() && !layers.exists() {
            Mended::Nothing("nothing was open")
        } else {
            ensure!(
                layers.is_dir(),
                "{} is not there, and {} layers were open in it when the server died. Is its disk mounted? If it is lost, \
                 this says how to go on from the pool: {GONE}",
                layers.display(),
                state.layers.len()
            );
            if storage == Storage::FindsOut {
                return Ok(Mended::Nothing(FINDS_OUT));
            }
            match self.move_short_ones(layers, state)? {
                none if none.is_empty() => {
                    Mended::Nothing("the server died, and nothing is left here of what was being written")
                }
                some => Mended::SetAside(some),
            }
        })
    }

    fn move_short_ones(&self, layers: &Path, state: &mut State) -> anyhow::Result<Vec<String>> {
        // Beside the layers and so on the same disk: a layer is moved at once or not at all, however large it is.
        let aside = aside(layers).join(&state.boot);
        put_records_back(&aside, layers)?;
        let noted = std::fs::metadata(self.0.join("open.json"))?.modified()?;
        let mut moved = Vec::new();
        for name in files::layers(layers)? {
            let layer = layers.join(&name);
            let here = state.layers.get(&name).copied();
            let short = match here {
                Some(here) => here.may_be_short(),
                // Made in the moment before the server died: nobody had noted it yet, and nothing that hangs on it was said.
                None => {
                    let made = std::fs::metadata(&layer)?;
                    made.created().or_else(|_| made.modified())? >= noted
                }
            };
            if !short {
                continue;
            }
            // Of one that nobody had noted, a record that is left is ours too, and does not say that the pool has some of it.
            state.layers.entry(name.clone()).or_insert(Here::Open);
            if is_record_alone(&layer)? {
                continue;
            }
            let last = files::last(&layer)?.unwrap_or(0);
            let files = match here {
                Some(Here::Begun) => None,
                _ if files::is_begun(&layer, here.is_some())? => None,
                // The names of the last ones may not be on the disk.
                Some(Here::Frozen(files)) => Some(files.max(last + 1)),
                // More is written to one that is live. With two files in a row missing before that, virtax would take them for
                // the end of the log. Nor does it need more than its own record: the pool cannot have it whole.
                _ => Some(u64::from(last == 0)),
            };
            set_aside(&layer, &aside, &name, files)
                .with_context(|| format!("{} cannot be set aside", layer.display()))?;
            moved.push(name);
        }
        File::open(layers)?.sync_all()?;
        Ok(moved)
    }
}

/// Moves a layer away. One that the pool has some of is read from there then. Of one that the pool may have nothing of the
/// record is left, saying that so many `files` are not here, by which virtax knows that the layer was this server's: without
/// it, a frozen layer that is nowhere is refused, and its machine does not start.
fn set_aside(layer: &Path, aside: &Path, name: &str, files: Option<u64>) -> anyhow::Result<()> {
    std::fs::create_dir_all(aside)?;
    // No layer's name has a dot in it, as the storage server spells them.
    let left = aside.join(format!("{name}{RECORD}"));
    let record = match std::fs::read(layer.join("layer")) {
        Ok(record) => files.map(|files| files::without_files(&record, files).unwrap_or(record)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(record) = &record {
        std::fs::create_dir_all(&left)?;
        let mut file = File::create(left.join("layer"))?;
        file.write_all(record)?;
        file.sync_all()?;
        File::open(&left)?.sync_all()?;
    }
    std::fs::rename(layer, free(aside, name))?;
    if record.is_some() {
        std::fs::rename(&left, layer)?;
    }
    Ok(())
}

const RECORD: &str = ".record";

/// Puts back the records of layers that were moved when an earlier start was cut short.
fn put_records_back(aside: &Path, layers: &Path) -> anyhow::Result<()> {
    for left in std::fs::read_dir(aside).into_iter().flatten().flatten() {
        if let Some(name) = left.file_name().to_str().and_then(|name| name.strip_suffix(RECORD))
            && !layers.join(name).exists()
        {
            std::fs::rename(left.path(), layers.join(name))?;
        }
    }
    Ok(())
}

/// Whether there is nothing in a layer but its record: it was set aside before, and has not been opened since.
fn is_record_alone(layer: &Path) -> anyhow::Result<bool> {
    let mut files = std::fs::read_dir(layer)?;
    Ok(files.next().transpose()?.is_some_and(|file| file.file_name() == "layer") && files.next().is_none())
}

/// Deletes what was set aside longer ago than that.
pub fn tidy(layers: &Path, lasts: Duration) -> anyhow::Result<()> {
    let deaths = match std::fs::read_dir(aside(layers)) {
        Ok(deaths) => deaths,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut kept = 0;
    for death in deaths {
        let death = death?;
        if death.metadata()?.modified()?.elapsed().unwrap_or_default() < lasts {
            kept += 1;
        } else {
            std::fs::remove_dir_all(death.path()).with_context(|| death.path().display().to_string())?;
        }
    }
    if kept == 0 {
        std::fs::remove_dir(aside(layers))?;
    }
    Ok(())
}

/// Where layers are kept for a while that were set aside.
pub fn aside(layers: &Path) -> PathBuf {
    layers.with_file_name("aftersync-aside")
}

/// A name for it that nothing has yet: an earlier start may have been cut short, and what it set aside is not in the way.
fn free(aside: &Path, name: &str) -> PathBuf {
    let mut at = aside.join(name);
    let mut more = 0;
    while at.symlink_metadata().is_ok() {
        more += 1;
        at = aside.join(format!("{name}.{more}"));
    }
    at
}

/// Puts all of a frozen layer on this server's own disk.
pub fn sync(layer: &Path) -> anyhow::Result<()> {
    for file in std::fs::read_dir(layer).with_context(|| layer.display().to_string())? {
        match File::open(file?.path()) {
            Ok(file) => file.sync_data()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| layer.display().to_string()),
        }
    }
    Ok(File::open(layer)?.sync_all()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Server {
        at: PathBuf,
        home: Home,
        layers: PathBuf,
    }

    impl Server {
        /// A server that had `layers` open when boot "one" ended.
        fn new(name: &str, layers: &[(&str, Here)]) -> Self {
            let at = std::env::temp_dir().join(format!("aftersync-mend-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&at);
            let home = Home::new(&at.join("home")).unwrap();
            let there = at.join("layers");
            for (layer, _) in layers {
                std::fs::create_dir_all(there.join(layer)).unwrap();
                std::fs::write(there.join(layer).join("0"), layer).unwrap();
            }
            home.keep(&State {
                boot: "one".to_owned(),
                layers: layers.iter().map(|(layer, here)| ((*layer).to_owned(), *here)).collect(),
            })
            .unwrap();
            Self { at, home, layers: there }
        }

        fn here(&self) -> Vec<String> {
            let mut here: Vec<String> = std::fs::read_dir(&self.layers)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            here.sort();
            here
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.at);
        }
    }

    const LAYERS: [(&str, Here); 3] =
        [("lyr_frozen", Here::Synced), ("lyr_live", Here::Open), ("lyr_other", Here::Open)];

    #[test]
    fn after_the_server_died_what_may_be_short_is_set_aside_and_kept() {
        let server = Server::new("died", &LAYERS);
        std::fs::create_dir_all(server.layers.join("lyr_image")).unwrap();
        std::fs::create_dir_all(server.layers.join("%held")).unwrap();
        let moment = || std::thread::sleep(Duration::from_millis(30));
        moment();
        server.home.keep(&server.home.state().unwrap().unwrap()).unwrap();
        moment();
        std::fs::create_dir_all(server.layers.join("lyr_newborn")).unwrap();
        assert_eq!(
            server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(),
            Mended::SetAside(["lyr_live", "lyr_newborn", "lyr_other"].map(str::to_owned).to_vec())
        );
        assert_eq!(server.here(), ["%held", "lyr_frozen", "lyr_image"]);
        let newborn = server.home.state().unwrap().unwrap().layers.get("lyr_newborn").copied();
        assert_eq!(newborn, Some(Here::Open), "its record is ours, and does not say that the pool has some of it");
        assert_eq!(std::fs::read(server.at.join("aftersync-aside/one/lyr_live/0")).unwrap(), b"lyr_live");
        assert_eq!(
            server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(),
            Mended::Nothing("the server has not been down")
        );
    }

    #[test]
    fn a_server_that_lost_its_disk_has_nothing_to_set_aside() {
        let server = Server::new("lost", &LAYERS);
        for (layer, _) in LAYERS {
            std::fs::remove_dir_all(server.layers.join(layer)).unwrap();
        }
        let mended = server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(mended, Mended::Nothing("the server died, and nothing is left here of what was being written"));
        assert!(!server.at.join("aftersync-aside").exists());
    }

    /// Without a record, a frozen layer that the pool has nothing of is refused, and its machine does not start. With one, a
    /// layer that the pool has whole is looked for in files that are not here.
    #[test]
    fn a_layer_that_the_pool_may_have_nothing_of_leaves_its_record() {
        let layers = [
            ("lyr_begun", Here::Begun),
            ("lyr_frozen", Here::Frozen(1)),
            ("lyr_longer", Here::Frozen(4)),
            ("lyr_marked", Here::Open),
            ("lyr_nowhere", Here::Open),
            ("lyr_synced", Here::Synced),
            ("lyr_two", Here::Open),
        ];
        let server = Server::new("record", &layers);
        for (layer, _) in layers {
            std::fs::write(server.layers.join(layer).join("layer"), files::tests::record(0)).unwrap();
        }
        std::fs::write(server.layers.join("lyr_two/1"), "more").unwrap();
        std::fs::write(server.layers.join("lyr_frozen/1"), "more").unwrap();
        let mark = [b"VXPU\x01\0\0\0tagtagta".as_slice(), &8192u64.to_le_bytes()].concat();
        std::fs::write(server.layers.join("lyr_marked/pushed"), mark).unwrap();
        server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(server.here(), ["lyr_frozen", "lyr_longer", "lyr_nowhere", "lyr_synced", "lyr_two"]);
        let files =
            |at: PathBuf| std::fs::read_dir(at).unwrap().map(|file| file.unwrap().file_name()).collect::<Vec<_>>();
        for (layer, gone) in [("lyr_nowhere", 1), ("lyr_two", 0), ("lyr_frozen", 2), ("lyr_longer", 4)] {
            let record = files::tests::record(gone * files::SEGMENT);
            assert_eq!(files(server.layers.join(layer)), ["layer"]);
            assert_eq!(std::fs::read(server.layers.join(layer).join("layer")).unwrap(), record, "{layer}");
        }
        assert_eq!(files(server.at.join("aftersync-aside/one")).len(), 6);
        assert_eq!(files(server.at.join("aftersync-aside/one/lyr_two")).len(), 3, "what was there is kept whole");

        // It was opened and written since, and the pool still has nothing of it.
        std::fs::write(server.layers.join("lyr_nowhere/1"), "since").unwrap();
        server.home.tighten().unwrap();
        server.home.mend(&server.layers, "three", Storage::Trusts).unwrap();
        assert_eq!(files(server.layers.join("lyr_nowhere")), ["layer"]);
        assert!(server.at.join("aftersync-aside/two/lyr_nowhere/1").exists());
    }

    #[test]
    fn what_a_stopped_machine_left_here_stays() {
        let server = Server::new("left", &[("lyr_live", Here::Open), ("lyr_stopped", Here::Left)]);
        let mended = server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(mended, Mended::SetAside(vec!["lyr_live".to_owned()]));
        assert_eq!(server.here(), ["lyr_stopped"]);
    }

    #[test]
    fn notes_that_cannot_be_written_do_not_keep_the_storage_server_from_starting() {
        let server = Server::new("full", &LAYERS);
        server.home.loosen().unwrap();
        std::fs::create_dir(server.home.0.join("open.json.new")).unwrap();
        assert_eq!(server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(), Mended::Nothing(LOOSE));
        server.home.tighten().unwrap();
        server
            .home
            .mend(&server.layers, "two", Storage::Trusts)
            .expect_err("what is set aside has to be noted, or it is not done");
        std::fs::remove_dir(server.home.0.join("open.json.new")).unwrap();
        server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(server.here(), ["lyr_frozen"]);
        assert_eq!(server.home.state().unwrap().unwrap().boot, "two");
    }

    #[test]
    fn a_virtax_that_finds_it_out_itself_keeps_what_is_here() {
        let server = Server::new("findsout", &LAYERS);
        assert_eq!(server.home.mend(&server.layers, "two", Storage::FindsOut).unwrap(), Mended::Nothing(FINDS_OUT));
        assert_eq!(server.here(), ["lyr_frozen", "lyr_live", "lyr_other"]);
        assert!(!server.at.join("aftersync-aside").exists());
        assert_eq!(server.home.state().unwrap().unwrap().boot, "two");
        assert!(server.home.is_loose(), "the server came up, and no gate stands yet");
        // A disk that is not mounted yet is no empty one for it either.
        std::fs::rename(&server.layers, server.at.join("elsewhere")).unwrap();
        server.home.tighten().unwrap();
        server.home.mend(&server.layers, "three", Storage::FindsOut).expect_err("the layers are not there");
    }

    #[test]
    fn virtax_finds_it_out_since_0_1_21() {
        let lines = "\nabc123  /usr/local/bin/virtax-worker\n";
        for version in ["0.1.21", "0.1.23", "v0.1.21", "0.2.0", "1.0.0", "0.1.100"] {
            assert_eq!(Storage::of(&format!("{version}{lines}")), Storage::FindsOut, "{version}");
        }
        for version in ["0.1.20", "0.1.9", "0.0.99", "0.1.21-rc1", "0.1", "", "main"] {
            assert_eq!(Storage::of(&format!("{version}{lines}")), Storage::Trusts, "{version}");
        }
        assert_eq!(Storage::of(""), Storage::Trusts);
    }

    /// The units were switched off as the server went down and came up, and are there again now.
    #[test]
    fn nothing_is_taken_from_a_storage_server_that_runs() {
        let server = Server::new("atwork", &LAYERS);
        assert_eq!(server.home.mend(&server.layers, "two", Storage::AtWork).unwrap(), Mended::Nothing(AT_WORK));
        assert_eq!(server.here(), ["lyr_frozen", "lyr_live", "lyr_other"]);
        assert!(server.home.is_loose(), "machines may have spoken since");
        assert_eq!(server.home.state().unwrap().unwrap().boot, "two");
        // Nothing waits for us, and the next time what was open before must not be taken for what is short.
        std::fs::create_dir(server.home.0.join("open.json.new")).unwrap();
        server
            .home
            .mend(&server.layers, "three", Storage::AtWork)
            .expect_err("it is not noted that they may have spoken");
    }

    #[test]
    fn a_record_that_was_not_put_back_in_time_is_put_back_the_next_time() {
        let server = Server::new("halfway", &LAYERS);
        // It died between the two moves of a layer.
        let aside = server.at.join("aftersync-aside/one");
        std::fs::create_dir_all(aside.join("lyr_live.record")).unwrap();
        std::fs::write(aside.join("lyr_live.record/layer"), "record").unwrap();
        std::fs::rename(server.layers.join("lyr_live"), aside.join("lyr_live")).unwrap();
        server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(std::fs::read(server.layers.join("lyr_live/layer")).unwrap(), b"record");
        assert_eq!(std::fs::read(aside.join("lyr_live/0")).unwrap(), b"lyr_live");
    }

    /// What was said without a gate may be here and not in the pool: then what is here is all there is of it.
    #[test]
    fn nothing_is_set_aside_when_a_machine_spoke_without_a_gate() {
        let server = Server::new("loose", &LAYERS);
        server.home.loosen().unwrap();
        assert_eq!(server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(), Mended::Nothing(LOOSE));
        assert_eq!(server.here(), ["lyr_frozen", "lyr_live", "lyr_other"]);
        assert!(server.home.is_loose(), "it stays so until the gates stand");
        server.home.tighten().unwrap();
        server.home.tighten().unwrap();
        assert!(matches!(server.home.mend(&server.layers, "three", Storage::Trusts).unwrap(), Mended::SetAside(_)));
        assert!(server.home.is_loose(), "the server came up, and no gate stands yet");
        assert_eq!(server.home.mend(&server.layers, "four", Storage::Trusts).unwrap(), Mended::Nothing(LOOSE));
    }

    #[test]
    fn a_disk_that_is_not_mounted_yet_is_not_taken_for_an_empty_one() {
        let server = Server::new("unmounted", &LAYERS);
        std::fs::rename(&server.layers, server.at.join("elsewhere")).unwrap();
        let error = format!("{:#}", server.home.mend(&server.layers, "two", Storage::Trusts).unwrap_err());
        assert!(error.contains(GONE), "it says where to read what to do: {error}");
        std::fs::rename(server.at.join("elsewhere"), &server.layers).unwrap();
        assert!(matches!(server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(), Mended::SetAside(_)));
    }

    /// Our unit starts whether or not the one that mends could.
    #[test]
    fn a_start_before_the_disk_is_mounted_does_not_change_what_is_mended_then() {
        let server = Server::new("toosoon", &LAYERS);
        std::fs::rename(&server.layers, server.at.join("elsewhere")).unwrap();
        server.home.mend(&server.layers, "two", Storage::Trusts).expect_err("the layers are not there");
        server.home.begin("two", false).expect_err("what was open is not mended");
        assert!(!server.home.is_loose(), "every machine had its gate when the server died");
        std::fs::rename(server.at.join("elsewhere"), &server.layers).unwrap();
        assert!(matches!(server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(), Mended::SetAside(_)));
        server.home.tighten().unwrap();
        server.home.begin("two", true).unwrap();
        assert!(!server.home.is_loose(), "the gates stand");
        server.home.begin("two", false).unwrap();
        assert!(server.home.is_loose());
    }

    #[test]
    fn what_was_set_aside_is_kept_for_a_while_and_no_longer() {
        let server = Server::new("tidy", &LAYERS);
        server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        tidy(&server.layers, Duration::from_secs(60)).unwrap();
        assert!(server.at.join("aftersync-aside/one/lyr_live/0").exists());
        std::thread::sleep(Duration::from_millis(20));
        tidy(&server.layers, Duration::from_millis(10)).unwrap();
        assert!(!server.at.join("aftersync-aside/one").exists());
        tidy(&server.layers, Duration::ZERO).unwrap();
    }

    #[test]
    fn a_mend_that_was_cut_short_is_done_again_and_loses_nothing() {
        let server = Server::new("twice", &LAYERS);
        // It died after the first move, before it could note that it was done.
        std::fs::create_dir_all(server.at.join("aftersync-aside/one")).unwrap();
        std::fs::rename(server.layers.join("lyr_live"), server.at.join("aftersync-aside/one/lyr_live")).unwrap();
        assert_eq!(
            server.home.mend(&server.layers, "three", Storage::Trusts).unwrap(),
            Mended::SetAside(vec!["lyr_other".to_owned()])
        );
        assert!(server.at.join("aftersync-aside/one/lyr_live/0").exists());
    }

    #[test]
    fn what_was_set_aside_before_is_not_in_the_way() {
        let server = Server::new("inway", &LAYERS);
        let before = server.at.join("aftersync-aside/one/lyr_live");
        std::fs::create_dir_all(&before).unwrap();
        std::fs::write(before.join("0"), "before").unwrap();
        let mended = server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        assert_eq!(mended, Mended::SetAside(["lyr_live", "lyr_other"].map(str::to_owned).to_vec()));
        assert_eq!(std::fs::read(before.join("0")).unwrap(), b"before");
        assert_eq!(std::fs::read(server.at.join("aftersync-aside/one/lyr_live.1/0")).unwrap(), b"lyr_live");
        assert_eq!(server.here(), ["lyr_frozen"]);
    }

    #[test]
    fn a_second_death_sets_aside_what_was_opened_since() {
        let server = Server::new("again", &LAYERS);
        server.home.mend(&server.layers, "two", Storage::Trusts).unwrap();
        std::fs::create_dir_all(server.layers.join("lyr_live")).unwrap();
        server.home.tighten().unwrap();
        assert_eq!(
            server.home.mend(&server.layers, "three", Storage::Trusts).unwrap(),
            Mended::SetAside(vec!["lyr_live".to_owned()])
        );
        tidy(&server.layers, Duration::from_secs(60)).unwrap();
        assert!(server.at.join("aftersync-aside/one/lyr_live").exists(), "neither has been there for long");
        assert!(server.at.join("aftersync-aside/two/lyr_live").exists());
    }

    #[test]
    fn nothing_is_touched_when_only_the_storage_server_was_started_again() {
        let server = Server::new("same", &LAYERS);
        assert_eq!(
            server.home.mend(&server.layers, "one", Storage::Trusts).unwrap(),
            Mended::Nothing("the server has not been down")
        );
        assert_eq!(server.here(), ["lyr_frozen", "lyr_live", "lyr_other"]);
    }

    #[test]
    fn nothing_is_touched_after_a_shutdown_in_order_and_the_note_of_it_holds_once() {
        let server = Server::new("closed", &LAYERS);
        server.home.close(&server.layers, "one", false).unwrap();
        assert_eq!(
            server.home.mend(&server.layers, "two", Storage::Trusts).unwrap(),
            Mended::Nothing("the server was shut down in order")
        );
        assert_eq!(server.here(), ["lyr_frozen", "lyr_live", "lyr_other"]);
        server.home.tighten().unwrap();
        server.home.close(&server.layers, "one", false).unwrap();
        assert!(matches!(server.home.mend(&server.layers, "three", Storage::Trusts).unwrap(), Mended::SetAside(_)));
    }
}
