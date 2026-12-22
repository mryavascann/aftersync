//! Keeps a gate at every machine's tap, and every gate told which layers are under its machine.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, ensure};

use crate::files;
use crate::kernel::Kernel;
use crate::mend::{self, Here, Home, State};
use crate::virtax::{self, Disks, Layer, Machines};

/// How long a listing of the disks' layers is used for when nothing says that it is old.
const LISTING_LASTS: Duration = Duration::from_secs(30);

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

pub struct Keeper {
    kernel: Kernel,
    places: Places,
    disks: Disks,
    listed: Option<Instant>,
    home: Home,
    state: State,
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
        home.open()?;
        let state = State { boot: mend::boot()?, layers: home.state()?.unwrap_or_default().layers };
        home.keep(&state)?;
        Ok(Self { kernel, places, disks: Disks::new(), listed: None, home, state })
    }

    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    pub fn into_kernel(self) -> Kernel {
        self.kernel
    }

    /// Looks at everything once and puts right what is not. Says whether something still waits for an answer, and should be
    /// looked at again soon.
    pub fn pass(&mut self) -> anyhow::Result<bool> {
        let taps = self.taps()?;
        // First of all: a machine that has just come may already be speaking.
        for (tap, index) in &taps {
            if !self.kernel.gated().contains(index) {
                self.kernel.gate(tap)?;
                eprintln!("{tap}: a gate is there");
            }
        }
        for gone in self.kernel.gated().into_iter().filter(|index| !taps.values().any(|tap| tap == index)) {
            self.kernel.ungate(gone)?;
        }
        let machines = self.machines()?;
        let strange = self.kernel.layers()?.iter().any(|layer| !layer.known);
        let unnamed = machines.values().flat_map(|machine| &machine.volumes).any(|volume| !self.disks.contains_key(volume));
        let scoped: BTreeMap<String, Option<Vec<String>>> = self.kernel.gates()?.into_iter().map(|gate| (gate.tap, gate.layers)).collect();
        if strange || unnamed || scoped.values().any(Option::is_none) || self.listed.is_none_or(|at| at.elapsed() > LISTING_LASTS) {
            self.disks = self.listing()?;
            self.listed = Some(Instant::now());
        }
        let mut open = self.tell(&machines, &scoped)?;
        open |= self.meet()?;
        self.settle()?;
        Ok(open)
    }

    /// Puts frozen layers on this server's disk whole, so that they need not be read from a pool that may not have them yet,
    /// and lets go of those the pool has.
    fn settle(&mut self) -> anyhow::Result<()> {
        let listed: BTreeMap<String, &Layer> = self.disks.values().flatten().map(|layer| (files::spelled(&layer.name), layer)).collect();
        let mut state = self.state.clone();
        for (name, here) in &self.state.layers {
            let at = self.places.layers.join(name);
            match listed.get(name) {
                None if !at.exists() => drop(state.layers.remove(name)),
                Some(layer) if layer.whole => drop(state.layers.remove(name)),
                Some(layer) if !layer.live && *here == Here::Open && at.exists() => {
                    mend::sync(&at)?;
                    state.layers.insert(name.clone(), Here::Synced);
                }
                _ => {}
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
        let settled: BTreeSet<String> = layers.iter().filter(|layer| layer.known && layer.written <= layer.durable).map(|layer| layer.name.clone()).collect();
        let known: BTreeSet<&String> = layers.iter().filter(|layer| layer.known).map(|layer| &layer.name).collect();
        let mut told = BTreeSet::new();
        for (name, machine) in machines {
            let Some(waits) = waits_for(&machine.volumes, &self.disks, &settled) else { continue };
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

    /// Finds a place for the layers nobody has told us of. One that no disk has may be so new that it is not recorded yet:
    /// it holds every gate until it is, or until it is gone.
    fn meet(&mut self) -> anyhow::Result<bool> {
        let recorded: BTreeSet<String> = self.disks.values().flatten().map(|layer| files::spelled(&layer.name)).collect();
        let waited: BTreeSet<String> = self.kernel.gates()?.into_iter().filter_map(|gate| gate.layers).flatten().collect();
        let mut open = false;
        for layer in self.kernel.layers()? {
            let gone = !self.places.layers.join(&layer.name).exists();
            match (layer.known, gone) {
                (true, true) if !waited.contains(&layer.name) => self.kernel.forget(&layer.name)?,
                (true, _) => {}
                (false, false) if !recorded.contains(&layer.name) => {
                    eprintln!("{}: no disk has this layer yet; every machine waits", layer.name);
                    open = true;
                }
                // Under no machine that has a gate, or its machine's gate would have taken it in.
                (false, _) => self.know(&layer.name)?,
            }
        }
        Ok(open)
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

    fn taps(&self) -> anyhow::Result<BTreeMap<String, u32>> {
        let mut taps = BTreeMap::new();
        for card in std::fs::read_dir("/sys/class/net")? {
            let card = card?;
            let Some(name) = card.file_name().to_str().map(str::to_owned) else { continue };
            if name.starts_with(&self.places.taps)
                && let Ok(index) = std::fs::read_to_string(card.path().join("ifindex"))
            {
                taps.insert(name, index.trim().parse()?);
            }
        }
        Ok(taps)
    }

    fn machines(&self) -> anyhow::Result<Machines> {
        match std::fs::read(&self.places.held) {
            Ok(held) => virtax::machines(&held),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Machines::new()),
            Err(error) => Err(error).with_context(|| self.places.held.display().to_string()),
        }
    }

    fn listing(&self) -> anyhow::Result<Disks> {
        let (program, arguments) = self.places.listing.split_first().context("no command to list the layers with")?;
        let done = Command::new(program).args(arguments).output().with_context(|| program.clone())?;
        ensure!(done.status.success(), "{program} {}: {}", arguments.join(" "), String::from_utf8_lossy(&done.stderr).trim());
        virtax::disks(&String::from_utf8_lossy(&done.stdout))
    }
}

/// Keeps the gates until the process is told to end. The gates stay: they hold and let go without us.
pub fn run(mut keeper: Keeper) -> anyhow::Result<()> {
    let watch = Watch::new(&keeper.places)?;
    let mut ready = false;
    let mut said = String::new();
    loop {
        let wait = match keeper.pass() {
            Ok(open) => {
                said.clear();
                if !ready {
                    ready = true;
                    tell_systemd("READY=1")?;
                }
                if open { Duration::from_millis(10) } else { Duration::from_secs(1) }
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
/// nobody has told us of.
struct Watch {
    cards: std::os::fd::OwnedFd,
    held: std::os::fd::OwnedFd,
}

impl Watch {
    fn new(places: &Places) -> anyhow::Result<Self> {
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
            let cards = owned(libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, libc::NETLINK_ROUTE), "hear of cards")?;
            let mut address: libc::sockaddr_nl = std::mem::zeroed();
            address.nl_family = libc::AF_NETLINK as u16;
            address.nl_groups = libc::RTMGRP_LINK as u32;
            ensure!(libc::bind(cards.as_raw_fd(), (&raw const address).cast(), size_of::<libc::sockaddr_nl>() as u32) == 0, "hear of cards: {}", std::io::Error::last_os_error());
            let held = owned(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK), "hear of machines")?;
            let directory = places.held.parent().context("the worker's record is in no directory")?;
            std::fs::create_dir_all(directory)?;
            let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(directory.as_os_str()))?;
            ensure!(libc::inotify_add_watch(held.as_raw_fd(), path.as_ptr(), libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE) >= 0, "{}: {}", directory.display(), std::io::Error::last_os_error());
            Ok(Self { cards, held })
        }
    }

    fn wait(&self, kernel: &Kernel, longest: Duration) -> anyhow::Result<()> {
        use std::os::fd::AsRawFd;
        let on = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [on(self.cards.as_raw_fd()), on(self.held.as_raw_fd()), on(kernel.event_fd())];
        let mut left = [0u8; 8192];
        // SAFETY: the descriptors are open, and the buffer takes what is read, which is only thrown away.
        unsafe {
            libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, longest.as_millis() as i32);
            for fd in [&self.cards, &self.held] {
                while libc::read(fd.as_raw_fd(), left.as_mut_ptr().cast(), left.len()) > 0 {}
            }
        }
        kernel.strangers(Duration::ZERO).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(layers: &[(&str, bool, bool)]) -> Vec<Layer> {
        layers.iter().map(|(name, live, whole)| Layer { name: (*name).to_owned(), live: *live, whole: *whole }).collect()
    }

    #[test]
    fn a_machine_waits_for_every_layer_of_every_disk_that_is_not_whole() {
        let disks = Disks::from([
            ("dsk_a".to_owned(), disk(&[("lyr_image", false, true), ("lyr_frozen", false, false), ("dsk_a.1f", true, false)])),
            ("dsk_b".to_owned(), disk(&[("lyr_frozen", false, false), ("lyr_done", false, false), ("lyr_b", true, false)])),
        ]);
        let settled = BTreeSet::from(["lyr_done".to_owned(), "lyr_b".to_owned()]);
        let volumes = ["dsk_a".to_owned(), "dsk_b".to_owned()];
        assert_eq!(waits_for(&volumes, &disks, &settled).unwrap(), ["dsk_a%2e1f", "lyr_b", "lyr_frozen"]);
    }

    #[test]
    fn a_disk_nobody_has_listed_leaves_its_machine_without_an_answer() {
        assert_eq!(waits_for(&["dsk_a".to_owned()], &Disks::new(), &BTreeSet::new()), None);
        let frozen = Disks::from([("dsk_a".to_owned(), disk(&[("lyr_image", false, true)]))]);
        assert_eq!(waits_for(&["dsk_a".to_owned()], &frozen, &BTreeSet::new()), None);
    }
}
