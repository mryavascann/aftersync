//! The kernel side, held by pins: loaded once, it stays when the program that loaded it is gone, and the next one goes on
//! with what it finds.
use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use libbpf_rs::{MapCore, MapFlags, MapHandle, ObjectBuilder, Program, RingBufferBuilder};

/// As `NAME` and `LAYERS` on the kernel side.
const NAME: usize = 64;
const LAYERS: usize = 64;
/// What `know` says of a layer that is being made.
const AGAIN: u32 = 2;
const QUEUE: &str = "aftersync";
/// The numbers of the frames sent through a queue, as `NUMBER` on the kernel side.
const NUMBER: u32 = 0x0fff_ffff;
/// How long what waits has to get out once it is let go: it takes milliseconds, unless the server is very busy.
const OUT: Duration = Duration::from_secs(3);
/// After this one that left its queue and is not back at the tap was lost on the way.
const LOST: Duration = Duration::from_millis(50);

/// A layer that never is, in the scope of a machine that nothing may leave: what it writes is not seen.
pub const UNSEEN: &str = "%unseen";
/// Another, for a machine with a layer that could not be noted as open.
pub const UNNOTED: &str = "%unnoted";
/// The most a card of the pair can carry: what fits a tap fits the queue.
const MTU: &str = "65535";

static OBJECT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/aftersync.bpf.o"));

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct RawHost {
    directory: u64,
    device: u32,
    strangers: u32,
    epoch: u64,
    blind: u64,
    crowd: u32,
    open: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct RawGate {
    lock: u32,
    tap: u32,
    queue: [u64; 2],
    sent: u32,
    given: u32,
    back: u32,
    pad: u32,
    given_at: u64,
    waiting: u64,
    waited: u64,
    dropped: u64,
    sum_ns: u64,
    longest_ns: u64,
    since: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawScope {
    layers: u32,
    pad: u32,
    layer: [[u8; NAME]; LAYERS],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawKnown {
    layer: [u8; NAME],
    written: u64,
    durable: u64,
}

/// The front of a layer's record; its marks are the kernel's own business.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawLayer {
    lock: u32,
    known: u32,
    written: u64,
    durable: u64,
    settled: u64,
}

/// What the kernel side knows of one layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerLook {
    pub name: String,
    pub known: bool,
    pub written: u64,
    pub durable: u64,
}

/// How one machine's gate does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateLook {
    pub tap: String,
    pub waiting: u64,
    /// How long the frame at the head has waited so far.
    pub oldest: Duration,
    pub waited: u64,
    pub dropped: u64,
    pub mean: Duration,
    pub longest: Duration,
    /// The layers it waits for; none until it has been told, and then it lets nothing go.
    pub layers: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostLook {
    pub strangers: u32,
    pub blind: u64,
}

pub struct Kernel {
    pins: PathBuf,
    hosts: MapHandle,
    layers: MapHandle,
    scopes: MapHandle,
    sides: MapHandle,
    gates: MapHandle,
    events: MapHandle,
    wrote: OwnedFd,
    know: OwnedFd,
    leaving: OwnedFd,
    back: OwnedFd,
}

fn bytes<T: Copy>(value: &T) -> &[u8] {
    // SAFETY: every `T` here is `repr(C)` without padding, read for its own length.
    unsafe { std::slice::from_raw_parts(std::ptr::from_ref(value).cast(), size_of::<T>()) }
}

fn value<T: Copy>(from: &[u8]) -> anyhow::Result<T> {
    ensure!(
        from.len() >= size_of::<T>(),
        "the kernel side keeps {} bytes where {} are read",
        from.len(),
        size_of::<T>()
    );
    // SAFETY: long enough, any bytes make a `T`, and the read asks for no alignment.
    Ok(unsafe { std::ptr::read_unaligned(from.as_ptr().cast()) })
}

fn name(of: &str) -> anyhow::Result<[u8; NAME]> {
    ensure!(!of.is_empty() && of.len() < NAME, "a layer's name of {} bytes: {of:?}", of.len());
    let mut name = [0; NAME];
    name[..of.len()].copy_from_slice(of.as_bytes());
    Ok(name)
}

fn text(name: &[u8]) -> String {
    String::from_utf8_lossy(name.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned()
}

fn index(card: &str) -> anyhow::Result<u32> {
    let at = format!("/sys/class/net/{card}/ifindex");
    std::fs::read_to_string(&at).with_context(|| at.clone())?.trim().parse().with_context(|| at)
}

fn card(index: u32) -> Option<String> {
    let mut name = [0u8; libc::IF_NAMESIZE];
    // SAFETY: the kernel writes at most `IF_NAMESIZE` bytes, its end mark among them.
    let found = unsafe { libc::if_indextoname(index, name.as_mut_ptr().cast()) };
    (!found.is_null()).then(|| text(&name))
}

fn run(program: &str, arguments: &[&str]) -> anyhow::Result<()> {
    let done = Command::new(program).args(arguments).output().with_context(|| program.to_owned())?;
    ensure!(
        done.status.success(),
        "{program} {}: {}",
        arguments.join(" "),
        String::from_utf8_lossy(&done.stderr).trim()
    );
    Ok(())
}

fn pin(fd: i32, at: &Path) -> anyhow::Result<()> {
    let path = CString::new(at.as_os_str().as_bytes())?;
    // SAFETY: both are alive for the call.
    match unsafe { libbpf_rs::libbpf_sys::bpf_obj_pin(fd, path.as_ptr()) } {
        0 => Ok(()),
        error => Err(std::io::Error::from_raw_os_error(-error)).with_context(|| format!("pin {}", at.display())),
    }
}

/// The name of this build's kernel side.
fn build() -> String {
    let sum = OBJECT
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    format!("build-{sum:016x}")
}

/// A directory by what the kernel side sees of it: its number, and its file system's. `stat` gives another number for the file
/// system on btrfs, that of the subvolume.
fn place(directory: &Path) -> anyhow::Result<(u64, u32)> {
    let at = File::open(directory).with_context(|| directory.display().to_string())?;
    let about = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", at.as_raw_fd()))?;
    let mount = about.lines().find_map(|line| line.strip_prefix("mnt_id:")).context("which mount is it on")?.trim();
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
    let device = mounts
        .lines()
        .map(|line| line.split(' ').collect::<Vec<_>>())
        .find(|fields| fields[0] == mount)
        .and_then(|fields| {
            let (major, minor) = fields.get(2)?.split_once(':')?;
            // As the kernel keeps it: twelve bits of major, twenty of minor.
            Some((major.parse::<u32>().ok()? << 20) | minor.parse::<u32>().ok()?)
        })
        .with_context(|| format!("which device is {} on", directory.display()))?;
    Ok((at.metadata()?.ino(), device))
}

/// The taps that a link with a name like this is pinned for.
fn linked(pins: &Path, begin: &'static str) -> impl Iterator<Item = u32> {
    let links = std::fs::read_dir(pins.join("links")).into_iter().flatten().flatten();
    links.filter_map(move |link| link.file_name().to_str()?.strip_prefix(begin)?.parse().ok())
}

impl Kernel {
    /// Whether what is pinned there is of this build and whole, by a directory with the name of its kernel side: it is made
    /// last.
    fn is_ours(pins: &Path) -> bool {
        pins.join(build()).exists()
    }

    /// What is pinned under `pins`, to look at. None when nothing is.
    pub fn standing(pins: &Path) -> anyhow::Result<Option<Self>> {
        if !pins.try_exists().with_context(|| pins.display().to_string())? {
            return Ok(None);
        }
        ensure!(
            Self::is_ours(pins),
            "the gates here are of another build of aftersync, or half made: `aftersync on` puts its own there"
        );
        Self::open(pins).map(Some)
    }

    /// What is pinned under `pins`, to go on with. None when it is of another build, or not whole, or not of this directory:
    /// what was seen of another is of no use.
    pub fn going_on(pins: &Path, directory: &Path) -> anyhow::Result<Option<Self>> {
        let at = place(directory)?;
        let kernel = Some(pins).filter(|pins| Self::is_ours(pins)).and_then(|pins| Self::open(pins).ok());
        Ok(kernel.filter(|kernel| kernel.host().is_ok_and(|host| (host.directory, host.device) == at)))
    }

    /// Goes on with what is pinned under `pins`, or loads the kernel side and pins it there. Then there is a while without
    /// gates. `directory` is where the storage server keeps its layers.
    pub fn up(pins: &Path, directory: &Path) -> anyhow::Result<Self> {
        if let Some(kernel) = Self::going_on(pins, directory)? {
            return Ok(kernel);
        }
        // What waits there is dropped. It is sent again, and waits at the new gates then for what it needs.
        Self::take_away(pins).context("take away what an earlier one left")?;
        Self::load(pins, place(directory)?).with_context(|| format!("load the kernel side into {}", pins.display()))?;
        Self::open(pins)
    }

    /// Lets go of all that waits, and takes everything out of the kernel.
    pub fn off(pins: &Path) -> anyhow::Result<()> {
        if pins.try_exists().with_context(|| pins.display().to_string())? {
            Self::not_whole(pins)?;
            if let Err(error) = Self::open(pins).and_then(|kernel| kernel.release()) {
                eprintln!("what waited is dropped, and TCP sends it again after a while: {error:#}");
            }
        }
        Self::take_away(pins)
    }

    /// Nobody goes on with it from here on.
    fn not_whole(pins: &Path) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(pins)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with("build-") {
                std::fs::remove_dir(entry.path())?;
            }
        }
        Ok(())
    }

    /// Takes everything out of the kernel that is pinned under `pins`, whichever build it is of and however much of it there
    /// is: what says that it is whole first, then what stands at the taps, then their queues' cards with what waits there, then
    /// the programs and what they kept. Cut short, it is done again by the next one.
    fn take_away(pins: &Path) -> anyhow::Result<()> {
        if !pins.try_exists().with_context(|| pins.display().to_string())? {
            return Ok(());
        }
        Self::not_whole(pins)?;
        let taps: BTreeSet<u32> = linked(pins, "leaving-").chain(linked(pins, "back-")).collect();
        for tap in linked(pins, "leaving-") {
            std::fs::remove_file(pins.join(format!("links/leaving-{tap}")))?;
        }
        for tap in taps {
            let _ = run("ip", &["link", "del", &format!("as{tap}")]);
        }
        std::fs::remove_dir_all(pins).with_context(|| format!("{} stays", pins.display()))
    }

    /// Lets go of all that waits, and returns once it is out. With their queues' cards those frames would be gone.
    fn release(&self) -> anyhow::Result<()> {
        ensure!(self.hosts.value_size() as usize == size_of::<RawHost>(), "the gates are of another build");
        // What else is in there does not count any more.
        let host = RawHost { open: 1, ..self.host()? };
        self.hosts.update(&0u32.to_ne_bytes(), bytes(&host), MapFlags::ANY)?;
        let (began, mut empty) = (Instant::now(), None::<Instant>);
        while began.elapsed() < OUT {
            let gates: Vec<RawGate> = self
                .gates
                .keys()
                .filter_map(|key| value(&self.gates.lookup(&key, MapFlags::ANY).ok()??).ok())
                .collect();
            if gates.iter().any(|gate| gate.waiting > 0) {
                empty = None;
            } else if gates.iter().all(|gate| (gate.sent ^ gate.back) & NUMBER == 0)
                || empty.get_or_insert_with(Instant::now).elapsed() > LOST
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        bail!("not all of it was out after {OUT:?}")
    }

    fn open(pins: &Path) -> anyhow::Result<Self> {
        let map = |name: &str| {
            MapHandle::from_pinned_path(pins.join("maps").join(name)).with_context(|| format!("the map {name}"))
        };
        let program = |name: &str| {
            Program::fd_from_pinned_path(pins.join("programs").join(name))
                .with_context(|| format!("the program {name}"))
        };
        Ok(Self {
            hosts: map("hosts")?,
            layers: map("layers")?,
            scopes: map("scopes")?,
            sides: map("sides")?,
            gates: map("gates")?,
            events: map("events")?,
            wrote: program("wrote")?,
            know: program("know")?,
            leaving: program("leaving")?,
            back: program("back")?,
            pins: pins.to_owned(),
        })
    }

    fn load(pins: &Path, (directory, device): (u64, u32)) -> anyhow::Result<()> {
        for part in ["maps", "programs", "links"] {
            std::fs::create_dir_all(pins.join(part))?;
        }
        let mut object = ObjectBuilder::default().open_memory(OBJECT)?.load()?;
        for mut map in object.maps_mut() {
            let name = map.name().to_string_lossy().into_owned();
            if name == QUEUE {
                map.attach_struct_ops().context("register the packet queue")?.pin(pins.join("links/queue"))?;
            } else if !name.contains('.') {
                if name == "hosts" {
                    let host = RawHost { directory, device, epoch: 1, ..RawHost::default() };
                    map.update(&0u32.to_ne_bytes(), bytes(&host), MapFlags::ANY)?;
                }
                map.pin(pins.join("maps").join(&name))?;
            }
        }
        for mut program in object.progs_mut() {
            let name = program.name().to_string_lossy().into_owned();
            if name == "wrote" {
                program.attach().context("watch the storage server's writes")?.pin(pins.join("links/wrote"))?;
            }
            if ["wrote", "know", "leaving", "back"].contains(&name.as_str()) {
                program.pin(pins.join("programs").join(name))?;
            }
        }
        Ok(std::fs::create_dir(pins.join(build()))?)
    }

    /// How many writes went by unseen. The kernel does not begin a program on a processor where it was cut into and is not done,
    /// and counts how often that was.
    pub fn missed(&self) -> anyhow::Result<u64> {
        let mut about = libbpf_rs::libbpf_sys::bpf_prog_info::default();
        let mut length = size_of_val(&about) as u32;
        // SAFETY: the descriptor is ours, and the kernel writes no more than `length` bytes.
        let failed = unsafe {
            libbpf_rs::libbpf_sys::bpf_prog_get_info_by_fd(self.wrote.as_raw_fd(), &raw mut about, &raw mut length)
        };
        ensure!(failed == 0, "how many writes were missed: {}", std::io::Error::from_raw_os_error(-failed));
        Ok(about.recursion_misses)
    }

    fn host(&self) -> anyhow::Result<RawHost> {
        value(&self.hosts.lookup(&0u32.to_ne_bytes(), MapFlags::ANY)?.context("the kernel side has no host")?)
    }

    fn stand(&self, program: &OwnedFd, card: u32, name: &str) -> anyhow::Result<()> {
        let options = libbpf_rs::libbpf_sys::bpf_link_create_opts {
            sz: size_of::<libbpf_rs::libbpf_sys::bpf_link_create_opts>() as _,
            flags: libbpf_rs::libbpf_sys::BPF_F_BEFORE,
            ..Default::default()
        };
        // SAFETY: the descriptor and the options are alive for the call.
        let link = unsafe {
            libbpf_rs::libbpf_sys::bpf_link_create(
                program.as_raw_fd(),
                card as i32,
                libbpf_rs::libbpf_sys::BPF_TCX_INGRESS,
                &raw const options,
            )
        };
        // It stands there already, from when the rest of the gate could not be made.
        if link == -libc::EEXIST {
            return Ok(());
        }
        if link < 0 {
            return Err(std::io::Error::from_raw_os_error(-link)).with_context(|| format!("attach {name}"));
        }
        // SAFETY: a new descriptor that nobody else has.
        let link = unsafe { OwnedFd::from_raw_fd(link) };
        let at = self.pins.join("links").join(name);
        // One left by a card that is gone, whose index this one has now.
        let _ = std::fs::remove_file(&at);
        pin(link.as_raw_fd(), &at)
    }

    /// The first step of a gate, and a quick one: it stops all that a machine says, for one that was woken or copied speaks
    /// soon after its tap is there.
    pub fn stop(&self, tap: &str) -> anyhow::Result<()> {
        let at = index(tap)?;
        self.stand(&self.leaving, at, &format!("leaving-{at}")).with_context(|| format!("hold what {tap} sends"))
    }

    /// Puts a gate at a machine's tap. Until its scope is set, everything waits. When it cannot be made whole, the first step
    /// of it stays, and the machine is silent.
    pub fn gate(&self, tap: &str) -> anyhow::Result<()> {
        let at = index(tap)?;
        if self.is_gated(at) {
            return Ok(());
        }
        self.stop(tap)?;
        if self.side_of(at).is_some() {
            self.drop_queue(at);
        }
        self.queue(at).with_context(|| format!("a gate at {tap}"))
    }

    /// Makes the queue of the tap with this index: a pair of cards, what waits standing in front of the first.
    fn queue(&self, tap: u32) -> anyhow::Result<()> {
        let (side, end) = (format!("as{tap}"), format!("ab{tap}"));
        let _ = run("ip", &["link", "del", &side]);
        run("ip", &["link", "add", &side, "mtu", MTU, "type", "veth", "peer", "name", &end, "mtu", MTU])?;
        for card in [&side, &end] {
            // They carry the machine's frames, and none of the host's own.
            let _ = std::fs::write(format!("/proc/sys/net/ipv6/conf/{card}/disable_ipv6"), "1");
        }
        let (side_at, end_at) = (index(&side)?, index(&end)?);
        self.gates.update(&side_at.to_ne_bytes(), bytes(&RawGate { tap, ..RawGate::default() }), MapFlags::ANY)?;
        run("tc", &["qdisc", "replace", "dev", &side, "root", "handle", "1:", QUEUE])?;
        self.stand(&self.back, end_at, &format!("back-{tap}"))?;
        self.sides.update(&end_at.to_ne_bytes(), &side_at.to_ne_bytes(), MapFlags::ANY)?;
        run("ip", &["link", "set", &end, "up"])?;
        run("ip", &["link", "set", &side, "up"])?;
        Ok(self.sides.update(&tap.to_ne_bytes(), &side_at.to_ne_bytes(), MapFlags::ANY)?)
    }

    /// Takes the gate of the tap with this index away; what waits in it is dropped, as frames on a cut cable are.
    pub fn ungate(&self, tap: u32) {
        let _ = std::fs::remove_file(self.pins.join(format!("links/leaving-{tap}")));
        self.drop_queue(tap);
    }

    fn drop_queue(&self, tap: u32) {
        let side = self.side_of(tap);
        // First of all what says that the gate is whole.
        let _ = self.sides.delete(&tap.to_ne_bytes());
        let _ = std::fs::remove_file(self.pins.join(format!("links/back-{tap}")));
        for (key, other) in self.pairs(&self.sides) {
            if other == side {
                let _ = self.sides.delete(&key.to_ne_bytes());
            }
        }
        let _ = run("ip", &["link", "del", &format!("as{tap}")]);
        if let Some(side) = side {
            let _ = self.scopes.delete(&side.to_ne_bytes());
            let _ = self.gates.delete(&side.to_ne_bytes());
        }
    }

    fn pairs(&self, map: &MapHandle) -> Vec<(u32, Option<u32>)> {
        map.keys()
            .filter_map(|key| Some((value(&key).ok()?, map.lookup(&key, MapFlags::ANY).ok()??)))
            .map(|(key, found)| (key, value(&found).ok()))
            .collect()
    }

    fn side_of(&self, tap: u32) -> Option<u32> {
        self.gates.keys().find_map(|key| {
            let gate: RawGate = value(&self.gates.lookup(&key, MapFlags::ANY).ok()??).ok()?;
            (gate.tap == tap).then(|| value(&key).ok())?
        })
    }

    /// Whether the last step of making a gate there was reached, and none of taking it away. One whose making was cut short
    /// lets nothing by.
    pub fn is_gated(&self, tap: u32) -> bool {
        matches!(self.sides.lookup(&tap.to_ne_bytes(), MapFlags::ANY), Ok(Some(_))) && self.is_stopped(tap)
    }

    /// Whether what stops a machine's words stands at its tap, with the rest of a gate or without.
    pub fn is_stopped(&self, tap: u32) -> bool {
        self.pins.join(format!("links/leaving-{tap}")).exists()
    }

    /// The taps that have a gate, or part of one, by index.
    pub fn gated(&self) -> BTreeSet<u32> {
        self.gates
            .keys()
            .filter_map(|key| value::<RawGate>(&self.gates.lookup(&key, MapFlags::ANY).ok()??).ok())
            .map(|gate| gate.tap)
            .chain(linked(&self.pins, "leaving-"))
            .collect()
    }

    /// Says which layers are under the machine at this tap: what it says waits for all that is on its way in them. With one
    /// that cannot be watched it says nothing at all any more, and that is an error.
    pub fn scope(&self, tap: &str, layers: &[String]) -> anyhow::Result<()> {
        let side = self.side_of(index(tap)?).with_context(|| format!("no gate at {tap}"))?;
        let mut scope = RawScope { layers: layers.len() as u32, pad: 0, layer: [[0; NAME]; LAYERS] };
        let mut named = Ok(());
        for (place, layer) in scope.layer.iter_mut().zip(layers) {
            match name(layer) {
                Ok(name) => *place = name,
                Err(error) => (named, scope.layers) = (Err(error), u32::MAX),
            }
        }
        self.scopes.update(&side.to_ne_bytes(), bytes(&scope), MapFlags::ANY)?;
        named?;
        ensure!(
            layers.len() <= LAYERS,
            "{} layers under one machine are not whole in the pool, and at most {LAYERS} can be watched: all it sends is held",
            layers.len()
        );
        Ok(())
    }

    /// Takes a layer in: its machine's scope is set. `found` is what its files say was written and is in the pool, for a
    /// layer that was there before the kernel side was.
    pub fn know(&self, layer: &str, found: Option<(u64, u64)>) -> anyhow::Result<()> {
        let (written, durable) = found.unwrap_or_default();
        let mut known = RawKnown { layer: name(layer)?, written, durable };
        let mut options = libbpf_rs::libbpf_sys::bpf_test_run_opts {
            sz: size_of::<libbpf_rs::libbpf_sys::bpf_test_run_opts>() as _,
            ctx_in: std::ptr::from_mut(&mut known).cast(),
            ctx_size_in: size_of::<RawKnown>() as u32,
            ..Default::default()
        };
        let mut done = 0;
        // Again when the layer is being made at this very moment.
        for _ in 0..100 {
            // SAFETY: the descriptor, the context and the options are alive for the call.
            done = unsafe { libbpf_rs::libbpf_sys::bpf_prog_test_run_opts(self.know.as_raw_fd(), &raw mut options) };
            if done != 0 || options.retval != AGAIN {
                break;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
        ensure!(
            done == 0,
            "the kernel side did not take the layer {layer}: {}",
            std::io::Error::from_raw_os_error(-done)
        );
        ensure!(options.retval == 0, "the kernel side has no room for the layer {layer}");
        Ok(())
    }

    /// Forgets a layer that is under no machine any more.
    pub fn forget(&self, layer: &str) -> anyhow::Result<()> {
        Ok(self.layers.delete(&name(layer)?)?)
    }

    /// Readable when there are strangers to be read.
    pub fn event_fd(&self) -> i32 {
        self.events.as_fd().as_raw_fd()
    }

    /// Layers written since the last call that nobody has said whose they are, waiting up to `wait` for the first.
    pub fn strangers(&self, wait: Duration) -> anyhow::Result<Vec<String>> {
        let found = std::cell::RefCell::new(Vec::new());
        let mut ring = RingBufferBuilder::new();
        ring.add(&self.events, |event| {
            found.borrow_mut().push(text(event));
            0
        })?;
        ring.build()?.poll(wait)?;
        Ok(found.into_inner())
    }

    pub fn look(&self) -> anyhow::Result<HostLook> {
        let host = self.host()?;
        Ok(HostLook { strangers: host.strangers, blind: host.blind })
    }

    pub fn layers(&self) -> anyhow::Result<Vec<LayerLook>> {
        let mut layers = Vec::new();
        for key in self.layers.keys() {
            let Some(found) = self.layers.lookup(&key, MapFlags::ANY)? else {
                continue;
            };
            let layer: RawLayer = value(&found)?;
            layers.push(LayerLook {
                name: text(&key),
                known: layer.known != 0,
                written: layer.written,
                durable: layer.durable,
            });
        }
        layers.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(layers)
    }

    pub fn gates(&self) -> anyhow::Result<Vec<GateLook>> {
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the clock the kernel side reads, written into a value of ours.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut now) };
        let now = now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64;
        let mut gates = Vec::new();
        for key in self.gates.keys() {
            let Some(found) = self.gates.lookup(&key, MapFlags::ANY)? else {
                continue;
            };
            let gate: RawGate = value(&found)?;
            let layers = match self.scopes.lookup(&key, MapFlags::ANY)? {
                Some(found) => {
                    let scope: RawScope = value(&found)?;
                    Some(scope.layer.iter().take(scope.layers as usize).map(|layer| text(layer)).collect())
                }
                None => None,
            };
            gates.push(GateLook {
                tap: card(gate.tap).unwrap_or_else(|| format!("gone, {}", gate.tap)),
                waiting: gate.waiting,
                oldest: Duration::from_nanos(if gate.since == 0 { 0 } else { now.saturating_sub(gate.since) }),
                waited: gate.waited,
                dropped: gate.dropped,
                mean: Duration::from_nanos(gate.sum_ns / gate.waited.max(1)),
                longest: Duration::from_nanos(gate.longest_ns),
                layers,
            });
        }
        gates.sort_by(|a, b| a.tap.cmp(&b.tap));
        Ok(gates)
    }

    pub fn down(self) -> anyhow::Result<()> {
        let pins = self.pins.clone();
        drop(self);
        Self::off(&pins)
    }
}
