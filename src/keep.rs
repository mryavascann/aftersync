//! Keeps a gate at every machine's tap, every gate told which layers are under its machine, and the layers in their order.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, ensure};

use crate::files;
use crate::kernel::{Kernel, UNSEEN};
use crate::mend::{self, Here, Home, State};
use crate::order::Order;
use crate::systemd;
use crate::virtax::{self, Disks, Layer, Machines};

/// How long a listing of the disks' layers is used for when nothing says that it is old.
const LISTING_LASTS: Duration = Duration::from_secs(30);

/// How long the control node may take to list them.
const LISTING_TAKES: Duration = Duration::from_secs(10);

/// How long a push waits for a listing that has its layer. All machines wait for a layer that nobody knows the machine of.
const UNLISTED: Duration = Duration::from_secs(3);

/// How long a machine's words wait before somebody is told that they do.
const LONG: Duration = Duration::from_secs(10);

/// How often what the layers' files say is held against what was seen being written, and how far the two may be apart: a file
/// system counts by its own blocks.
const CHECK: Duration = Duration::from_secs(3);
const APART: u64 = 1 << 20;

/// How long what was set aside after the server died is kept, and how often it is looked at.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
const TIDY: Duration = Duration::from_secs(60 * 60);

/// What is not tried in every pass, by what is told when it went wrong.
const LISTING: &str = "the list of the disks' layers";
const SYNC: &str = "a frozen layer on this server's disk";

/// How long until everything is looked at again: when all is told and nothing waits, when something went wrong, when something
/// waits for a record that another program is about to write, and when a push begins to wait for the one before it.
pub const IDLE: Duration = Duration::from_secs(1);
const AGAIN: Duration = Duration::from_millis(100);
const SOON: Duration = Duration::from_millis(10);
const NOW: Duration = Duration::from_millis(1);

/// Where virtax keeps what we read.
#[derive(Clone, Debug)]
pub struct Places {
    /// The storage server's layers.
    pub layers: PathBuf,
    /// The worker's record of its machines.
    pub held: PathBuf,
    /// What the names of the machines' taps begin with.
    pub taps: String,
    /// The command that lists every disk's layers.
    pub listing: Vec<String>,
}

impl Places {
    pub fn machines(&self) -> anyhow::Result<Machines> {
        match std::fs::read(&self.held) {
            Ok(held) => virtax::machines(&held),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Machines::new()),
            Err(error) => Err(error).with_context(|| self.held.display().to_string()),
        }
    }

    /// Every disk's layers, as the control node has them.
    pub fn listing(&self) -> anyhow::Result<Disks> {
        fn read(from: Option<impl std::io::Read + Send + 'static>) -> JoinHandle<std::io::Result<String>> {
            std::thread::spawn(move || from.map(std::io::read_to_string).unwrap_or_else(|| Ok(String::new())))
        }
        let (program, arguments) = self.listing.split_first().context("no command to list the layers with")?;
        let mut listing = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| program.clone())?;
        let (said, wrong) = (read(listing.stdout.take()), read(listing.stderr.take()));
        let began = Instant::now();
        while !said.is_finished() || !wrong.is_finished() {
            // Ended when the control node does not answer.
            if began.elapsed() > LISTING_TAKES {
                listing.kill()?;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let status = listing.wait()?;
        let text = |read: JoinHandle<std::io::Result<String>>| {
            read.join().unwrap_or_else(|_| Err(std::io::Error::other("what it said was not read")))
        };
        let (said, wrong) = (text(said), text(wrong));
        ensure!(status.success(), "{program} {}: {status} {}", arguments.join(" "), wrong.unwrap_or_default().trim());
        virtax::disks(&said?)
    }
}

pub struct Keeper {
    kernel: Kernel,
    places: Places,
    /// The storage server's layers, kept open: no other directory gets its number.
    directory: File,
    machines: Machines,
    disks: Disks,
    /// When the disks were listed last, and the listing that is under way.
    listed: Option<Instant>,
    listing: Option<Listing>,
    /// The taps of machines that ran before there was any gate here. They are not stopped before we know what to wait for.
    running: BTreeSet<u32>,
    home: Home,
    state: State,
    order: Order,
    /// Frozen layers that the storage server has sealed: nothing is written to them any more.
    sealed: BTreeSet<String>,
    /// Layers no disk was known to have when we last looked.
    strange: BTreeSet<String>,
    /// Taps whose machine's words were said to wait for long.
    stuck: BTreeSet<String>,
    /// What went wrong when it was last tried, by what it was about; and what was tried in this pass.
    wrong: BTreeMap<String, String>,
    tried: BTreeSet<String>,
    /// Since when a push waits for one before it, and since when each does.
    held_up: Option<Instant>,
    asked: BTreeMap<String, Instant>,
    syncing: Option<Sync>,
    /// How much was written to frozen layers, and since when it is no more; and to those synced, when they were.
    resting: BTreeMap<String, (u64, Instant)>,
    synced: BTreeMap<String, u64>,
    /// Whether machines spoke without a gate, and how much of each layer has to be in the pool until all they said is.
    loose: bool,
    owed: Option<BTreeMap<String, u64>>,
    /// When the layers' files were read last; those that had more in them than was seen being written, and those that still
    /// had when they were read again.
    checked: Instant,
    ahead: BTreeMap<String, u64>,
    unseen: BTreeSet<String>,
    tidied: Option<Instant>,
}

/// A frozen layer on its way to this server's own disk.
struct Sync {
    layer: String,
    written: u64,
    done: JoinHandle<anyhow::Result<()>>,
}

/// A listing of the disks under way, and what waited when it was asked for: what of that it does not have, no disk has.
struct Listing {
    waited: BTreeSet<String>,
    began: Instant,
    answer: Receiver<anyhow::Result<Disks>>,
}

/// Which layers may be brought to the pool: those that every layer under them, on the same disk, is there of.
fn may_go(disks: &Disks, done: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut may = BTreeSet::new();
    for disk in disks.values() {
        for Layer { name, live, whole } in disk {
            let name = files::spelled(name);
            let there = *whole || (!*live && done(&name));
            may.insert(name);
            if !there {
                break;
            }
        }
    }
    may
}

/// The layers a machine's gate has to watch: those that are not whole in the pool. One that the record calls frozen may be
/// written for a while yet, until the storage server has heard of it; one that is whole will not. None when a disk of it is not
/// listed with the layer its writes go to.
fn waits_for(volumes: &[String], disks: &Disks) -> Option<Vec<String>> {
    let mut layers = BTreeSet::new();
    for volume in volumes {
        let disk = disks.get(volume)?;
        if !disk.iter().any(|layer| layer.live) {
            return None;
        }
        layers.extend(disk.iter().filter(|layer| !layer.whole).map(|layer| files::spelled(&layer.name)));
    }
    Some(layers.into_iter().collect())
}

/// The layers under one, with whether each is whole in the pool, and those right above it, on every disk that has it.
fn neighbours(disks: &Disks, layer: &str) -> (Vec<(String, bool)>, Vec<String>) {
    let (mut under, mut above) = (Vec::new(), Vec::new());
    for disk in disks.values() {
        if let Some(at) = disk.iter().position(|other| files::spelled(&other.name) == layer) {
            under.extend(disk[..at].iter().map(|layer| (files::spelled(&layer.name), layer.whole)));
            above.extend(disk.get(at + 1).map(|layer| files::spelled(&layer.name)));
        }
    }
    (under, above)
}

/// The layers under those that ask to be brought to the pool. The storage server asks once it has sealed them.
fn under(asking: &BTreeSet<String>, disks: &Disks) -> BTreeSet<String> {
    let names = |disk: &Vec<Layer>| disk.iter().map(|layer| files::spelled(&layer.name)).collect::<Vec<_>>();
    disks
        .values()
        .map(names)
        .filter_map(|names| {
            let top = names.iter().rposition(|name| asking.contains(name))?;
            Some(names.into_iter().take(top))
        })
        .flatten()
        .collect()
}

impl Keeper {
    pub fn new(kernel: Kernel, places: Places, home: Home) -> anyhow::Result<Self> {
        let (boot, before) = (mend::boot()?, home.state()?.unwrap_or_default());
        ensure!(
            before.boot == boot || before.layers.is_empty(),
            "the server died, and what was open then is not mended: `aftersync mend` has to run before the storage server starts"
        );
        let taps = taps(&places.taps)?;
        let ungated = taps.values().any(|tap| !kernel.is_gated(*tap));
        if ungated || kernel.gated().is_empty() {
            home.loosen()?;
        }
        let state = State { boot, layers: before.layers };
        home.keep(&state)?;
        Ok(Self {
            running: if kernel.gated().is_empty() { taps.into_values().collect() } else { BTreeSet::new() },
            loose: home.is_loose(),
            directory: File::open(&places.layers).with_context(|| places.layers.display().to_string())?,
            order: Order::new(&places.layers)?,
            kernel,
            places,
            machines: Machines::new(),
            disks: Disks::new(),
            listed: None,
            listing: None,
            home,
            state,
            sealed: BTreeSet::new(),
            strange: BTreeSet::new(),
            stuck: BTreeSet::new(),
            wrong: BTreeMap::new(),
            tried: BTreeSet::new(),
            held_up: None,
            asked: BTreeMap::new(),
            syncing: None,
            resting: BTreeMap::new(),
            synced: BTreeMap::new(),
            owed: None,
            checked: Instant::now(),
            ahead: BTreeMap::new(),
            unseen: BTreeSet::new(),
            tidied: None,
        })
    }

    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    pub fn into_kernel(self) -> Kernel {
        self.kernel
    }

    /// Looks at everything once and puts right what is not. What goes wrong with one thing is told and tried again, and stops
    /// nothing else. Says how soon to look again.
    pub fn pass(&mut self) -> anyhow::Result<Duration> {
        self.order.alive();
        // First of all: a machine that has just come may already be speaking.
        self.gate_all()?;
        let machines = self.places.machines();
        if let Some(machines) = self.told("the worker's record of its machines", machines) {
            self.machines = machines;
        }
        // What waits is asked for before anything else is looked at: what is under it does not grow any more.
        let (new, asking) = (self.order.new_ones(), self.order.asking());
        let waited = self.hear();
        let recorded = self.recorded();
        self.sealed.extend(under(&asking, &self.disks));
        let scoped: BTreeMap<String, Option<Vec<String>>> =
            self.kernel.gates()?.into_iter().map(|gate| (gate.tap, gate.layers)).collect();
        self.check_seen()?;
        let (untold, unplaced) = self.tell(&scoped)?;
        let open = untold | self.meet(&unplaced)?;
        self.order.meet(recorded.iter().chain(waited.iter().filter(|name| new.contains(*name))).cloned().collect())?;
        let mut nobodys: BTreeSet<String> =
            waited.into_iter().filter(|name| !recorded.contains(name) && self.is_nobodys(name)).collect();
        self.asked.retain(|name, _| asking.contains(name));
        for name in asking.iter().filter(|name| !recorded.contains(*name)) {
            if self.asked.entry(name.clone()).or_insert_with(Instant::now).elapsed() > UNLISTED {
                eprintln!("{name}: no list has this layer; it goes to the pool, whatever is under it");
                nobodys.insert(name.clone());
            }
        }
        let waiting = self.keep_order(&asking, &nobodys)?;
        self.tell_of_long_waits()?;
        self.settle()?;
        self.tighten()?;
        self.tidy();
        let unnamed =
            self.machines.values().flat_map(|machine| &machine.volumes).any(|disk| !self.disks.contains_key(disk));
        let old = self.listed.is_none_or(|at| at.elapsed() > LISTING_LASTS)
            || (!self.wrong.is_empty() && self.listed.is_some_and(|at| at.elapsed() > IDLE));
        let unheard = |names: BTreeSet<String>| names.iter().any(|name| !recorded.contains(name));
        if self.listing.is_none()
            && (old || unnamed || open || unheard(self.order.new_ones()) || unheard(self.order.asking()))
        {
            self.ask();
        }
        let tried = std::mem::take(&mut self.tried);
        self.wrong.retain(|about, _| tried.contains(about) || [LISTING, SYNC].contains(&about.as_str()));
        self.held_up = waiting.then(|| self.held_up.unwrap_or_else(Instant::now));
        Ok(if let Some(since) = self.held_up {
            // Late by an eighth of what it has waited already, at most.
            (since.elapsed() / 8).clamp(NOW, SOON)
        } else if open || (self.listed.is_some() && !self.running.is_empty()) {
            // The second: the first list is here, and the machines that ran before us can have their gates now.
            SOON
        } else if self.listing.is_some() || !self.wrong.is_empty() {
            // The answer to a listing wakes us.
            AGAIN
        } else {
            IDLE
        })
    }

    /// What came of something, or none when it went wrong: then that is told, once for as long as it goes wrong in the same way.
    fn told<T>(&mut self, about: &str, done: anyhow::Result<T>) -> Option<T> {
        self.tried.insert(about.to_owned());
        match done {
            Ok(done) => {
                self.wrong.remove(about);
                Some(done)
            }
            Err(error) => {
                let error = format!("{error:#}");
                if self.wrong.get(about) != Some(&error) {
                    eprintln!("{about}: {error}");
                    self.wrong.insert(about.to_owned(), error);
                }
                None
            }
        }
    }

    /// Asks for the disks' layers. The answer may take long when the control node is down: we go on with what we have.
    fn ask(&mut self) {
        let (places, ring) = (self.places.clone(), self.order.ringer());
        let (answer, answered) = channel();
        self.listing = Some(Listing {
            waited: self.order.new_ones().into_iter().chain(self.order.asking()).collect(),
            began: Instant::now(),
            answer: answered,
        });
        std::thread::spawn(move || {
            let _ = answer.send(places.listing());
            ring();
        });
    }

    /// Takes a listing that has been answered. Gives what waited when it was asked for.
    fn hear(&mut self) -> BTreeSet<String> {
        let nothing = BTreeSet::new();
        // One that went wrong at once is not asked for again at once.
        let failed = self.wrong.contains_key(LISTING);
        let Some(listing) = self.listing.take_if(|listing| !failed || listing.began.elapsed() >= AGAIN) else {
            return nothing;
        };
        let answer = match listing.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Disconnected) => Err(anyhow!("whoever asked for it is gone")),
            Err(TryRecvError::Empty) => {
                self.listing = Some(listing);
                return nothing;
            }
        };
        let Some(disks) = self.told(LISTING, answer) else {
            return nothing;
        };
        self.disks = disks;
        self.listed = Some(Instant::now());
        for layer in self.disks.values().flatten().filter(|layer| !layer.whole).cloned().collect::<Vec<_>>() {
            let watched = self.order.watch(&files::spelled(&layer.name));
            self.told(&layer.name, watched);
        }
        listing.waited
    }

    /// Says once of a machine that what it says has waited for long, and what for; and once that it does no more.
    fn tell_of_long_waits(&mut self) -> anyhow::Result<()> {
        for gate in self.kernel.gates()? {
            if gate.waiting > 0 && gate.oldest > LONG {
                if self.stuck.insert(gate.tap.clone()) {
                    let left: u64 = self
                        .kernel
                        .layers()?
                        .iter()
                        .filter(|layer| gate.layers.as_ref().is_some_and(|names| names.contains(&layer.name)))
                        .map(|layer| layer.written.saturating_sub(layer.durable))
                        .sum();
                    eprintln!(
                        "{}: what it says has waited {:.0?}, for {} KiB that the storage server has not brought to the pool; \
                         `aftersync off` lets it go",
                        gate.tap,
                        gate.oldest,
                        left.div_ceil(1024)
                    );
                }
            } else if gate.oldest < IDLE && self.stuck.remove(&gate.tap) {
                eprintln!("{}: what it says leaves again", gate.tap);
            }
        }
        Ok(())
    }

    /// The names of all layers any disk has.
    fn recorded(&self) -> BTreeSet<String> {
        self.disks.values().flatten().map(|layer| files::spelled(&layer.name)).collect()
    }

    /// Of the layers whose pushes were `asking` before we looked at anything, lets those go on that all under them is in the
    /// pool of, and those of no disk. Says whether others wait.
    fn keep_order(&self, asking: &BTreeSet<String>, nobodys: &BTreeSet<String>) -> anyhow::Result<bool> {
        if asking.is_empty() {
            return Ok(false);
        }
        // Read after they asked: what is under them does not grow any more.
        let there: BTreeSet<String> = self
            .kernel
            .layers()?
            .into_iter()
            .filter(|layer| layer.known && layer.written <= layer.durable)
            .map(|layer| layer.name)
            .collect();
        // One that has no files here is not brought to the pool from here.
        let mut may_go = may_go(&self.disks, |layer| there.contains(layer) || !self.places.layers.join(layer).exists());
        may_go.extend(nobodys.iter().cloned());
        self.order.let_go(asking.intersection(&may_go))?;
        Ok(!asking.is_subset(&may_go))
    }

    /// Whether a layer that no disk has is one of a disk that is gone. The storage server names some layers itself, after
    /// their disk, before the cluster hears of them.
    fn is_nobodys(&self, name: &str) -> bool {
        !name.rsplit_once("%2e").is_some_and(|(disk, _)| self.disks.keys().any(|known| files::spelled(known) == disk))
    }

    /// Puts frozen layers on this server's own disk whole, one after the other and without holding anybody up, so that they
    /// need not be read from a pool that may not have all of them yet. Forgets those that are both there and here, or gone.
    fn settle(&mut self) -> anyhow::Result<()> {
        let mut state = self.state.clone();
        let written: BTreeMap<String, u64> =
            self.kernel.layers()?.into_iter().map(|layer| (layer.name, layer.written)).collect();
        let written = |name: &str| written.get(name).copied().unwrap_or_default();
        if let Some(sync) = self.syncing.take_if(|sync| sync.done.is_finished()) {
            let done = sync.done.join().unwrap_or_else(|_| Err(anyhow!("it panicked")));
            if self.told(SYNC, done).is_some() {
                state.layers.insert(sync.layer.clone(), Here::Synced);
                self.synced.insert(sync.layer, sync.written);
            }
        }
        // One that was written since is not whole here.
        self.synced.retain(|name, before| {
            let whole = written(name) <= *before;
            if let Some(here) = state.layers.get_mut(name).filter(|_| !whole) {
                *here = Here::Open;
            }
            whole && state.layers.contains_key(name)
        });
        let listed: BTreeMap<String, &Layer> =
            self.disks.values().flatten().map(|layer| (files::spelled(&layer.name), layer)).collect();
        let is_here = |name: &str| self.places.layers.join(name).exists();
        let mut resting = BTreeMap::new();
        for (name, here) in &self.state.layers {
            let forgotten = match listed.get(name) {
                // One that is still to be written may not have its files yet.
                None => !is_here(name),
                Some(layer) => layer.whole && (*here == Here::Synced || !is_here(name)),
            };
            if forgotten {
                state.layers.remove(name);
                continue;
            }
            let Some(layer) = listed.get(name).filter(|layer| !layer.live && state.layers[name] == Here::Open) else {
                continue;
            };
            let now = (written(name), Instant::now());
            let rests = *self.resting.get(name).filter(|before| before.0 == now.0).unwrap_or(&now);
            resting.insert(name.clone(), rests);
            // The storage server seals a layer as soon as it has made the next one.
            let sealed =
                || rests.1.elapsed() >= IDLE && neighbours(&self.disks, name).1.iter().any(|above| is_here(above));
            // From the bottom up: whatever is here of a disk after a power cut, it is the disk as it once was.
            let stands = || {
                neighbours(&self.disks, name)
                    .0
                    .iter()
                    .all(|(under, whole)| *whole || state.layers.get(under) == Some(&Here::Synced) || !is_here(under))
            };
            if self.syncing.is_none()
                && is_here(name)
                && (layer.whole || self.sealed.contains(name) || sealed())
                && stands()
            {
                let at = self.places.layers.join(name);
                let done = std::thread::spawn(move || mend::sync(&at));
                self.syncing = Some(Sync { layer: name.clone(), written: now.0, done });
            }
        }
        self.resting = resting;
        self.sealed.retain(|name| state.layers.contains_key(name));
        self.note(state)
    }

    /// Once every gate stands and all that was written until then is in the pool, all that was ever said is.
    fn tighten(&mut self) -> anyhow::Result<()> {
        if !self.loose {
            return Ok(());
        }
        let layers = self.kernel.layers()?;
        if self.owed.is_none()
            && self.listed.is_some()
            && self.running.is_empty()
            && self.strange.is_empty()
            && taps(&self.places.taps)?.values().all(|tap| self.kernel.is_gated(*tap))
            && self.kernel.gates()?.iter().all(|gate| gate.layers.is_some())
        {
            self.owed = Some(layers.iter().map(|layer| (layer.name.clone(), layer.written)).collect());
        }
        if let Some(owed) = &mut self.owed {
            owed.retain(|name, written| layers.iter().any(|layer| layer.name == *name && layer.durable < *written));
            if owed.is_empty() {
                self.home.tighten()?;
                self.loose = false;
                eprintln!("every gate stands, and all that was said before they did is in the pool");
            }
        }
        Ok(())
    }

    /// Holds what the layers' files say against what was seen being written. A virtax that writes in another way would
    /// otherwise look like one that has nothing on its way.
    fn check_seen(&mut self) -> anyhow::Result<()> {
        if self.checked.elapsed() < CHECK {
            return Ok(());
        }
        self.checked = Instant::now();
        let mut found = BTreeMap::new();
        for layer in self.kernel.layers()?.into_iter().filter(|layer| layer.known) {
            found.insert(layer.name.clone(), files::found(&self.places.layers.join(&layer.name))?.0);
        }
        // Read after the files. A write may still be seen a while later than it is there, and so it is asked again.
        let seen: BTreeMap<String, u64> =
            self.kernel.layers()?.into_iter().map(|layer| (layer.name, layer.written + APART)).collect();
        for (name, end) in std::mem::take(&mut self.ahead) {
            if seen.get(&name).is_some_and(|seen| end > *seen) && self.unseen.insert(name.clone()) {
                eprintln!(
                    "{name}: {end} bytes are in its files, and not all of them were seen being written: this virtax writes in a \
                     way this build does not see, and nothing leaves the machine; `aftersync off` lets it go"
                );
            }
        }
        found.retain(|name, end| seen.get(name).is_some_and(|seen| *end > *seen));
        self.ahead = found;
        Ok(())
    }

    /// Deletes what was set aside when the server died, in its own time.
    fn tidy(&mut self) {
        if self.tidied.is_none_or(|at| at.elapsed() > TIDY) {
            self.tidied = Some(Instant::now());
            let layers = self.places.layers.clone();
            std::thread::spawn(move || {
                if let Err(error) = mend::tidy(&layers, KEPT) {
                    eprintln!("what was set aside after the server died is not deleted: {error:#}");
                }
            });
        }
    }

    /// Whether the storage server's layers are where they were. A disk may have been mounted there, or the store made anew.
    fn still_there(&self) -> anyhow::Result<()> {
        let number = |about: std::fs::Metadata| (about.dev(), about.ino());
        let there = std::fs::metadata(&self.places.layers).with_context(|| self.places.layers.display().to_string())?;
        ensure!(
            number(there) == number(self.directory.metadata()?),
            "{} is another directory now; beginning anew with it",
            self.places.layers.display()
        );
        Ok(())
    }

    fn note(&mut self, state: State) -> anyhow::Result<()> {
        if state != self.state {
            self.home.keep(&state)?;
            self.state = state;
        }
        Ok(())
    }

    /// Gives every gate its scope, and takes the layers in it in. Says whether a gate has none yet, and which layers are under
    /// a machine whose gate could not be told of them: those stay under every machine.
    fn tell(&mut self, scoped: &BTreeMap<String, Option<Vec<String>>>) -> anyhow::Result<(bool, BTreeSet<String>)> {
        let known: BTreeSet<String> =
            self.kernel.layers()?.into_iter().filter(|layer| layer.known).map(|layer| layer.name).collect();
        let (mut told, mut unplaced) = (BTreeSet::new(), BTreeSet::new());
        for (name, machine) in self.machines.clone() {
            let Some(mut waits) = waits_for(&machine.volumes, &self.disks).filter(|waits| !waits.is_empty()) else {
                let disks = machine.volumes.iter().filter_map(|volume| self.disks.get(volume));
                unplaced.extend(disks.flatten().map(|layer| files::spelled(&layer.name)));
                continue;
            };
            let new: Vec<String> = waits.iter().filter(|layer| !known.contains(*layer)).cloned().collect();
            if waits.iter().any(|layer| self.unseen.contains(layer)) {
                waits.push(UNSEEN.to_owned());
            }
            for tap in machine.taps.iter().filter(|tap| scoped.contains_key(*tap)) {
                told.insert(tap.clone());
                if scoped[tap].as_ref() != Some(&waits) {
                    let scope = self.kernel.scope(tap, &waits);
                    if self.told(&format!("the gate of {name}"), scope).is_some() {
                        eprintln!("{tap}: {name} waits for {}", waits.join(", "));
                    }
                }
            }
            for layer in new {
                self.know(&layer);
            }
        }
        Ok((scoped.iter().any(|(tap, scope)| scope.is_none() && !told.contains(tap)), unplaced))
    }

    /// Finds a place for the layers no gate has. One that no disk has may be so new that it is not recorded yet: every
    /// gate waits for what is on its way in it until it is, or until it is gone.
    fn meet(&mut self, unplaced: &BTreeSet<String>) -> anyhow::Result<bool> {
        let recorded = self.recorded();
        let known: BTreeSet<String> =
            self.kernel.layers()?.into_iter().filter(|layer| layer.known).map(|layer| layer.name).collect();
        let on_its_way: BTreeSet<String> = self
            .disks
            .values()
            .flatten()
            .filter(|layer| !layer.whole)
            .map(|layer| files::spelled(&layer.name))
            .collect();
        for layer in on_its_way.difference(&known).filter(|layer| !unplaced.contains(*layer)) {
            if self.places.layers.join(layer).exists() {
                self.know(layer);
            }
        }
        let waited: BTreeSet<String> =
            self.kernel.gates()?.into_iter().filter_map(|gate| gate.layers).flatten().collect();
        let strange = std::mem::take(&mut self.strange);
        for layer in self.kernel.layers()? {
            let gone = !self.places.layers.join(&layer.name).exists();
            match (layer.known, gone) {
                (true, true) if !waited.contains(&layer.name) => self.kernel.forget(&layer.name)?,
                (true, _) => {}
                (false, false) if unplaced.contains(&layer.name) => {
                    self.strange.insert(layer.name);
                }
                (false, false) if !recorded.contains(&layer.name) => {
                    if !strange.contains(&layer.name) {
                        eprintln!("{}: no disk has this layer yet; it may be any machine's", layer.name);
                    }
                    self.strange.insert(layer.name);
                }
                // Under no machine that has a gate, or its machine's gate would have taken it in.
                (false, _) => self.know(&layer.name),
            }
        }
        Ok(!self.strange.is_empty())
    }

    /// Takes a layer in. That it is open is on the disk before anything that hangs on it is said.
    fn know(&mut self, layer: &str) {
        let taken_in = self.take_in(layer);
        self.told(layer, taken_in);
    }

    fn take_in(&mut self, layer: &str) -> anyhow::Result<()> {
        if !self.state.layers.contains_key(layer) {
            let mut state = self.state.clone();
            state.layers.insert(layer.to_owned(), Here::Open);
            self.note(state)?;
        }
        self.kernel.know(layer, Some(files::found(&self.places.layers.join(layer))?))
    }

    /// Sees to it that every machine's tap has a gate, and that no other has.
    fn gate_all(&mut self) -> anyhow::Result<()> {
        if self.listed.is_some() {
            self.running.clear();
        }
        let (there, gated) = (taps(&self.places.taps)?, self.kernel.gated());
        for (tap, index) in &there {
            if self.kernel.is_gated(*index) || self.running.contains(index) {
                continue;
            }
            let gate = self.kernel.gate(tap);
            self.order.alive();
            // One that went away meanwhile needs none.
            if gate.is_err() && taps(&self.places.taps)?.get(tap) != Some(index) {
                continue;
            }
            if self.told(&format!("the gate at {tap}"), gate).is_some() {
                let left =
                    std::fs::read_to_string(format!("/sys/class/net/{tap}/statistics/rx_packets")).unwrap_or_default();
                eprintln!("{tap}: a gate is there; {} frames had left before", left.trim());
            }
        }
        for gone in gated.into_iter().filter(|index| !there.values().any(|tap| tap == index)) {
            self.kernel.ungate(gone)?;
        }
        Ok(())
    }
}

/// The machines' taps, by name, with their indices.
fn taps(begin: &str) -> anyhow::Result<BTreeMap<String, u32>> {
    let mut taps = BTreeMap::new();
    for card in std::fs::read_dir("/sys/class/net")? {
        let card = card?;
        if let Some(name) = card.file_name().to_str().filter(|name| name.starts_with(begin))
            && let Ok(index) = std::fs::read_to_string(card.path().join("ifindex"))
        {
            taps.insert(name.to_owned(), index.trim().parse()?);
        }
    }
    Ok(taps)
}

/// Keeps the gates until the process is told to end. The gates stay: they hold and let go without us.
pub fn run(mut keeper: Keeper) -> anyhow::Result<()> {
    let watch = Watch::new(&keeper.places, keeper.order.bell())?;
    // Ready from the start: a gate that has not been told what to wait for lets nothing go.
    systemd::tell("READY=1")?;
    let mut said = String::new();
    loop {
        keeper.still_there()?;
        let wait = match keeper.pass() {
            Ok(wait) => {
                said.clear();
                wait
            }
            Err(error) => {
                let error = format!("{error:#}");
                if error != said {
                    eprintln!("not all gates are in order: {error}");
                    said = error;
                }
                AGAIN
            }
        };
        watch.wait(&keeper.kernel, wait)?;
    }
}

/// Wakes us when a card comes or goes, when the worker's record of its machines changes, and when a layer is written that
/// nobody has told us of, and when the storage server begins to wait for us.
struct Watch {
    cards: std::os::fd::OwnedFd,
    held: std::os::fd::OwnedFd,
    bell: i32,
}

impl Watch {
    fn new(places: &Places, bell: i32) -> anyhow::Result<Self> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let owned = |fd: i32, what: &'static str| {
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).context(what);
            }
            // SAFETY: a new descriptor that nobody else has.
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        };
        // SAFETY: plain calls; the address outlives the one that reads it.
        unsafe {
            let cards = owned(
                libc::socket(
                    libc::AF_NETLINK,
                    libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    libc::NETLINK_ROUTE,
                ),
                "hear of cards",
            )?;
            let mut address: libc::sockaddr_nl = std::mem::zeroed();
            address.nl_family = libc::AF_NETLINK as u16;
            address.nl_groups = libc::RTMGRP_LINK as u32;
            ensure!(
                libc::bind(cards.as_raw_fd(), (&raw const address).cast(), size_of::<libc::sockaddr_nl>() as u32) == 0,
                "hear of cards: {}",
                std::io::Error::last_os_error()
            );
            let held = owned(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK), "hear of machines")?;
            let directory = places.held.parent().context("the worker's record is in no directory")?;
            std::fs::create_dir_all(directory)?;
            let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(directory.as_os_str()))?;
            ensure!(
                libc::inotify_add_watch(held.as_raw_fd(), path.as_ptr(), libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE) >= 0,
                "{}: {}",
                directory.display(),
                std::io::Error::last_os_error()
            );
            Ok(Self { cards, held, bell })
        }
    }

    fn wait(&self, kernel: &Kernel, longest: Duration) -> anyhow::Result<()> {
        use std::os::fd::AsRawFd;
        let on = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [on(self.cards.as_raw_fd()), on(self.held.as_raw_fd()), on(kernel.event_fd()), on(self.bell)];
        let mut left = [0u8; 8192];
        // SAFETY: the descriptors are open, and the buffer takes what is read, which is only thrown away.
        unsafe {
            libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, longest.as_millis() as i32);
            for fd in [self.cards.as_raw_fd(), self.held.as_raw_fd(), self.bell] {
                while libc::read(fd, left.as_mut_ptr().cast(), left.len()) > 0 {}
            }
        }
        kernel.strangers(Duration::ZERO).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(layers: &[(&str, bool, bool)]) -> Vec<Layer> {
        layers
            .iter()
            .map(|(name, live, whole)| Layer { name: (*name).to_owned(), live: *live, whole: *whole })
            .collect()
    }

    #[test]
    fn a_machine_waits_for_every_layer_of_every_disk_that_is_not_whole() {
        let disks = Disks::from([
            (
                "dsk_a".to_owned(),
                disk(&[("lyr_image", false, true), ("lyr_frozen", false, false), ("dsk_a.1f", true, false)]),
            ),
            (
                "dsk_b".to_owned(),
                disk(&[("lyr_frozen", false, false), ("lyr_done", false, true), ("lyr_b", true, false)]),
            ),
        ]);
        let volumes = ["dsk_a".to_owned(), "dsk_b".to_owned()];
        assert_eq!(waits_for(&volumes, &disks).unwrap(), ["dsk_a%2e1f", "lyr_b", "lyr_frozen"]);
    }

    #[test]
    fn a_layer_goes_to_the_pool_when_all_under_it_is_there() {
        let chain =
            [("lyr_image", false, true), ("lyr_1", false, false), ("lyr_2", false, false), ("lyr_3", true, false)];
        let disks = Disks::from([
            ("dsk_a".to_owned(), disk(&chain)),
            ("dsk_b".to_owned(), disk(&[("lyr_image", false, true), ("lyr_1", false, false), ("lyr_b", true, false)])),
        ]);
        let may = |done: &[&str]| may_go(&disks, |layer| done.contains(&layer)).into_iter().collect::<Vec<_>>();
        assert_eq!(may(&[]), ["lyr_1", "lyr_image"]);
        assert_eq!(may(&["lyr_2", "lyr_3"]), ["lyr_1", "lyr_image"], "the one in the middle is still on its way");
        assert_eq!(may(&["lyr_1"]), ["lyr_1", "lyr_2", "lyr_b", "lyr_image"]);
        assert_eq!(may(&["lyr_1", "lyr_2"]), ["lyr_1", "lyr_2", "lyr_3", "lyr_b", "lyr_image"]);
    }

    #[test]
    fn a_disk_nobody_has_listed_leaves_its_machine_without_an_answer() {
        assert_eq!(waits_for(&["dsk_a".to_owned()], &Disks::new()), None);
        let frozen = Disks::from([("dsk_a".to_owned(), disk(&[("lyr_image", false, true)]))]);
        assert_eq!(waits_for(&["dsk_a".to_owned()], &frozen), None);
    }

    #[test]
    fn what_is_under_a_layer_that_is_brought_to_the_pool_is_sealed() {
        let disks = Disks::from([
            ("dsk_a".to_owned(), disk(&[("lyr_1", false, false), ("lyr_2", false, false), ("lyr_3", true, false)])),
            ("dsk_b".to_owned(), disk(&[("lyr_4", false, false), ("lyr_5", true, false)])),
        ]);
        let sealed = |asking: &[&str]| under(&asking.iter().map(|name| (*name).to_owned()).collect(), &disks);
        assert_eq!(sealed(&["lyr_2"]), BTreeSet::from(["lyr_1".to_owned()]));
        assert_eq!(sealed(&["lyr_1", "lyr_3"]), BTreeSet::from(["lyr_1".to_owned(), "lyr_2".to_owned()]));
        assert_eq!(sealed(&["lyr_1", "lyr_4"]), BTreeSet::new());
    }
}
