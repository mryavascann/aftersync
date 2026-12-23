//! Keeps a gate at every machine's tap, every gate told which layers are under its machine, and the layers in their order.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};

use crate::files;
use crate::kernel::Kernel;
use crate::mend::{self, Here, Home, State};
use crate::order::Order;
use crate::virtax::{self, Disks, Layer, Machines};

/// How long a listing of the disks' layers is used for when nothing says that it is old.
const LISTING_LASTS: Duration = Duration::from_secs(30);

/// How long the control node may take to list them.
const LISTING_TAKES: Duration = Duration::from_secs(10);

/// How long a machine's words wait before somebody is told that they do.
const LONG: Duration = Duration::from_secs(10);

/// How long until everything is looked at again: when all is told and nothing waits, when something waits for a record that
/// another program is about to write, and when a push waits for the one before it.
pub const IDLE: Duration = Duration::from_secs(1);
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

    /// Every disk's layers, as the control node has them. `meanwhile` is called over and over until it has answered.
    pub fn listing(&self, meanwhile: impl Fn()) -> anyhow::Result<Disks> {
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
            // Whoever waits for this holds machines up: it is ended when the control node does not answer.
            if began.elapsed() > LISTING_TAKES {
                listing.kill()?;
            }
            meanwhile();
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
    disks: Disks,
    listed: Option<Instant>,
    home: Home,
    state: State,
    order: Order,
    /// Layers no disk was known to have when we last looked.
    strange: BTreeSet<String>,
    /// Taps whose machine's words were said to wait for long.
    stuck: BTreeSet<String>,
    syncing: Option<(String, JoinHandle<anyhow::Result<()>>)>,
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

/// What a machine's gate has to wait for: the layers that still have something on its way, or may yet. None when a disk of it
/// is not listed with the layer its writes go to.
fn waits_for(volumes: &[String], disks: &Disks, settled: &BTreeSet<String>) -> Option<Vec<String>> {
    let mut layers = Vec::new();
    for volume in volumes {
        let disk = disks.get(volume)?;
        if !disk.iter().any(|layer| layer.live) {
            return None;
        }
        for Layer { name, live, whole } in disk {
            let name = files::spelled(name);
            if *live || !(*whole || settled.contains(&name)) {
                layers.push(name);
            }
        }
    }
    layers.sort();
    layers.dedup();
    Some(layers)
}

impl Keeper {
    pub fn new(kernel: Kernel, places: Places, home: Home) -> anyhow::Result<Self> {
        let state = State { boot: mend::boot()?, layers: home.state()?.unwrap_or_default().layers };
        home.keep(&state)?;
        let order = Order::new(&places.layers)?;
        Ok(Self {
            kernel,
            places,
            disks: Disks::new(),
            listed: None,
            home,
            state,
            order,
            strange: BTreeSet::new(),
            stuck: BTreeSet::new(),
            syncing: None,
        })
    }

    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    pub fn into_kernel(self) -> Kernel {
        self.kernel
    }

    /// Looks at everything once and puts right what is not. Says how soon to look again.
    pub fn pass(&mut self) -> anyhow::Result<Duration> {
        // First of all: a machine that has just come may already be speaking.
        let taps = self.gate_all()?;
        for gone in self.kernel.gated().into_iter().filter(|index| !taps.values().any(|tap| tap == index)) {
            self.kernel.ungate(gone)?;
        }
        let machines = self.places.machines()?;
        let strange = self.kernel.layers()?.iter().any(|layer| !layer.known);
        let unnamed =
            machines.values().flat_map(|machine| &machine.volumes).any(|volume| !self.disks.contains_key(volume));
        let scoped: BTreeMap<String, Option<Vec<String>>> =
            self.kernel.gates()?.into_iter().map(|gate| (gate.tap, gate.layers)).collect();
        let old = self.listed.is_none_or(|at| at.elapsed() > LISTING_LASTS);
        // What waits is asked for before the list is: what the list does not have then, no disk has.
        let (new, asking) = (self.order.new_ones(), self.order.asking());
        let recorded = self.recorded();
        let fresh = strange
            || unnamed
            || old
            || scoped.values().any(Option::is_none)
            || !new.is_subset(&recorded)
            || !asking.is_subset(&recorded);
        if fresh {
            self.list()?;
        }
        let mut open = self.tell(&machines, &scoped)?;
        open |= self.meet()?;
        self.order.meet(self.recorded().into_iter().chain(new).collect())?;
        let waiting = self.keep_order(&asking, fresh)?;
        self.tell_of_long_waits()?;
        self.settle()?;
        Ok(if waiting {
            NOW
        } else if open {
            SOON
        } else {
            IDLE
        })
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
            } else if gate.waiting == 0 && self.stuck.remove(&gate.tap) {
                eprintln!("{}: nothing of what it says waits any more", gate.tap);
            }
        }
        Ok(())
    }

    /// The names of all layers any disk has.
    fn recorded(&self) -> BTreeSet<String> {
        self.disks.values().flatten().map(|layer| files::spelled(&layer.name)).collect()
    }

    /// Of the layers whose pushes were `asking` before we looked at anything, lets those go on that all under them is in the
    /// pool of. Says whether others wait.
    fn keep_order(&self, asking: &BTreeSet<String>, fresh: bool) -> anyhow::Result<bool> {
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
        if fresh {
            let recorded = self.recorded();
            may_go.extend(asking.iter().filter(|name| !recorded.contains(*name) && self.is_nobodys(name)).cloned());
        }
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
        if let Some((name, syncing)) = self.syncing.take_if(|(_, syncing)| syncing.is_finished()) {
            match syncing.join() {
                Ok(synced) => synced.with_context(|| format!("sync {name}"))?,
                Err(_) => bail!("sync {name}: it panicked"),
            }
            state.layers.insert(name, Here::Synced);
        }
        let listed: BTreeMap<String, &Layer> =
            self.disks.values().flatten().map(|layer| (files::spelled(&layer.name), layer)).collect();
        for (name, here) in &self.state.layers {
            let at = self.places.layers.join(name);
            let forgotten = match listed.get(name) {
                // One that is still to be written may not have its files yet.
                None => !at.exists(),
                Some(layer) => layer.whole && (*here == Here::Synced || !at.exists()),
            };
            if forgotten {
                state.layers.remove(name);
            } else if state.layers[name] == Here::Open
                && self.syncing.is_none()
                && listed.get(name).is_some_and(|layer| !layer.live)
                && at.exists()
            {
                self.syncing = Some((name.clone(), std::thread::spawn(move || mend::sync(&at))));
            }
        }
        self.note(state)
    }

    fn note(&mut self, state: State) -> anyhow::Result<()> {
        if state != self.state {
            self.home.keep(&state)?;
            self.state = state;
        }
        Ok(())
    }

    /// Gives every gate its scope, and takes the layers in it in.
    fn tell(&mut self, machines: &Machines, scoped: &BTreeMap<String, Option<Vec<String>>>) -> anyhow::Result<bool> {
        let layers = self.kernel.layers()?;
        let settled: BTreeSet<String> = layers
            .iter()
            .filter(|layer| layer.known && layer.written <= layer.durable)
            .map(|layer| layer.name.clone())
            .collect();
        let known: BTreeSet<&String> = layers.iter().filter(|layer| layer.known).map(|layer| &layer.name).collect();
        let mut told = BTreeSet::new();
        for (name, machine) in machines {
            let Some(waits) = waits_for(&machine.volumes, &self.disks, &settled) else {
                continue;
            };
            for tap in machine.taps.iter().filter(|tap| scoped.contains_key(*tap)) {
                if machine.volumes.is_empty() {
                    continue;
                }
                told.insert(tap);
                if scoped[tap].as_ref() != Some(&waits) {
                    self.kernel.scope(tap, &waits).with_context(|| format!("the gate of {name}"))?;
                    eprintln!("{tap}: {name} waits for {}", waits.join(", "));
                }
                for layer in waits.iter().filter(|layer| !known.contains(layer)) {
                    self.know(layer)?;
                }
            }
        }
        Ok(scoped.iter().any(|(tap, scope)| scope.is_none() && !told.contains(tap)))
    }

    /// Finds a place for the layers no gate has. One that no disk has may be so new that it is not recorded yet: it holds
    /// every gate until it is, or until it is gone.
    fn meet(&mut self) -> anyhow::Result<bool> {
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
        for layer in on_its_way.difference(&known) {
            if self.places.layers.join(layer).exists() {
                self.know(layer)?;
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
                (false, false) if !recorded.contains(&layer.name) => {
                    if !strange.contains(&layer.name) {
                        eprintln!("{}: no disk has this layer yet; every machine waits", layer.name);
                    }
                    self.strange.insert(layer.name);
                }
                // Under no machine that has a gate, or its machine's gate would have taken it in.
                (false, _) => self.know(&layer.name)?,
            }
        }
        Ok(!self.strange.is_empty())
    }

    /// Takes a layer in. That it is open is on the disk before anything that hangs on it is said.
    fn know(&mut self, layer: &str) -> anyhow::Result<()> {
        let at = self.places.layers.join(layer);
        if !self.state.layers.contains_key(layer) {
            let mut state = self.state.clone();
            state.layers.insert(layer.to_owned(), Here::Open);
            self.note(state)?;
        }
        let found = files::found(&at)?;
        self.kernel.know(layer, Some(found))
    }

    /// Sees to it that every machine's tap has a gate, and names them.
    fn gate_all(&self) -> anyhow::Result<BTreeMap<String, u32>> {
        let (taps, gated) = (self.taps()?, self.kernel.gated());
        for tap in taps.iter().filter(|(_, index)| !gated.contains(index)).map(|(tap, _)| tap) {
            self.kernel.gate(tap)?;
            let left =
                std::fs::read_to_string(format!("/sys/class/net/{tap}/statistics/rx_packets")).unwrap_or_default();
            eprintln!("{tap}: a gate is there; {} frames had left before", left.trim());
        }
        Ok(taps)
    }

    fn taps(&self) -> anyhow::Result<BTreeMap<String, u32>> {
        let mut taps = BTreeMap::new();
        for card in std::fs::read_dir("/sys/class/net")? {
            let card = card?;
            let Some(name) = card.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with(&self.places.taps)
                && let Ok(index) = std::fs::read_to_string(card.path().join("ifindex"))
            {
                taps.insert(name, index.trim().parse()?);
            }
        }
        Ok(taps)
    }

    fn list(&mut self) -> anyhow::Result<()> {
        self.disks = self.places.listing(|| {
            // A machine that comes now may speak at once. What goes wrong here is tried again, and told, in the next pass.
            // Before the first listing no gate would know what to wait for, and machines that run already go on.
            if self.listed.is_some() {
                let _ = self.gate_all();
            }
        })?;
        self.listed = Some(Instant::now());
        for layer in self.disks.values().flatten().filter(|layer| !layer.whole) {
            self.order.watch(&files::spelled(&layer.name))?;
        }
        Ok(())
    }
}

/// Keeps the gates until the process is told to end. The gates stay: they hold and let go without us.
pub fn run(mut keeper: Keeper) -> anyhow::Result<()> {
    let watch = Watch::new(&keeper.places, keeper.order.bell())?;
    // Asked before there is any gate: machines that run already are not stopped for as long as the answer takes.
    if let Err(error) = keeper.list() {
        eprintln!("no list of the disks' layers yet: {error:#}");
    }
    // Ready from the start: a gate that has not been told what to wait for lets nothing go.
    tell_systemd("READY=1")?;
    let mut said = String::new();
    loop {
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
                Duration::from_millis(100)
            }
        };
        watch.wait(&keeper.kernel, wait)?;
    }
}

fn tell_systemd(what: &str) -> anyhow::Result<()> {
    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET") {
        std::os::unix::net::UnixDatagram::unbound()?.send_to(what.as_bytes(), socket)?;
    }
    Ok(())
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
                disk(&[("lyr_frozen", false, false), ("lyr_done", false, false), ("lyr_b", true, false)]),
            ),
        ]);
        let settled = BTreeSet::from(["lyr_done".to_owned(), "lyr_b".to_owned()]);
        let volumes = ["dsk_a".to_owned(), "dsk_b".to_owned()];
        assert_eq!(waits_for(&volumes, &disks, &settled).unwrap(), ["dsk_a%2e1f", "lyr_b", "lyr_frozen"]);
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
        assert_eq!(waits_for(&["dsk_a".to_owned()], &Disks::new(), &BTreeSet::new()), None);
        let frozen = Disks::from([("dsk_a".to_owned(), disk(&[("lyr_image", false, true)]))]);
        assert_eq!(waits_for(&["dsk_a".to_owned()], &frozen, &BTreeSet::new()), None);
    }
}
