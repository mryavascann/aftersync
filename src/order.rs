//! Keeps the order of a disk's writes across its layers.
//!
//! The storage server brings one layer to the pool in the order it was written, but two layers of one disk side by side. When
//! the server dies shortly after a copy was taken, the pool may have what was written after the copy and not all that was
//! written before it: a disk that never was. What a push brings it reads from the layer's own files, and Linux lets a program
//! say when a read may go on (fanotify). So the pushes of a layer wait here until the layers under it are in the pool, and
//! nothing else does. When this program ends, however it ends, the kernel lets all that wait go on.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::io::{Error, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, bail, ensure};

/// What the names of the storage server's threads that bring a layer to the pool begin with.
const PUSH: &str = "virtax-push";

pub struct Order(Arc<Shared>);

struct Shared {
    group: OwnedFd,
    layers: PathBuf,
    layer: Mutex<Layers>,
}

/// Layers by the names of their directories.
#[derive(Default)]
struct Layers {
    /// Those that all under them is in the pool of.
    may_go: BTreeSet<String>,
    /// Those whose reads are asked about.
    watched: BTreeSet<String>,
    /// The reads that wait, each by the descriptor it was asked about with.
    waiting: BTreeMap<String, Vec<OwnedFd>>,
}

impl Order {
    /// From here on every layer that is made is held until [`Self::let_go`] names it.
    pub fn new(layers: &Path) -> anyhow::Result<Self> {
        let flags = libc::FAN_CLASS_CONTENT | libc::FAN_CLOEXEC | libc::FAN_NONBLOCK | libc::FAN_REPORT_TID | libc::FAN_UNLIMITED_QUEUE | libc::FAN_UNLIMITED_MARKS;
        // SAFETY: a plain call; the descriptor it gives is nobody else's.
        let group = unsafe {
            let group = libc::fanotify_init(flags, (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_LARGEFILE) as libc::c_uint);
            ensure!(group >= 0, "ask to be asked about reads: {}", Error::last_os_error());
            OwnedFd::from_raw_fd(group)
        };
        let shared = Arc::new(Shared { group, layers: layers.canonicalize()?, layer: Mutex::default() });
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

    /// Names all the layers whose pushes may go on; any other's wait. Says how many layers have a push that waits.
    pub fn let_go(&self, may_go: BTreeSet<String>) -> anyhow::Result<usize> {
        let mut layer = self.0.layer();
        for held in may_go.iter().filter_map(|name| layer.waiting.remove(name)).collect::<Vec<_>>().into_iter().flatten() {
            self.0.allow(&held)?;
        }
        for name in may_go.iter().filter(|name| layer.watched.remove(*name)).collect::<Vec<_>>() {
            self.0.mark(libc::FAN_MARK_REMOVE, libc::FAN_ACCESS_PERM, &self.0.layers.join(name))?;
        }
        layer.may_go = may_go;
        Ok(layer.waiting.len())
    }

    /// Has a layer that was there before us wait as well. The kernel decides that as a file is opened: those the storage
    /// server had open by then it goes on reading without asking.
    pub fn watch(&self, name: &str) -> anyhow::Result<()> {
        self.0.watch(&mut self.0.layer(), name)
    }
}

impl Shared {
    fn layer(&self) -> MutexGuard<'_, Layers> {
        self.layer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(&self, what: libc::c_uint, events: u64, at: &Path) -> anyhow::Result<()> {
        let path = CString::new(at.as_os_str().as_bytes())?;
        // SAFETY: the path outlives the call.
        let done = unsafe { libc::fanotify_mark(self.group.as_raw_fd(), what | libc::FAN_MARK_ONLYDIR, events | libc::FAN_EVENT_ON_CHILD, libc::AT_FDCWD, path.as_ptr()) };
        match Error::last_os_error() {
            _ if done == 0 => Ok(()),
            // The layer is gone, and what was asked about it with it.
            error if error.kind() == ErrorKind::NotFound => Ok(()),
            error => Err(error).with_context(|| format!("ask to be asked about {}", at.display())),
        }
    }

    fn watch(&self, layer: &mut Layers, name: &str) -> anyhow::Result<()> {
        if !layer.may_go.contains(name) && !layer.watched.contains(name) {
            self.mark(libc::FAN_MARK_ADD, libc::FAN_ACCESS_PERM, &self.layers.join(name))?;
            layer.watched.insert(name.to_owned());
        }
        Ok(())
    }

    fn allow(&self, asked: &OwnedFd) -> anyhow::Result<()> {
        let answer = libc::fanotify_response { fd: asked.as_raw_fd(), response: libc::FAN_ALLOW };
        // SAFETY: the answer is as large as is said.
        let done = unsafe { libc::write(self.group.as_raw_fd(), (&raw const answer).cast(), size_of_val(&answer)) };
        // Whoever asked may have been killed meanwhile.
        ensure!(done > 0 || Error::last_os_error().kind() == ErrorKind::NotFound, "let a read go on: {}", Error::last_os_error());
        Ok(())
    }

    fn answer(&self) -> anyhow::Result<()> {
        // Room for many events, and aligned as they are.
        let mut events = [0u64; 512];
        loop {
            let mut ready = libc::pollfd { fd: self.group.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one descriptor, open as long as we are; and the buffer takes as much as is said.
            let read = unsafe {
                libc::poll(&raw mut ready, 1, -1);
                libc::read(self.group.as_raw_fd(), events.as_mut_ptr().cast(), size_of_val(&events))
            };
            if read < 0 {
                match Error::last_os_error() {
                    error if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => continue,
                    error => return Err(error).context("hear of reads"),
                }
            }
            let mut at = 0;
            while at + size_of::<libc::fanotify_event_metadata>() <= read as usize {
                // SAFETY: the kernel wrote an event here, whole, at a multiple of eight bytes.
                let event = unsafe { events.as_ptr().cast::<u8>().add(at).cast::<libc::fanotify_event_metadata>().read() };
                ensure!(event.vers == libc::FANOTIFY_METADATA_VERSION, "the kernel tells of reads in another way: version {}", event.vers);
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
        let mut names = path.strip_prefix(&self.layers).unwrap_or(Path::new("")).iter().filter_map(|name| name.to_str());
        if let Some(name) = names.next() {
            let mut layer = self.layer();
            if event.mask & libc::FAN_OPEN_PERM != 0 {
                // A name the storage server gives its own corners begins with what no layer's does.
                if !name.starts_with('%') && !name.ends_with(" (deleted)") {
                    self.watch(&mut layer, name)?;
                }
            } else if !layer.may_go.contains(name) && thread(event.pid).starts_with(PUSH) {
                layer.waiting.entry(name.to_owned()).or_default().push(about);
                return Ok(());
            }
        }
        self.allow(&about)
    }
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
