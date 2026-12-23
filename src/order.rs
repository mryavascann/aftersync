//! Keeps the order of a disk's writes across its layers.
//!
//! The storage server brings one layer to the pool in the order it was written, but two layers of one disk side by side. When
//! the server dies shortly after a copy was taken, the pool may have what was written after the copy and not all that was
//! written before it: a disk that never was. What a push brings it reads from the layer's own files, and Linux lets a program
//! say when a read may go on (fanotify). So the pushes of a layer wait here until the layers under it are in the pool.
//!
//! The storage server also waits here for a moment as it makes a layer, before any machine writes to it: until that machine's
//! gate has been told of the layer. Otherwise the first write to it is one that nobody knows the machine of, and every machine
//! waits for it until that is found out.
//!
//! Nothing else waits. When this program ends, however it ends, the kernel lets all that wait go on. When it hangs, systemd
//! hears no sign of life from here any more, and ends it.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::io::{Error, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};

use crate::systemd;

/// What the names of the storage server's threads that bring a layer to the pool begin with.
const PUSH: &str = "virtax-push";

/// How long the storage server may be kept from a new layer. Then it goes on, and all machines wait for the layer instead.
const LONGEST: Duration = Duration::from_secs(1);

/// How long nobody may have said what may go on, before the signs of life stop. Many gates are made in one go at a start.
const HUNG: Duration = Duration::from_secs(30);

/// How often there is one, at least.
const BEAT: Duration = Duration::from_secs(1);

static ONE: u64 = 1;

/// A layer's directory made longer ago than this is not a new layer's.
const NEW: Duration = Duration::from_secs(2);

pub struct Order(Arc<Shared>);

struct Shared {
    group: OwnedFd,
    /// Rings when something begins to wait, and when we are to look again.
    bell: OwnedFd,
    layers: PathBuf,
    /// The thread that says what may go on. It looks into new layers itself.
    keeper: i32,
    layer: Mutex<Layers>,
    /// When somebody last said that they look after what waits.
    alive: Mutex<Instant>,
}

/// Layers by the names of their directories, and what waits, each by the descriptor it was asked about with.
#[derive(Default)]
struct Layers {
    /// Those that all under them is in the pool of. That stays so, and nobody asks about their pushes any more.
    free: BTreeSet<String>,
    /// Those their machines' gates have been told of.
    met: BTreeSet<String>,
    pushes: BTreeMap<String, Vec<OwnedFd>>,
    openings: BTreeMap<String, (Instant, Vec<OwnedFd>)>,
}

impl Order {
    /// From here on every layer that is made is held until [`Self::let_go`] names it.
    pub fn new(layers: &Path) -> anyhow::Result<Self> {
        let flags = libc::FAN_CLASS_CONTENT
            | libc::FAN_CLOEXEC
            | libc::FAN_NONBLOCK
            | libc::FAN_REPORT_TID
            | libc::FAN_UNLIMITED_QUEUE
            | libc::FAN_UNLIMITED_MARKS;
        // SAFETY: plain calls; the descriptors they give are nobody else's.
        let (group, bell, keeper) = unsafe {
            let group =
                libc::fanotify_init(flags, (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_LARGEFILE) as libc::c_uint);
            ensure!(group >= 0, "ask to be asked about reads: {}", Error::last_os_error());
            let group = OwnedFd::from_raw_fd(group);
            let bell = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            ensure!(bell >= 0, "a bell: {}", Error::last_os_error());
            (group, OwnedFd::from_raw_fd(bell), libc::gettid())
        };
        let shared = Arc::new(Shared {
            group,
            bell,
            layers: layers.canonicalize()?,
            keeper,
            layer: Mutex::default(),
            alive: Mutex::new(Instant::now()),
        });
        // The storage server opens a new layer's directory, to sync it, before it writes the layer or pushes it.
        shared.mark(libc::FAN_MARK_ADD, libc::FAN_OPEN_PERM | libc::FAN_ONDIR, &shared.layers)?;
        let answers = Arc::clone(&shared);
        std::thread::Builder::new().name("order".to_owned()).spawn(move || {
            // Nobody may be left waiting for an answer that does not come: with us gone the kernel gives it.
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answers.answer()));
            eprintln!("the order of writes is no longer kept: {ended:?}");
            std::process::exit(1);
        })?;
        Ok(Self(shared))
    }

    /// Readable when something has begun to wait, until it is read.
    pub fn bell(&self) -> i32 {
        self.0.bell.as_raw_fd()
    }

    /// Rings the bell, from wherever it is called.
    pub fn ringer(&self) -> impl Fn() + Send + 'static {
        let shared = Arc::clone(&self.0);
        move || shared.ring()
    }

    /// Whoever says what may go on is at work. Without this for [`HUNG`], systemd ends us, and nothing waits any more.
    pub fn alive(&self) {
        *self.0.alive.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// The new layers the storage server is kept from.
    pub fn new_ones(&self) -> BTreeSet<String> {
        self.0.layer().openings.keys().cloned().collect()
    }

    /// Names the layers whose machines' gates know of them.
    pub fn meet(&self, met: BTreeSet<String>) -> anyhow::Result<()> {
        let mut layer = self.0.layer();
        for (_, kept) in met.iter().filter_map(|name| layer.openings.remove(name)).collect::<Vec<_>>() {
            self.0.allow(&kept)?;
        }
        layer.met = met;
        Ok(())
    }

    /// The layers that have a push that waits. Nobody writes to a layer under one of these any more: the storage server
    /// begins to push a layer once it has sealed all that it stands on.
    pub fn asking(&self) -> BTreeSet<String> {
        self.0.layer().pushes.keys().cloned().collect()
    }

    /// Names layers that all under them is in the pool of: their pushes go on, now and from now on.
    pub fn let_go<'a>(&self, layers: impl IntoIterator<Item = &'a String>) -> anyhow::Result<()> {
        let mut layer = self.0.layer();
        for name in layers {
            layer.free.insert(name.clone());
            self.0.mark(libc::FAN_MARK_REMOVE, libc::FAN_ACCESS_PERM, &self.0.layers.join(name))?;
            self.0.allow(&layer.pushes.remove(name).unwrap_or_default())?;
        }
        Ok(())
    }

    /// Has what a layer's pushes wait for now go on, and nothing that they ask for later.
    pub fn let_by(&self, name: &str) -> anyhow::Result<()> {
        let kept = self.0.layer().pushes.remove(name).unwrap_or_default();
        self.0.allow(&kept)
    }

    /// Has a layer that was there before us wait as well. The kernel decides that as a file is opened: those the storage
    /// server had open by then it goes on reading without asking.
    pub fn watch(&self, name: &str) -> anyhow::Result<()> {
        self.0.watch(&self.0.layer(), name)
    }
}

impl Shared {
    fn layer(&self) -> MutexGuard<'_, Layers> {
        self.layer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(&self, what: libc::c_uint, events: u64, at: &Path) -> anyhow::Result<()> {
        let path = CString::new(at.as_os_str().as_bytes())?;
        // SAFETY: the path outlives the call.
        let done = unsafe {
            libc::fanotify_mark(
                self.group.as_raw_fd(),
                what | libc::FAN_MARK_ONLYDIR,
                events | libc::FAN_EVENT_ON_CHILD,
                libc::AT_FDCWD,
                path.as_ptr(),
            )
        };
        match Error::last_os_error() {
            _ if done == 0 => Ok(()),
            // The layer is not there yet, and will be asked about when it is; or it is gone, or nobody asked about it.
            error if error.kind() == ErrorKind::NotFound => Ok(()),
            error => Err(error).with_context(|| format!("ask to be asked about {}", at.display())),
        }
    }

    fn watch(&self, layer: &Layers, name: &str) -> anyhow::Result<()> {
        if layer.free.contains(name) {
            return Ok(());
        }
        self.mark(libc::FAN_MARK_ADD, libc::FAN_ACCESS_PERM, &self.layers.join(name))
    }

    fn allow(&self, asked: &[OwnedFd]) -> anyhow::Result<()> {
        for asked in asked {
            let answer = libc::fanotify_response { fd: asked.as_raw_fd(), response: libc::FAN_ALLOW };
            // SAFETY: the answer is as large as is said.
            let done = unsafe { libc::write(self.group.as_raw_fd(), (&raw const answer).cast(), size_of_val(&answer)) };
            // Whoever asked may have been killed meanwhile.
            ensure!(
                done > 0 || Error::last_os_error().kind() == ErrorKind::NotFound,
                "let it go on: {}",
                Error::last_os_error()
            );
        }
        Ok(())
    }

    fn ring(&self) {
        // SAFETY: eight bytes, as it takes. It can only fail when it rings already.
        unsafe { libc::write(self.bell.as_raw_fd(), (&raw const ONE).cast(), 8) };
    }

    /// Lets the storage server go on that has been kept from a new layer for too long. Says how long until the next one is.
    fn hurry(&self) -> anyhow::Result<Option<Duration>> {
        let mut layer = self.layer();
        let late: Vec<String> = layer
            .openings
            .iter()
            .filter(|(_, (since, _))| since.elapsed() >= LONGEST)
            .map(|(name, _)| name.clone())
            .collect();
        for name in late {
            eprintln!("{name}: made without its machine's gate told of it");
            if let Some((_, kept)) = layer.openings.remove(&name) {
                self.allow(&kept)?;
            }
        }
        Ok(layer.openings.values().map(|(since, _)| LONGEST.saturating_sub(since.elapsed())).min())
    }

    fn answer(&self) -> anyhow::Result<()> {
        // Room for many events, and aligned as they are.
        let mut events = [0u64; 512];
        let mut beaten: Option<Instant> = None;
        loop {
            let left = self.hurry()?.unwrap_or(BEAT).min(BEAT).as_millis() as i32 + 1;
            if beaten.is_none_or(|at| at.elapsed() >= BEAT / 2)
                && self.alive.lock().unwrap_or_else(PoisonError::into_inner).elapsed() < HUNG
            {
                // Without it systemd ends us; without us nobody would answer.
                if let Err(error) = systemd::tell("WATCHDOG=1") {
                    eprintln!("no sign of life: {error:#}");
                }
                beaten = Some(Instant::now());
            }
            let mut ready = libc::pollfd { fd: self.group.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one descriptor, open as long as we are; and the buffer takes as much as is said.
            let read = unsafe {
                libc::poll(&raw mut ready, 1, left);
                libc::read(self.group.as_raw_fd(), events.as_mut_ptr().cast(), size_of_val(&events))
            };
            if read < 0 {
                match Error::last_os_error() {
                    error if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                        continue;
                    }
                    error => return Err(error).context("hear of reads"),
                }
            }
            let mut at = 0;
            while at + size_of::<libc::fanotify_event_metadata>() <= read as usize {
                // SAFETY: the kernel wrote an event here, whole, at a multiple of eight bytes.
                let event =
                    unsafe { events.as_ptr().cast::<u8>().add(at).cast::<libc::fanotify_event_metadata>().read() };
                ensure!(
                    event.vers == libc::FANOTIFY_METADATA_VERSION,
                    "the kernel tells of reads in another way: version {}",
                    event.vers
                );
                at += event.event_len as usize;
                if event.fd >= 0 {
                    // SAFETY: the kernel opened it for us.
                    self.asked(&event, unsafe { OwnedFd::from_raw_fd(event.fd) })?;
                }
            }
        }
    }

    fn asked(&self, event: &libc::fanotify_event_metadata, about: OwnedFd) -> anyhow::Result<()> {
        // A file that is removed by now still says where it was, with more behind it.
        let path = std::fs::read_link(format!("/proc/self/fd/{}", about.as_raw_fd()))?;
        let mut names =
            path.strip_prefix(&self.layers).unwrap_or(Path::new("")).iter().filter_map(|name| name.to_str());
        // A name the storage server gives its own corners begins with what no layer's does.
        if let Some(name) = names.next().filter(|name| !name.starts_with('%') && !name.ends_with(" (deleted)")) {
            let mut layer = self.layer();
            if event.mask & libc::FAN_OPEN_PERM != 0 {
                self.watch(&layer, name)?;
                if event.pid != self.keeper && !layer.met.contains(name) && is_new(name, &about) {
                    layer.openings.entry(name.to_owned()).or_insert_with(|| (Instant::now(), Vec::new())).1.push(about);
                    self.ring();
                    return Ok(());
                }
            } else if !layer.free.contains(name) && thread(event.pid).starts_with(PUSH) {
                layer.pushes.entry(name.to_owned()).or_default().push(about);
                self.ring();
                return Ok(());
            }
        }
        self.allow(&[about])
    }
}

/// Whether a layer was made just now, by the cluster's word. One that the storage server names itself, after its disk, is told
/// to the cluster only when it is there: nothing is gained by waiting.
fn is_new(name: &str, directory: &OwnedFd) -> bool {
    let made = || std::fs::File::from(directory.try_clone()?).metadata()?.created();
    !name.contains("%2e") && made().is_ok_and(|made| made.elapsed().unwrap_or_default() < NEW)
}

/// The name of a thread, or none when it has ended.
fn thread(id: i32) -> String {
    std::fs::read_to_string(format!("/proc/{id}/comm")).unwrap_or_default()
}

/// Whether the kernel can do all this.
pub fn can() -> anyhow::Result<()> {
    // SAFETY: a plain call, and what it opens is closed at once.
    match unsafe { libc::fanotify_init(libc::FAN_CLASS_CONTENT | libc::FAN_CLOEXEC, libc::O_RDONLY as libc::c_uint) } {
        group if group >= 0 => {
            // SAFETY: ours alone.
            drop(unsafe { OwnedFd::from_raw_fd(group) });
            Ok(())
        }
        _ => bail!("this kernel cannot have a read wait: {}", Error::last_os_error()),
    }
}
