//! The kernel side against a machine and a storage server of our own making: a tap we speak into, and files written the way
//! the storage server writes them. Needs root and a kernel from 6.17: `sudo cargo test --test kernel -- --ignored --test-threads=1`.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use aftersync::keep::{IDLE, Keeper, Places};
use aftersync::kernel::{Kernel, UNSEEN};
use aftersync::mend::{Here, Home, State};
use aftersync::order::Order;

const SOON: Duration = Duration::from_millis(150);

struct Storage(PathBuf);

impl Storage {
    fn new() -> Self {
        let at = std::env::temp_dir().join(format!("aftersync-{}/layers", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Self(at)
    }

    /// The machine's write lands in the layer's log, its last byte at `end`.
    fn write(&self, layer: &str, end: u64) {
        let segment = (end - 1) / (64 << 20);
        let within = end - segment * (64 << 20);
        std::fs::create_dir_all(self.0.join(layer)).unwrap();
        let log = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.0.join(layer).join(segment.to_string()))
            .unwrap();
        assert_eq!(log.write_at(&[7; 512], within - 512).unwrap(), 512);
    }

    /// The pool has the log up to `through`.
    fn push(&self, layer: &str, through: u64) {
        let mut mark = b"VXPU\x01\0\0\0tagtagta".to_vec();
        mark.extend(through.to_le_bytes());
        mark.resize(4096, 0);
        std::fs::create_dir_all(self.0.join(layer)).unwrap();
        let at = self.0.join(layer).join("pushed.new");
        File::create(&at).unwrap().write_all(&mark).unwrap();
        std::fs::rename(&at, self.0.join(layer).join("pushed")).unwrap();
    }
}

fn ip(arguments: &str) {
    let done = Command::new("ip").args(arguments.split(' ')).output().unwrap();
    assert!(done.status.success(), "ip {arguments}: {}", String::from_utf8_lossy(&done.stderr));
}

/// A machine: what is written into its tap is what it says. Someone outside listens.
struct Machine {
    tap: File,
    name: String,
    outside: UdpSocket,
    frame: Vec<u8>,
}

impl Machine {
    fn new(number: u8) -> Self {
        let tap = OpenOptions::new().read(true).write(true).open("/dev/net/tun").unwrap();
        let name = format!("astest{number}");
        let mut asked = [0u8; 40];
        asked[..name.len()].copy_from_slice(name.as_bytes());
        asked[16..18].copy_from_slice(&(libc::IFF_TAP as u16 | libc::IFF_NO_PI as u16).to_ne_bytes());
        assert_eq!(
            unsafe { libc::ioctl(tap.as_raw_fd(), libc::TUNSETIFF, asked.as_mut_ptr()) },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        ip(&format!("link set {name} address 02:00:00:00:01:{number:02x}"));
        // udev has its own idea of a new card's address; it speaks before we do.
        let _ = Command::new("udevadm").arg("settle").status();
        ip(&format!("addr add 10.231.{number}.1/24 dev {name}"));
        ip(&format!("link set {name} up"));
        let outside = UdpSocket::bind((format!("10.231.{number}.1"), 7000)).unwrap();
        let mac: Vec<u8> = std::fs::read_to_string(format!("/sys/class/net/{name}/address"))
            .unwrap()
            .trim()
            .split(':')
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect();
        let mut frame = mac;
        frame.extend([2, 0, 0, 0, 0, number, 8, 0]);
        frame.extend([0x45, 0, 0, 32, 0, 0, 0, 0, 64, 17, 0, 0, 10, 231, number, 2, 10, 231, number, 1]);
        let mut sum: u32 = frame[14..34].chunks(2).map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]]))).sum();
        sum = (sum & 0xffff) + (sum >> 16);
        let sum = !((sum & 0xffff) + (sum >> 16)) as u16;
        frame[24..26].copy_from_slice(&sum.to_be_bytes());
        frame.extend([0x1b, 0x58, 0x1b, 0x58, 0, 12, 0, 0]);
        Self { tap, name, outside, frame }
    }

    fn say(&self, word: u32) {
        let frame = [&self.frame[..], &word.to_be_bytes()].concat();
        assert_eq!((&self.tap).write(&frame).unwrap(), frame.len());
    }

    /// Everything heard outside before nothing is heard for `quiet`.
    fn heard(&self, quiet: Duration) -> Vec<u32> {
        self.outside.set_read_timeout(Some(quiet)).unwrap();
        let mut words = Vec::new();
        let mut word = [0; 4];
        while self.outside.recv(&mut word).is_ok() {
            words.push(u32::from_be_bytes(word));
        }
        words
    }
}

struct Lab {
    storage: Storage,
    kernel: Option<Kernel>,
}

impl Lab {
    fn new() -> Self {
        let storage = Storage::new();
        let pins = PathBuf::from("/sys/fs/bpf/aftersync-test");
        let _ = Kernel::off(&pins);
        let kernel = match Kernel::up(&pins, &storage.0) {
            Ok(kernel) => Some(kernel),
            // The other tests would only say the same.
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(1);
            }
        };
        Self { storage, kernel }
    }

    fn kernel(&self) -> &Kernel {
        self.kernel.as_ref().unwrap()
    }

    /// A machine with a gate over these layers.
    fn gated(&self, number: u8, layers: &[&str]) -> Machine {
        let machine = Machine::new(number);
        for layer in layers {
            self.kernel().know(layer, None).unwrap();
        }
        self.kernel().gate(&machine.name).unwrap_or_else(|error| panic!("{error:#}"));
        self.kernel()
            .scope(&machine.name, &layers.iter().map(|layer| (*layer).to_owned()).collect::<Vec<_>>())
            .unwrap();
        machine
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        drop(self.kernel.take());
        let _ = Kernel::off(pins());
        let _ = std::fs::remove_dir_all(self.storage.0.parent().unwrap());
    }
}

#[test]
#[ignore = "needs root"]
fn with_nothing_on_its_way_a_frame_goes_on_untouched() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1]);
    lab.storage.write("lyr_a", 8192);
    lab.storage.push("lyr_a", 8192);
    machine.say(2);
    assert_eq!(machine.heard(SOON), [2]);
    assert_eq!(lab.kernel().gates().unwrap()[0].waited, 0, "none was sent through the queue");
}

#[test]
#[ignore = "needs root"]
fn a_frame_waits_for_what_was_written_before_it_and_for_no_more() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    lab.storage.write("lyr_a", 12288);
    machine.say(2);
    machine.say(3);
    lab.storage.write("lyr_a", 16384);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_a", 8191);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "a byte short is short");
    lab.storage.push("lyr_a", 8192);
    assert_eq!(machine.heard(SOON), [1]);
    lab.storage.push("lyr_a", 12288);
    assert_eq!(machine.heard(SOON), [2, 3], "what was written after them is none of their business");
    let gate = &lab.kernel().gates().unwrap()[0];
    assert_eq!((gate.waited, gate.waiting, gate.dropped), (3, 0, 0));
}

#[test]
#[ignore = "needs root"]
fn frames_keep_their_order_whatever_waits() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    for word in 0..200 {
        if word % 7 == 0 {
            lab.storage.write("lyr_a", 8192 + u64::from(word) * 512);
        }
        machine.say(word);
        if word % 50 == 49 {
            lab.storage.push("lyr_a", 8192 + u64::from(word - 40) * 512);
        }
    }
    lab.storage.push("lyr_a", 8192 + 200 * 512);
    assert_eq!(machine.heard(SOON), (0..200).collect::<Vec<_>>());
}

#[test]
#[ignore = "needs root"]
fn a_machine_waits_for_its_own_layers_and_not_for_a_neighbours() {
    let lab = Lab::new();
    let (one, other) = (lab.gated(1, &["lyr_a"]), lab.gated(2, &["lyr_b"]));
    lab.storage.write("lyr_a", 1 << 30);
    one.say(1);
    other.say(2);
    assert_eq!(other.heard(SOON), [2]);
    assert_eq!(one.heard(SOON), [] as [u32; 0]);
}

#[test]
#[ignore = "needs root"]
fn a_copy_waits_for_the_frozen_layer_it_stands_on() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_frozen", "lyr_live"]);
    lab.storage.write("lyr_frozen", 8192);
    lab.storage.write("lyr_live", 8192);
    machine.say(1);
    lab.storage.push("lyr_live", 8192);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_frozen", 8192);
    assert_eq!(machine.heard(SOON), [1]);
}

#[test]
#[ignore = "needs root"]
fn a_layer_nobody_spoke_of_is_under_every_machine_until_someone_does() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    lab.storage.write("lyr_new", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    assert_eq!(lab.kernel().strangers(SOON).unwrap(), ["lyr_new"]);
    assert_eq!(lab.kernel().look().unwrap().strangers, 1);
    lab.kernel().scope(&machine.name, &["lyr_a".to_owned(), "lyr_new".to_owned()]).unwrap();
    lab.kernel().know("lyr_new", None).unwrap();
    lab.kernel().know("lyr_new", None).unwrap();
    assert_eq!(lab.kernel().look().unwrap().strangers, 0, "counted out once, however often it is said");
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "it was under this machine all along");
    lab.storage.push("lyr_new", 8192);
    assert_eq!(machine.heard(SOON), [1]);
}

#[test]
#[ignore = "needs root"]
fn what_was_on_its_way_before_we_came_counts() {
    let lab = Lab::new();
    let machine = Machine::new(1);
    lab.kernel().gate(&machine.name).unwrap();
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "a gate without a scope lets nothing go");
    lab.kernel().scope(&machine.name, &["lyr_old".to_owned()]).unwrap();
    lab.kernel().know("lyr_old", Some((20480, 8192))).unwrap();
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_old", 20480);
    assert_eq!(machine.heard(SOON), [1]);
}

#[test]
#[ignore = "needs root"]
fn with_our_program_gone_frames_still_wait_and_still_leave() {
    let mut lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    drop(lab.kernel.take());
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_a", 8192);
    assert_eq!(machine.heard(SOON), [1]);
    let next = Kernel::up("/sys/fs/bpf/aftersync-test".as_ref(), &lab.storage.0).unwrap();
    assert_eq!(next.gates().unwrap()[0].waited, 1, "the next one goes on with what it finds");
    lab.kernel = Some(next);
}

#[test]
#[ignore = "needs root"]
fn more_moments_than_a_layer_has_room_for_are_never_taken_for_settled_too_soon() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    for word in 0..200 {
        lab.storage.write("lyr_a", 8192 + u64::from(word) * 4096);
        machine.say(word);
    }
    for word in 0..200u32 {
        lab.storage.push("lyr_a", 8192 + u64::from(word) * 4096);
        std::thread::sleep(Duration::from_millis(2));
        if word % 20 == 0 {
            let heard = machine.heard(Duration::from_millis(5));
            assert!(heard.iter().all(|heard| *heard <= word), "{heard:?} with only {word} in the pool");
        }
    }
    machine.heard(SOON);
    assert_eq!(lab.kernel().gates().unwrap()[0].waited, 200);
}

#[test]
#[ignore = "needs root"]
fn writes_that_are_not_the_machines_do_not_count() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("virtax-chunks".to_owned())
            .spawn_scoped(scope, || lab.storage.write("lyr_a", 1 << 20))
            .unwrap();
    });
    let aside = lab.storage.0.parent().unwrap().join("elsewhere/lyr_a");
    std::fs::create_dir_all(&aside).unwrap();
    File::create(aside.join("0")).unwrap().write_all(&[1; 4096]).unwrap();
    std::fs::write(lab.storage.0.join("lyr_a/checkpoint-0"), [1; 4096]).unwrap();
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1]);
}

#[test]
#[ignore = "needs root"]
fn a_wait_ends_soon_after_the_pool_has_it() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    let mut late = Vec::new();
    for turn in 1..=100u64 {
        lab.storage.write("lyr_a", turn * 4096);
        machine.say(turn as u32);
        std::thread::sleep(Duration::from_millis(4));
        lab.storage.push("lyr_a", turn * 4096);
        let pushed = Instant::now();
        machine.outside.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        machine.outside.recv(&mut [0; 4]).unwrap();
        late.push(pushed.elapsed());
    }
    late.sort();
    println!("late by {:?} (median), {:?} (most) after waits of 4 ms", late[50], late[99]);
    assert!(late[50] < Duration::from_millis(1), "{:?}", late[50]);
}

/// The whole keeper over records of our own making.
#[test]
#[ignore = "needs root"]
fn the_keeper_finds_machines_disks_and_new_layers_by_itself() {
    let mut lab = Lab::new();
    let home = lab.storage.0.parent().unwrap().to_owned();
    let machine = Machine::new(1);
    let listing = home.join("listing");
    let write = |rows: &str| {
        std::fs::write(
            &listing,
            format!(
                "DISK\tdsk_a\nOPEN\tworker-0\nHELD\t-\nLAYER\tIS\tWHOLE\tSEGMENTS\nlyr_image\tfrozen\tyes\t1\n{rows}"
            ),
        )
        .unwrap()
    };
    write("dsk_a.1\tlive\t-\t0\n");
    let places = Places {
        layers: lab.storage.0.clone(),
        held: home.join("held.json"),
        taps: "astest".to_owned(),
        listing: vec!["cat".to_owned(), listing.display().to_string()],
    };
    let mut keeper = Keeper::new(lab.kernel.take().unwrap(), places, Home::new(&home.join("home")).unwrap()).unwrap();

    machine.say(1);
    assert_eq!(machine.heard(SOON), [1], "nobody is at the gate yet");
    assert!(look(&mut keeper) < IDLE, "a tap whose machine is not recorded yet");
    machine.say(2);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    std::fs::write(home.join("held.json"), r#"{"mch_1": {"regions": [], "taps": ["astest1"], "volumes": ["dsk_a"]}}"#)
        .unwrap();
    assert_eq!(look(&mut keeper), IDLE);
    assert_eq!(machine.heard(SOON), [2]);

    lab.storage.write("dsk_a%2e1", 8192);
    machine.say(3);
    assert_eq!(look(&mut keeper), IDLE);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("dsk_a%2e1", 8192);
    assert_eq!(machine.heard(SOON), [3]);

    // A copy of the disk is taken: the layer that was live is frozen with something on its way, and a new one is live.
    lab.storage.write("dsk_a%2e1", 12288);
    lab.storage.write("lyr_next", 8192);
    machine.say(4);
    assert!(look(&mut keeper) < IDLE, "no record says whose the new layer is");
    write("dsk_a.1\tfrozen\tno\t1\nlyr_next\tlive\t-\t0\n");
    assert_eq!(look(&mut keeper), IDLE);
    lab.storage.push("lyr_next", 8192);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "the frozen layer under it is not in the pool");
    lab.storage.push("dsk_a%2e1", 12288);
    assert_eq!(machine.heard(SOON), [4]);

    let state =
        || Home::new(&home.join("home")).unwrap().state().unwrap().unwrap().layers.into_iter().collect::<Vec<_>>();
    let _next = push(&lab.storage.0, "lyr_next", "virtax-push-lyr_next");
    for _ in 0..100 {
        keeper.pass().unwrap();
        if state().iter().any(|(_, here)| *here == Here::Synced) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state(), [("dsk_a%2e1".to_owned(), Here::Synced), ("lyr_next".to_owned(), Here::Begun)]);

    // And another copy, made as virtax makes it: recorded first, then made, then written and brought to the pool.
    lab.storage.write("lyr_next", 16384);
    write("dsk_a.1\tfrozen\tyes\t1\nlyr_next\tfrozen\tno\t1\nlyr_last\tlive\t-\t0\n");
    let last = push(&lab.storage.0, "lyr_last", "virtax-push-lyr_last");
    assert!(last.recv_timeout(SOON).is_err());
    assert!(!lab.storage.0.join("lyr_last/0").exists(), "not written before the gate knows of it");
    look(&mut keeper);
    assert_eq!(keeper.kernel().gates().unwrap()[0].layers, Some(vec!["lyr_last".to_owned(), "lyr_next".to_owned()]));
    assert!(last.recv_timeout(SOON).is_err());
    assert_eq!(keeper.kernel().look().unwrap().strangers, 0, "nobody else had to wait");
    look(&mut keeper);
    assert!(last.recv_timeout(SOON).is_err(), "the layer under it is not in the pool");
    lab.storage.push("lyr_next", 16384);
    look(&mut keeper);
    assert_eq!(last.recv_timeout(SOON).unwrap(), b"written");

    // A disk is removed while its layer is made and brought to the pool: nobody waits for what is of no disk.
    let removed = push(&lab.storage.0, "lyr_removed", "virtax-push-lyr_removed");
    let gone = (0..20).find_map(|_| {
        keeper.pass().unwrap();
        removed.recv_timeout(Duration::from_millis(20)).ok()
    });
    assert_eq!(gone.unwrap(), b"written");

    drop(machine);
    keeper.pass().unwrap();
    assert!(keeper.kernel().gated().is_empty(), "the gate goes with its tap");
    lab.kernel = Some(keeper.into_kernel());
}

/// A storage server's thread that brings a layer to the pool, as far as the kernel sees: it makes the layer as virtax does,
/// then reads what it is to bring.
fn push(layers: &Path, layer: &str, name: &str) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (at, (read, seen)) = (layers.join(layer), std::sync::mpsc::channel());
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            if !at.exists() {
                std::fs::create_dir_all(&at).unwrap();
                std::fs::write(at.join("layer"), "record").unwrap();
                std::fs::File::open(&at).unwrap().sync_all().unwrap();
                std::fs::write(at.join("0"), "written").unwrap();
            }
            let _ = read.send(std::fs::read(at.join("0")).unwrap());
        })
        .unwrap();
    seen
}

fn names(of: &[&str]) -> std::collections::BTreeSet<String> {
    of.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
#[ignore = "needs root"]
fn a_push_waits_until_its_layer_may_go_and_nothing_else_does() {
    let layers = std::env::temp_dir().join(format!("aftersync-order-{}", std::process::id()));
    std::fs::create_dir_all(&layers).unwrap();
    let order = Order::new(&layers).unwrap();
    order.meet(names(&["lyr_1", "lyr_2", "lyr_3"])).unwrap();
    // The cluster may list a layer before it is there.
    order.watch("lyr_2").unwrap();

    let upper = push(&layers, "lyr_2", "virtax-push-lyr_2");
    assert!(upper.recv_timeout(SOON).is_err(), "made just now, and nobody has said that it may go");
    assert_eq!(order.asking(), names(&["lyr_2"]));
    assert_eq!(
        push(&layers, "lyr_2", "virtax-vhost").recv_timeout(SOON).unwrap(),
        b"written",
        "the machine reads its own disk"
    );
    order.let_go(&names(&["lyr_1"])).unwrap();
    assert_eq!(push(&layers, "lyr_1", "virtax-push-lyr_1").recv_timeout(SOON).unwrap(), b"written");
    let again = push(&layers, "lyr_2", "virtax-push-lyr_2");
    assert!(upper.recv_timeout(SOON).is_err());
    order.let_go(&names(&["lyr_2"])).unwrap();
    assert_eq!(upper.recv_timeout(SOON).unwrap(), b"written");
    assert_eq!(again.recv_timeout(SOON).unwrap(), b"written");
    assert_eq!(push(&layers, "lyr_2", "virtax-push-lyr_2").recv_timeout(SOON).unwrap(), b"written", "once is enough");
    assert_eq!(order.asking(), names(&[]));
    std::fs::remove_dir_all(layers).unwrap();
}

/// The storage server was there before us, and is started again.
#[test]
#[ignore = "needs root"]
fn a_push_of_a_layer_that_was_there_before_us_waits_as_well() {
    let layers = std::env::temp_dir().join(format!("aftersync-before-{}", std::process::id()));
    std::fs::create_dir_all(&layers).unwrap();
    assert_eq!(push(&layers, "lyr_2", "virtax-push-lyr_2").recv_timeout(SOON).unwrap(), b"written");
    let order = Order::new(&layers).unwrap();
    order.watch("lyr_2").unwrap();
    let after = push(&layers, "lyr_2", "virtax-push-lyr_2");
    assert!(after.recv_timeout(SOON).is_err());
    order.let_go(&names(&["lyr_gone", "lyr_2"])).unwrap();
    assert_eq!(after.recv_timeout(SOON).unwrap(), b"written");
    std::fs::remove_dir_all(layers).unwrap();
}

#[test]
#[ignore = "needs root"]
fn a_new_layer_is_kept_from_the_storage_server_until_its_gate_knows_of_it() {
    let layers = std::env::temp_dir().join(format!("aftersync-new-{}", std::process::id()));
    std::fs::create_dir_all(&layers).unwrap();
    let order = Order::new(&layers).unwrap();
    let made = |layer: &str| push(&layers, layer, "virtax-orders");
    let rings = || {
        let mut bell = libc::pollfd { fd: order.bell(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one descriptor, open as long as the order is kept.
        unsafe { libc::poll(&raw mut bell, 1, 0) == 1 }
    };

    assert_eq!(made("dsk_a%2e18f3").recv_timeout(SOON).unwrap(), b"written", "the cluster hears of this one later");
    assert!(!rings());
    let kept = made("lyr_1");
    assert!(kept.recv_timeout(SOON).is_err());
    assert!(rings());
    assert_eq!(order.new_ones(), names(&["lyr_1"]));
    std::fs::File::open(layers.join("lyr_1")).unwrap();
    order.meet(names(&["lyr_1"])).unwrap();
    assert_eq!(kept.recv_timeout(SOON).unwrap(), b"written");
    assert_eq!(order.new_ones(), names(&[]));
    std::thread::spawn({
        let at = layers.join("lyr_1");
        move || std::fs::File::open(at).unwrap()
    })
    .join()
    .unwrap();

    let began = std::time::Instant::now();
    assert_eq!(
        made("lyr_2").recv_timeout(Duration::from_secs(3)).unwrap(),
        b"written",
        "nobody says anything, and it goes on"
    );
    assert!(began.elapsed() > Duration::from_millis(900));
    std::fs::remove_dir_all(layers).unwrap();
}

type Row<'a> = (&'a str, &'a str, &'a str);
type Rows<'a> = &'a [Row<'a>];

/// Records of machines and disks of our own making, for a keeper to read.
struct Records {
    home: PathBuf,
    layers: PathBuf,
}

impl Records {
    fn new(lab: &Lab) -> Self {
        let home = lab.storage.0.parent().unwrap().to_owned();
        Self { home, layers: lab.storage.0.clone() }
    }

    /// Every disk with its layers from the bottom up: name, `frozen` or `live`, whether it is whole.
    fn list(&self, disks: &[(&str, Rows)]) {
        let mut listing = String::new();
        for (disk, layers) in disks {
            listing += &format!("DISK\t{disk}\nOPEN\tworker-0\nHELD\t-\nLAYER\tIS\tWHOLE\tSEGMENTS\n");
            for (layer, is, whole) in *layers {
                listing += &format!("{layer}\t{is}\t{whole}\t1\n");
            }
            listing += "\n";
        }
        std::fs::write(self.home.join("listing.new"), listing).unwrap();
        std::fs::rename(self.home.join("listing.new"), self.home.join("listing")).unwrap();
    }

    fn held(&self, machines: &[(&Machine, &[&str])]) {
        let machines: Vec<String> = machines
            .iter()
            .map(|(machine, disks)| {
                format!(r#""mch_{0}": {{"regions": [], "taps": ["{0}"], "volumes": {disks:?}}}"#, machine.name)
            })
            .collect();
        std::fs::write(self.home.join("held.json"), format!("{{{}}}", machines.join(", "))).unwrap();
    }

    fn keeper(&self, lab: &mut Lab) -> Keeper {
        let places = Places {
            layers: self.layers.clone(),
            held: self.home.join("held.json"),
            taps: "astest".to_owned(),
            listing: vec!["cat".to_owned(), self.home.join("listing").display().to_string()],
        };
        Keeper::new(lab.kernel.take().unwrap(), places, Home::new(&self.home.join("home")).unwrap()).unwrap()
    }

    fn state(&self, layer: &str) -> Option<Here> {
        Home::new(&self.home.join("home")).unwrap().state().unwrap().unwrap().layers.get(layer).copied()
    }

    /// How many files a frozen layer is noted to have, at most.
    fn files_noted(&self, layer: &str) -> Option<u64> {
        let note = std::fs::read(self.home.join("home/open.json")).unwrap();
        serde_json::from_slice::<serde_json::Value>(&note).unwrap()["layers"][layer]["frozen"].as_u64()
    }

    /// The program itself, with a list that takes a while.
    fn program(&self, listing_takes: &str) -> std::process::Child {
        let slow = self.home.join("slow.sh");
        let (asked, listing) = (self.home.join("asked"), self.home.join("listing"));
        std::fs::write(&slow, format!("echo >>{}; sleep {listing_takes}; cat {}", asked.display(), listing.display()))
            .unwrap();
        let path = |name: &str| self.home.join(name).display().to_string();
        Command::new(env!("CARGO_BIN_EXE_aftersync"))
            .args(["--taps", "astest", "--pins", "/sys/fs/bpf/aftersync-test", "--listing"])
            .arg(format!("sh {}", slow.display()))
            .args(["--layers", &self.layers.display().to_string()])
            .args(["--held", &path("held.json"), "--home", &path("home"), "run"])
            .spawn()
            .unwrap()
    }
}

/// Has the keeper look until nothing is under way any more, or for a while.
fn look(keeper: &mut Keeper) -> Duration {
    let mut wait = Duration::ZERO;
    for _ in 0..100 {
        wait = keeper.pass().unwrap();
        if wait == IDLE {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    wait
}

/// Has the keeper look until something is so. Outside of a test the bell wakes it.
fn until<T>(keeper: &mut Keeper, what: &str, so: impl Fn() -> Option<T>) -> T {
    for _ in 0..200 {
        keeper.pass().unwrap();
        if let Some(so) = so() {
            return so;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("not after a second: {what}");
}

#[test]
#[ignore = "needs root"]
fn a_layer_that_the_record_calls_frozen_may_still_be_written() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_1", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    let mut keeper = records.keeper(&mut lab);
    lab.storage.write("lyr_1", 8192);
    lab.storage.push("lyr_1", 8192);
    look(&mut keeper);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1]);

    // The cluster has agreed to a copy. The storage server makes the new layer, and has not sealed the old one yet.
    records.list(&[("dsk_a", &[("lyr_1", "frozen", "no"), ("lyr_2", "live", "-")])]);
    let made = push(&lab.storage.0, "lyr_2", "virtax-orders");
    assert_eq!(until(&mut keeper, "the new layer is made", || made.try_recv().ok()), b"written");
    lab.storage.push("lyr_2", 4096);
    for _ in 0..20 {
        look(&mut keeper);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(records.state("lyr_1"), Some(Here::Begun), "what is synced now may be written after it");
    lab.storage.write("lyr_1", 12288);
    machine.say(2);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "it wrote to the old layer, and that is on its way");
    lab.storage.push("lyr_1", 12288);
    assert_eq!(machine.heard(SOON), [2]);

    // It brings a layer to the pool only once the one under it is sealed.
    lab.storage.write("lyr_1", 16384);
    let next = push(&lab.storage.0, "lyr_2", "virtax-push-lyr_2");
    look(&mut keeper);
    assert!(next.recv_timeout(SOON).is_err());
    lab.storage.push("lyr_1", 16384);
    assert_eq!(until(&mut keeper, "the push goes on", || next.try_recv().ok()), b"written");
    until(&mut keeper, "the old layer is synced", || (records.state("lyr_1") == Some(Here::Synced)).then_some(()));
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn what_was_read_back_from_the_pool_is_not_on_its_way_to_it() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a", "dsk_b"])]);
    // The storage server opened the second disk's layer from the pool: its own log begins in the file after what is there.
    let at = lab.storage.0.join("lyr_b");
    std::fs::create_dir_all(&at).unwrap();
    let mut record = b"VXLL\x01\0\x05\0".to_vec();
    for number in [64u64 << 20, 1 << 20, 64 << 20] {
        record.extend(number.to_le_bytes());
    }
    record.extend(b"lyr_b\0\0\0\0");
    std::fs::write(at.join("layer"), record).unwrap();
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("virtax-chunks".to_owned())
            .spawn_scoped(scope, || lab.storage.write("lyr_b", 1 << 20))
            .unwrap();
    });
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1], "nothing it wrote is on its way");
    lab.storage.write("lyr_b", (64 << 20) + 8192);
    machine.say(2);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_b", (64 << 20) + 8192);
    assert_eq!(machine.heard(SOON), [2]);
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_machine_with_more_layers_than_a_gate_can_watch_stops_nobody_else() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    let names: Vec<String> = (0..70).map(|number| format!("lyr_{number:02}")).collect();
    let chain = |whole: usize| -> Vec<Row> {
        names
            .iter()
            .enumerate()
            .map(|(number, name)| match number {
                69 => (name.as_str(), "live", "-"),
                _ => (name.as_str(), "frozen", if number < whole { "yes" } else { "no" }),
            })
            .collect()
    };
    records.list(&[("dsk_a", &chain(0)), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    for name in &names {
        lab.storage.write(name, 8192);
    }
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    machine.say(1);
    other.say(2);
    assert_eq!(other.heard(SOON), [2]);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    let second = push(&lab.storage.0, "lyr_01", "virtax-push-lyr_01");
    look(&mut keeper);
    assert!(second.recv_timeout(SOON).is_err());
    lab.storage.push("lyr_00", 8192);
    let brought = until(&mut keeper, "the pushes go on, or it would never get better", || second.try_recv().ok());
    assert_eq!(brought.len(), 8192);
    for name in &names {
        lab.storage.push(name, 8192);
    }
    records.list(&[("dsk_a", &chain(69)), ("dsk_b", &[("lyr_b", "live", "-")])]);
    let heard = until(&mut keeper, "it speaks", || machine.heard(Duration::from_millis(5)).first().copied());
    assert_eq!(heard, 1);
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn with_our_program_gone_a_new_layer_holds_nobody_for_good() {
    let mut lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    drop(lab.kernel.take());
    for turn in 1..=3u32 {
        lab.storage.write("lyr_new", u64::from(turn) * 8192);
        machine.say(turn);
        assert_eq!(machine.heard(SOON), [] as [u32; 0], "it may be this machine's");
        lab.storage.push("lyr_new", u64::from(turn) * 8192);
        assert_eq!(machine.heard(SOON), [turn]);
    }
    // More of them than there is room for in the kernel's own list: then all wait until somebody says whose they are.
    for number in 0..40 {
        lab.storage.write(&format!("lyr_new{number}"), 8192);
        lab.storage.push(&format!("lyr_new{number}"), 8192);
    }
    let next = Kernel::up("/sys/fs/bpf/aftersync-test".as_ref(), &lab.storage.0).unwrap();
    assert_eq!(next.look().unwrap().strangers, 41);
    for layer in next.layers().unwrap() {
        next.know(&layer.name, None).unwrap();
    }
    assert_eq!(next.look().unwrap().strangers, 0);
    machine.say(9);
    assert_eq!(machine.heard(SOON), [9]);
    lab.storage.write("lyr_another", 8192);
    machine.say(10);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_another", 8192);
    assert_eq!(machine.heard(SOON), [10], "there is room again");
    lab.kernel = Some(next);
}

#[test]
#[ignore = "needs root"]
fn a_machine_that_came_while_we_were_away_has_its_gate_before_we_have_a_list() {
    let mut lab = Lab::new();
    let (records, one) = (Records::new(&lab), lab.gated(1, &["lyr_a"]));
    let other = Machine::new(2);
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&one, &["dsk_a"]), (&other, &["dsk_b"])]);
    drop(lab.kernel.take());
    let mut program = records.program("2");
    std::thread::sleep(Duration::from_millis(1000));
    lab.storage.write("lyr_b", 8192);
    other.say(1);
    let early = other.heard(SOON);
    lab.storage.push("lyr_b", 8192);
    let late = other.heard(Duration::from_secs(3));
    program.kill().unwrap();
    program.wait().unwrap();
    lab.kernel = Some(Kernel::up("/sys/fs/bpf/aftersync-test".as_ref(), &lab.storage.0).unwrap());
    assert_eq!((early, late), (vec![], vec![1]));
}

#[test]
#[ignore = "needs root"]
fn machines_that_run_already_are_not_stopped_while_we_ask_for_the_first_list() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    drop(lab.kernel.take());
    let mut program = records.program("2");
    std::thread::sleep(Duration::from_millis(1000));
    machine.say(1);
    let before = machine.heard(SOON);
    std::thread::sleep(Duration::from_millis(1700));
    lab.storage.write("lyr_a", 8192);
    machine.say(2);
    let gated = machine.heard(SOON);
    program.kill().unwrap();
    program.wait().unwrap();
    lab.kernel = Some(Kernel::up("/sys/fs/bpf/aftersync-test".as_ref(), &lab.storage.0).unwrap());
    assert_eq!((before, gated), (vec![1], vec![]));
}

#[test]
#[ignore = "needs root"]
fn a_write_that_was_cut_short_is_passed_when_the_log_goes_on_behind_it() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    lab.storage.write("lyr_a", 12288);
    machine.say(1);
    lab.storage.push("lyr_a", 8192);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.write("lyr_a", (64 << 20) + 8192);
    lab.storage.push("lyr_a", (64 << 20) + 8192);
    assert_eq!(machine.heard(SOON), [1]);
}

#[test]
#[ignore = "needs root"]
fn the_kernel_side_of_another_build_is_replaced_and_leaves_nothing_behind() {
    let mut lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    drop(lab.kernel.take());
    let pins = Path::new("/sys/fs/bpf/aftersync-test");
    let build = std::fs::read_dir(pins)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains("build-"))
        .unwrap();
    std::fs::remove_dir(&build).unwrap();
    std::fs::create_dir(pins.join("build-before")).unwrap();
    let cards = || {
        let names = std::fs::read_dir("/sys/class/net").unwrap().map(|card| card.unwrap().file_name());
        names.filter(|name| name.to_string_lossy().starts_with("as")).count()
    };
    assert_eq!(cards(), 2, "the tap, and the card its frames wait at");
    let next = Kernel::up(pins, &lab.storage.0).unwrap();
    assert_eq!((next.gated().len(), next.layers().unwrap(), cards()), (0, vec![], 1));
    assert!(build.exists());
    machine.say(2);
    assert_eq!(machine.heard(SOON), [2], "it has no gate until somebody puts one there");
    next.gate(&machine.name).unwrap();
    machine.say(3);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.kernel = Some(next);
}

fn pins() -> &'static Path {
    Path::new("/sys/fs/bpf/aftersync-test")
}

#[test]
#[ignore = "needs root"]
fn a_gate_whose_making_was_cut_short_is_made_again() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), lab.gated(1, &["lyr_a"]));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    // The last step of making one was not reached.
    let sides = libbpf_rs::MapHandle::from_pinned_path(pins().join("maps/sides")).unwrap();
    let tap = std::fs::read_to_string(format!("/sys/class/net/{}/ifindex", machine.name)).unwrap();
    libbpf_rs::MapCore::delete(&sides, &tap.trim().parse::<u32>().unwrap().to_ne_bytes()).unwrap();
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "half a gate lets nothing by");
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    machine.say(2);
    assert_eq!(machine.heard(SOON), [2]);
    assert_eq!(keeper.kernel().gates().unwrap().len(), 1, "nothing is left of the half one");
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_kernel_side_whose_loading_was_cut_short_is_loaded_again_or_taken_away() {
    let mut lab = Lab::new();
    let cut_short = || {
        for entry in std::fs::read_dir(pins()).unwrap().map(|entry| entry.unwrap().path()) {
            if entry.to_string_lossy().contains("build-") {
                std::fs::remove_dir(entry).unwrap();
            }
        }
        std::fs::remove_file(pins().join("programs/know")).unwrap();
    };
    drop(lab.kernel.take());
    cut_short();
    drop(Kernel::up(pins(), &lab.storage.0).unwrap());
    cut_short();
    Kernel::off(pins()).unwrap();
    assert!(!pins().exists());
    Kernel::off(pins()).unwrap();
    lab.kernel = Some(Kernel::up(pins(), &lab.storage.0).unwrap());
}

#[test]
#[ignore = "needs root"]
fn asking_how_it_does_leaves_the_gates_of_another_build_alone() {
    let mut lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    let build = std::fs::read_dir(pins())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains("build-"))
        .unwrap();
    std::fs::remove_dir(&build).unwrap();
    std::fs::create_dir(pins().join("build-other")).unwrap();
    let asked = Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args(["--pins", &pins().display().to_string(), "status"])
        .output()
        .unwrap();
    assert!(!asked.status.success());
    assert!(String::from_utf8_lossy(&asked.stderr).contains("another build"), "{asked:?}");
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "its gate still stands");
    lab.storage.push("lyr_a", 8192);
    assert_eq!(machine.heard(SOON), [1]);
    lab.kernel = None;
    Kernel::off(pins()).unwrap();
}

/// On btrfs `stat` names another device than the kernel's own programs see.
#[test]
#[ignore = "needs root"]
fn writes_are_seen_on_btrfs_too() {
    let at = std::env::temp_dir().join(format!("aftersync-btrfs-{}", std::process::id()));
    let (image, mount) = (at.with_extension("img"), at.display().to_string());
    std::fs::create_dir_all(&at).unwrap();
    File::create(&image).unwrap().set_len(512 << 20).unwrap();
    let run = |program: &str, arguments: &[&str]| {
        let done = Command::new(program).args(arguments).output().unwrap();
        assert!(done.status.success(), "{program}: {}", String::from_utf8_lossy(&done.stderr));
    };
    run("mkfs.btrfs", &["-q", &image.display().to_string()]);
    run("mount", &["-o", "loop", &image.display().to_string(), &mount]);
    run("btrfs", &["-q", "subvolume", "create", &format!("{mount}/var")]);
    let storage = Storage(at.join("var/layers"));
    std::fs::create_dir_all(&storage.0).unwrap();
    let _ = Kernel::off(pins());
    let kernel = Kernel::up(pins(), &storage.0).unwrap();
    let machine = Machine::new(1);
    kernel.know("lyr_a", None).unwrap();
    kernel.gate(&machine.name).unwrap();
    kernel.scope(&machine.name, &["lyr_a".to_owned()]).unwrap();
    storage.write("lyr_a", 8192);
    machine.say(1);
    let before = machine.heard(SOON);
    storage.push("lyr_a", 8192);
    let after = machine.heard(SOON);
    kernel.down().unwrap();
    run("umount", &[&mount]);
    std::fs::remove_file(image).unwrap();
    std::fs::remove_dir(at).unwrap();
    assert_eq!((before, after), (vec![], vec![1]));
}

#[test]
#[ignore = "needs root"]
fn a_storage_server_that_keeps_its_layers_elsewhere_now_is_followed() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    drop(lab.kernel.take());
    let mut program = records.program("0");
    std::thread::sleep(Duration::from_millis(700));
    // A disk is mounted there, or the store was emptied.
    std::fs::rename(&lab.storage.0, lab.storage.0.with_extension("before")).unwrap();
    std::fs::create_dir(&lab.storage.0).unwrap();
    let ended = (0..60).find_map(|_| {
        std::thread::sleep(Duration::from_millis(50));
        program.try_wait().unwrap()
    });
    let _ = program.kill();
    assert!(!ended.expect("it ends, to be started again").success());
    let mut program = records.program("0");
    std::thread::sleep(Duration::from_millis(700));
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    let before = machine.heard(SOON);
    lab.storage.push("lyr_a", 8192);
    let after = machine.heard(SOON);
    program.kill().unwrap();
    program.wait().unwrap();
    lab.kernel = Some(Kernel::up(pins(), &lab.storage.0).unwrap());
    assert_eq!((before, after), (vec![], vec![1]));
}

#[test]
#[ignore = "needs root"]
fn a_machine_whose_writes_are_not_seen_says_nothing_more() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    let mut keeper = records.keeper(&mut lab);
    lab.storage.write("lyr_a", 8192);
    lab.storage.push("lyr_a", 8192);
    look(&mut keeper);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1]);
    let home = Home::new(&records.home.join("home")).unwrap();
    assert!(!home.is_loose());
    // As a storage server would do it that writes in another way.
    let log = OpenOptions::new().write(true).open(lab.storage.0.join("lyr_a/0")).unwrap();
    std::fs::write(records.home.join("bytes"), vec![7; 4 << 20]).unwrap();
    let from = File::open(records.home.join("bytes")).unwrap();
    let mut at = 8192;
    // SAFETY: both are open, and the offset outlives the call.
    let copied = unsafe {
        libc::copy_file_range(from.as_raw_fd(), std::ptr::null_mut(), log.as_raw_fd(), &raw mut at, 4 << 20, 0)
    };
    assert_eq!(copied, 4 << 20);
    let began = Instant::now();
    while !keeper.kernel().gates().unwrap()[0].layers.as_ref().unwrap().contains(&UNSEEN.to_owned()) {
        assert!(began.elapsed() < Duration::from_secs(10), "nobody noticed");
        std::thread::sleep(keeper.pass().unwrap());
    }
    machine.say(2);
    other.say(3);
    assert_eq!(other.heard(SOON), [3]);
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "nobody knows what of it is in the pool");
    let kept = || home.is_loose() || records.state("lyr_a") == Some(Here::Left);
    assert!(kept(), "and what it said until this was noticed waited for nothing");
    // The next one does not begin by believing it again.
    lab.kernel = Some(keeper.into_kernel());
    let mut keeper = records.keeper(&mut lab);
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(1) {
        keeper.pass().unwrap();
        assert!(kept());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    until(&mut keeper, "nobody else is kept from being mended", || (!home.is_loose()).then_some(()));
    assert_eq!(records.state("lyr_a"), Some(Here::Left));
    lab.kernel = Some(keeper.into_kernel());
}

/// The kernel throws frames away when it is given more at once than it has room for.
#[test]
#[ignore = "needs root"]
fn frames_the_kernel_lost_are_not_waited_for_for_ever() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    let room = "/proc/sys/net/core/netdev_max_backlog";
    let before = std::fs::read_to_string(room).unwrap();
    lab.storage.write("lyr_a", 8192);
    for word in 0..200 {
        machine.say(word);
    }
    std::fs::write(room, "1").unwrap();
    lab.storage.push("lyr_a", 8192);
    let heard = machine.heard(SOON);
    std::fs::write(room, before).unwrap();
    assert!(heard.len() < 200, "none was lost, and this test says nothing");
    assert!(heard.is_sorted());
    // The last ones may be among the lost. The next one that comes back tells of them.
    machine.say(1000);
    assert_eq!(machine.heard(SOON), [1000]);
    let waited = lab.kernel().gates().unwrap()[0].waited;
    machine.say(1001);
    assert_eq!(machine.heard(SOON), [1001]);
    let gate = &lab.kernel().gates().unwrap()[0];
    assert_eq!((gate.waiting, gate.waited), (0, waited), "it went on untouched");
}

#[test]
#[ignore = "needs root"]
fn all_that_waited_is_let_go_at_once_and_none_of_it_is_lost() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    // SAFETY: a plain call with a value of ours.
    unsafe {
        let room: libc::c_int = 32 << 20;
        libc::setsockopt(
            machine.outside.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVBUFFORCE,
            (&raw const room).cast(),
            size_of_val(&room) as u32,
        );
    }
    lab.storage.write("lyr_a", 8192);
    for word in 0..15000 {
        machine.say(word);
    }
    assert_eq!(lab.kernel().gates().unwrap()[0].waiting, 15000);
    lab.storage.push("lyr_a", 8192);
    let heard = machine.heard(SOON);
    assert_eq!(heard.len(), 15000, "some of those that waited together were lost");
    assert!(heard.is_sorted());
}

#[test]
#[ignore = "needs root"]
fn with_no_list_to_be_had_a_new_layer_does_not_stop_every_machine() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    // The control node goes down as a copy of some other machine's disk is made.
    std::fs::remove_file(records.home.join("listing")).unwrap();
    let made = push(&lab.storage.0, "lyr_new", "virtax-push-lyr_new");
    let began = Instant::now();
    let pushed = loop {
        keeper.pass().unwrap();
        if let Ok(read) = made.recv_timeout(Duration::from_millis(20)) {
            break read;
        }
        assert!(began.elapsed() < Duration::from_secs(8), "its push waits for a list that does not come");
    };
    assert_eq!(pushed, b"written");
    assert!(began.elapsed() > Duration::from_secs(2), "a list may only be late");
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_layer_of_a_machine_whose_other_disk_is_not_listed_yet_stays_under_every_machine() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    // At once its first disk is copied, and a second one is put into it, which no list has yet.
    records.held(&[(&machine, &["dsk_a", "dsk_b"])]);
    records.list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_c", "live", "-")])]);
    lab.storage.write("lyr_c", 8192);
    machine.say(1);
    for _ in 0..20 {
        keeper.pass().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "what it wrote there is on its way");
    lab.storage.push("lyr_c", 8192);
    assert_eq!(machine.heard(SOON), [1]);
    lab.kernel = Some(keeper.into_kernel());
}

/// Nothing is written to the disk after the copy, so that the storage server never asks to bring the new layer to the pool.
#[test]
#[ignore = "needs root"]
fn a_frozen_layer_is_put_on_the_disk_though_nobody_writes_above_it() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let rows = [("lyr_2", "frozen", "no"), ("lyr_1", "frozen", "no"), ("lyr_3", "live", "-")];
    records.list(&[("dsk_a", &rows)]);
    records.held(&[(&machine, &["dsk_a"])]);
    lab.storage.write("lyr_2", 8192);
    lab.storage.write("lyr_1", 8192);
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    std::thread::sleep(IDLE + Duration::from_millis(100));
    look(&mut keeper);
    assert!(records.state("lyr_1").is_some_and(Here::may_be_short), "the storage server has not made a layer above it");
    std::fs::create_dir(lab.storage.0.join("lyr_3")).unwrap();
    let began = Instant::now();
    while records.state("lyr_1") != Some(Here::Synced) {
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", records.state("lyr_1"));
        keeper.pass().unwrap();
        assert!(
            records.state("lyr_1").is_some_and(Here::may_be_short) || records.state("lyr_2") == Some(Here::Synced),
            "from the bottom up, or a power cut leaves the later half only"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    lab.kernel = Some(keeper.into_kernel());
}

/// Until all is in the pool that machines said before they had a gate, a power cut is not mended: what is here is all there is.
#[test]
#[ignore = "needs root"]
fn what_was_said_before_there_was_a_gate_is_waited_for() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let home = Home::new(&records.home.join("home")).unwrap();
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    lab.storage.write("lyr_a", 16384);
    let mut keeper = records.keeper(&mut lab);
    assert!(home.is_loose());
    look(&mut keeper);
    lab.storage.push("lyr_a", 8192);
    look(&mut keeper);
    assert!(home.is_loose(), "half of it is on its way");
    lab.storage.write("lyr_a", 20480);
    lab.storage.push("lyr_a", 16384);
    until(&mut keeper, "all of it is there", || (!home.is_loose()).then_some(()));
    // The next one finds every gate where it was.
    lab.kernel = Some(keeper.into_kernel());
    let keeper = records.keeper(&mut lab);
    assert!(!home.is_loose());
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn it_does_not_go_on_over_a_death_that_was_not_mended() {
    let mut lab = Lab::new();
    let (records, home) = (Records::new(&lab), Home::new(&lab.storage.0.parent().unwrap().join("home")).unwrap());
    let state = State { boot: "before".to_owned(), layers: [("lyr_a".to_owned(), Here::Open)].into() };
    home.keep(&state).unwrap();
    let places =
        Places { layers: records.layers.clone(), held: "/none".into(), taps: "astest".to_owned(), listing: vec![] };
    let Err(error) = Keeper::new(lab.kernel.take().unwrap(), places, home.clone()) else {
        panic!("it began over what mend has to know");
    };
    assert!(format!("{error:#}").contains("mend"), "{error:#}");
    assert_eq!(home.state().unwrap(), Some(state));
}

#[test]
#[ignore = "needs root"]
fn it_gives_signs_of_life() {
    let mut lab = Lab::new();
    let records = Records::new(&lab);
    records.list(&[]);
    drop(lab.kernel.take());
    let socket = std::os::unix::net::UnixDatagram::bind(records.home.join("notify")).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    // SAFETY: this program's tests run one at a time.
    unsafe { std::env::set_var("NOTIFY_SOCKET", records.home.join("notify")) };
    let mut program = records.program("0");
    unsafe { std::env::remove_var("NOTIFY_SOCKET") };
    let mut said = Vec::new();
    for _ in 0..5 {
        let mut word = [0; 32];
        let Ok(length) = socket.recv(&mut word) else { break };
        said.push(String::from_utf8_lossy(&word[..length]).into_owned());
    }
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(said.contains(&"READY=1".to_owned()), "{said:?}");
    assert!(said.iter().filter(|word| *word == "WATCHDOG=1").count() >= 3, "{said:?}");
}

/// What the kernel side does as a write ends might be cut into, and the kernel does not begin it anew for another's write then.
/// Half of the writers here go before all others and wake up in the middle of what those do.
#[test]
#[ignore = "needs root"]
fn no_write_is_missed_however_many_there_are_at_once() {
    let lab = Lab::new();
    let threads = 4 * std::thread::available_parallelism().unwrap().get();
    for number in 0..threads {
        lab.kernel().know(&format!("lyr_{number}"), None).unwrap();
    }
    let ends = Instant::now() + Duration::from_secs(6);
    let writer = |number: usize| {
        let seen = libbpf_rs::MapHandle::from_pinned_path(pins().join("maps/layers")).unwrap();
        let layer = format!("lyr_{number}");
        let mut key = layer.clone().into_bytes();
        key.resize(64, 0);
        let (mut writes, mut missed) = (0u64, 0u64);
        let first = number.is_multiple_of(2);
        if first {
            let priority = libc::sched_param { sched_priority: 1 };
            // SAFETY: a plain call for this thread, with a value of ours.
            assert_eq!(unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO, &raw const priority) }, 0);
        }
        while Instant::now() < ends {
            if first {
                std::thread::sleep(Duration::from_micros(20));
            }
            writes += 1;
            lab.storage.write(&layer, writes * 512);
            let found = libbpf_rs::MapCore::lookup(&seen, &key, libbpf_rs::MapFlags::ANY).unwrap().unwrap();
            missed += u64::from(u64::from_ne_bytes(found[8..16].try_into().unwrap()) != writes * 512);
        }
        (writes, missed)
    };
    let (writes, missed) = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..threads).map(|number| scope.spawn(move || writer(number))).collect();
        writers.into_iter().map(|writer| writer.join().unwrap()).fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1))
    });
    let counted = lab.kernel().missed().unwrap();
    eprintln!("{writes} writes by {threads} threads, {missed} of them missed, and {counted} by the kernel's own count");
    assert_eq!(counted, 0);
    assert_eq!(missed, 0, "of {writes} writes");
}

/// A new version takes the gates of the one before it away, and then the kernel does not take it.
#[test]
#[ignore = "needs root"]
fn a_build_that_cannot_be_loaded_notes_that_no_gate_stands() {
    let lab = Lab::new();
    let records = Records::new(&lab);
    let (home, other) = (records.home.join("home"), Path::new("/sys/fs/bpf/aftersync-test-other"));
    std::fs::create_dir_all(other.join("build-before")).unwrap();
    // The queue of the one that is loaded has the name already.
    let ran = Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args(["--pins", &other.display().to_string(), "--layers", &records.layers.display().to_string()])
        .args(["--home", &home.display().to_string(), "run"])
        .output()
        .unwrap();
    let _ = Kernel::off(other);
    assert!(String::from_utf8_lossy(&ran.stderr).contains("register the packet queue"), "{ran:?}");
    assert!(Home::new(&home).unwrap().is_loose());
}

#[test]
#[ignore = "needs root"]
fn a_machine_that_no_gate_can_be_made_for_says_nothing() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    lab.storage.write("lyr_a", 8192);
    let mut keeper = keeps(&records, &mut lab, &machine);
    let home = Home::new(&records.home.join("home")).unwrap();
    assert!(home.is_loose());
    let other = Machine::new(2);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    let tools = std::env::var_os("PATH").unwrap();
    // SAFETY: this program's tests run one at a time.
    unsafe { std::env::set_var("PATH", "/nowhere") };
    for word in 0..5 {
        keeper.pass().unwrap();
        other.say(word);
    }
    let heard = other.heard(SOON);
    lab.storage.push("lyr_a", 8192);
    keeper.pass().unwrap();
    let is_loose = home.is_loose();
    unsafe { std::env::set_var("PATH", tools) };
    let status = Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args(["--taps", "astest", "--pins", "/sys/fs/bpf/aftersync-test", "status"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).contains(&other.name), "{status:?}");
    look(&mut keeper);
    other.say(9);
    machine.say(10);
    assert_eq!((heard, other.heard(SOON), machine.heard(SOON)), (vec![], vec![9], vec![10]));
    assert!(!is_loose, "it says nothing, and keeps nobody else from being mended");
    lab.kernel = Some(keeper.into_kernel());
}

/// A keeper over a machine with the disk of `lyr_a`, and what `lyr_a` has may still be on its way.
fn keeps(records: &Records, lab: &mut Lab, machine: &Machine) -> Keeper {
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(machine, &["dsk_a"])]);
    let mut keeper = records.keeper(lab);
    look(&mut keeper);
    keeper
}

/// The same, and all that was ever said is in the pool.
fn all_is_there(records: &Records, lab: &mut Lab, machine: &Machine) -> Keeper {
    let mut keeper = keeps(records, lab, machine);
    let home = Home::new(&records.home.join("home")).unwrap();
    until(&mut keeper, "nothing was on its way", || (!home.is_loose()).then_some(()));
    keeper
}

#[test]
#[ignore = "needs root"]
fn what_a_machine_said_before_its_gate_stood_is_waited_for() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), lab.gated(1, &["lyr_a"]));
    let home = Home::new(&records.home.join("home")).unwrap();
    let mut keeper = all_is_there(&records, &mut lab, &machine);
    let other = Machine::new(2);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    lab.storage.write("lyr_b", 8192);
    other.say(1);
    assert_eq!(other.heard(SOON), [1], "it was quicker than we are");
    keeper.pass().unwrap();
    assert!(home.is_loose(), "what it said is not in the pool");
    look(&mut keeper);
    assert!(home.is_loose());
    lab.storage.push("lyr_b", 8192);
    until(&mut keeper, "all of it is there", || (!home.is_loose()).then_some(()));
    lab.kernel = Some(keeper.into_kernel());
}

/// `aftersync off` was cut short after it had begun.
#[test]
#[ignore = "needs root"]
fn a_gate_that_was_half_taken_away_is_made_again() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), lab.gated(1, &["lyr_a"]));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    let tap = std::fs::read_to_string(format!("/sys/class/net/{}/ifindex", machine.name)).unwrap();
    std::fs::remove_file(pins().join(format!("links/leaving-{}", tap.trim()))).unwrap();
    let mut keeper = records.keeper(&mut lab);
    assert!(Home::new(&records.home.join("home")).unwrap().is_loose());
    look(&mut keeper);
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    lab.storage.push("lyr_a", 8192);
    assert_eq!(machine.heard(SOON), [1]);
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_kernel_side_that_was_half_taken_away_is_loaded_again() {
    let mut lab = Lab::new();
    drop(lab.kernel.take());
    std::fs::remove_file(pins().join("maps/gates")).unwrap();
    lab.kernel = Some(Kernel::up(pins(), &lab.storage.0).unwrap());
}

/// The disk that the notes are on is full.
#[test]
#[ignore = "needs root"]
fn a_layer_that_cannot_be_noted_silences_its_own_machine_only() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    let mut keeper = records.keeper(&mut lab);
    look(&mut keeper);
    std::fs::create_dir(records.home.join("home/open.json.new")).unwrap();
    records
        .list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_c", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    lab.storage.write("lyr_c", 8192);
    for _ in 0..40 {
        let _ = keeper.pass();
        std::thread::sleep(Duration::from_millis(5));
    }
    machine.say(1);
    other.say(2);
    assert_eq!(other.heard(SOON), [2]);
    lab.storage.push("lyr_c", 8192);
    let _ = keeper.pass();
    assert_eq!(machine.heard(SOON), [] as [u32; 0], "after a power cut nobody would know that the layer was open");
    std::fs::remove_dir(records.home.join("home/open.json.new")).unwrap();
    until(&mut keeper, "it is noted", || records.state("lyr_c"));
    assert_eq!(machine.heard(SOON), [1]);
    lab.kernel = Some(keeper.into_kernel());
}

/// The disk that the notes are on takes nothing any more, and the only way out is to do without.
#[test]
#[ignore = "needs root"]
fn off_lets_all_go_though_it_cannot_be_noted() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let keeper = all_is_there(&records, &mut lab, &machine);
    lab.storage.write("lyr_a", 8192);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [] as [u32; 0]);
    drop(keeper.into_kernel());
    let home = records.home.join("home").display().to_string();
    let still = |how: &str| assert!(Command::new("chattr").args([how, home.as_str()]).status().unwrap().success());
    still("+i");
    let off = Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args(["--pins", "/sys/fs/bpf/aftersync-test", "--home", &home, "off"])
        .output()
        .unwrap();
    still("-i");
    assert!(String::from_utf8_lossy(&off.stderr).contains("loose"), "it says what it could not do: {off:?}");
    machine.say(2);
    assert_eq!(machine.heard(SOON), [1, 2]);
}

/// The pool was slow as the server was shut down, and one of its machines is not started again: the storage server brings to
/// the pool only what is open.
#[test]
#[ignore = "needs root"]
fn what_a_stopped_machine_left_here_holds_nobody_up() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    lab.storage.write("lyr_b", 16384);
    lab.storage.push("lyr_b", 8192);
    let mut keeper = all_is_there(&records, &mut lab, &machine);
    assert_eq!(records.state("lyr_b"), Some(Here::Left), "a power cut would take what only this server has");
    look(&mut keeper);
    assert_eq!(records.state("lyr_b"), Some(Here::Left));
    let extents = Command::new("filefrag").arg("-v").arg(lab.storage.0.join("lyr_b/0")).output().unwrap();
    let extents = String::from_utf8_lossy(&extents.stdout).into_owned();
    assert!(extents.contains("last") && !extents.contains("delalloc"), "it is not on the disk yet: {extents}");
    // Its machine is started, and all of it gets to the pool.
    let other = Machine::new(2);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    look(&mut keeper);
    lab.storage.push("lyr_b", 16384);
    other.say(1);
    assert_eq!(other.heard(SOON), [] as [u32; 0], "a power cut would still keep what is here, and not have the pool's");
    assert!(keeper.pass().unwrap() < IDLE, "there is nothing left to wait for");
    until(&mut keeper, "it speaks", || other.heard(Duration::from_millis(5)).first().copied());
    until(&mut keeper, "it is as any other", || (records.state("lyr_b") == Some(Here::Begun)).then_some(()));
    lab.kernel = Some(keeper.into_kernel());
}

/// The server came up again, and a machine whose disk had something left here runs once more.
#[test]
#[ignore = "needs root"]
fn what_was_left_is_open_again_by_the_time_a_power_cut_is_mended() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    lab.storage.write("lyr_b", 16384);
    let keeper = all_is_there(&records, &mut lab, &machine);
    assert_eq!(records.state("lyr_b"), Some(Here::Left));
    drop(keeper.into_kernel());
    Kernel::off(pins()).unwrap();
    lab.kernel = Some(Kernel::up(pins(), &lab.storage.0).unwrap());
    lab.storage.write("lyr_a", 8192);
    let mut keeper = keeps(&records, &mut lab, &machine);
    let home = Home::new(&records.home.join("home")).unwrap();
    lab.storage.push("lyr_b", 16384);
    look(&mut keeper);
    assert!(home.is_loose());
    lab.storage.push("lyr_a", 8192);
    until(&mut keeper, "all is there", || (!home.is_loose()).then_some(()));
    assert_eq!(records.state("lyr_b"), Some(Here::Begun));
    lab.kernel = Some(keeper.into_kernel());
}

/// It says nothing, and so nobody waits for it before a power cut is mended again.
#[test]
#[ignore = "needs root"]
fn a_machine_that_no_list_ever_has_keeps_nobody_else_from_being_mended() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_never"])]);
    let mut keeper = records.keeper(&mut lab);
    let home = Home::new(&records.home.join("home")).unwrap();
    until(&mut keeper, "all that was ever said is there", || (!home.is_loose()).then_some(()));
    other.say(1);
    assert_eq!(other.heard(SOON), [] as [u32; 0]);
    lab.kernel = Some(keeper.into_kernel());
}

/// So that a power cut leaves a record of it which says that none of them is here, when the pool has it whole by then.
#[test]
#[ignore = "needs root"]
fn how_many_files_a_frozen_layer_has_is_noted_before_its_disk_goes_on() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let mut keeper = all_is_there(&records, &mut lab, &machine);
    lab.storage.write("lyr_a", (64 << 20) + 8192);
    look(&mut keeper);
    assert_eq!(records.files_noted("lyr_a"), None, "it is still written");
    records.list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_c", "live", "-")])]);
    // What the note says in the moment the storage server may go on.
    let (at, note) = (lab.storage.0.join("lyr_c"), records.home.join("home/open.json"));
    let made = std::thread::spawn(move || {
        std::fs::create_dir(&at).unwrap();
        File::open(&at).unwrap();
        std::fs::read(note).unwrap()
    });
    until(&mut keeper, "the new layer is made", || made.is_finished().then_some(()));
    let note: serde_json::Value = serde_json::from_slice(&made.join().unwrap()).unwrap();
    assert!(note["layers"]["lyr_a"]["frozen"].as_u64().is_some_and(|files| files >= 2), "{note}");
    // The storage server has not heard of it yet.
    lab.storage.write("lyr_a", 30 * (64 << 20));
    until(&mut keeper, "it is noted", || records.files_noted("lyr_a").filter(|files| *files >= 30));
    lab.kernel = Some(keeper.into_kernel());
}

/// The storage server may freeze a layer without a word when its machine stops, and the pool have it whole a moment later.
#[test]
#[ignore = "needs root"]
fn that_the_pool_begins_to_have_a_large_layer_is_looked_for_closely() {
    is_looked_for_closely(0);
}

#[test]
#[ignore = "needs root"]
fn that_the_pool_begins_to_have_a_layer_whose_record_we_left_is_looked_for_closely() {
    is_looked_for_closely(64 << 20);
}

/// What is in the layer's log before `own` is not here.
fn is_looked_for_closely(own: u64) {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let home = Home::new(&records.home.join("home")).unwrap();
    if own > 0 {
        let mut record = b"VXLL\x01\0\x05\0".to_vec();
        record.extend([64 << 20, 4 << 20, own].iter().flat_map(|number: &u64| number.to_le_bytes()));
        record.extend(b"lyr_c");
        record.extend([0xf6, 0x5b, 0x0a, 0xad]);
        let at = lab.storage.0.join("lyr_c");
        std::fs::create_dir(&at).unwrap();
        std::fs::write(at.join("layer"), record).unwrap();
        std::fs::write(at.join("0"), "read back from the pool").unwrap();
        // As it is noted after a power cut.
        let layers = [("lyr_c".to_owned(), Here::Open)].into();
        home.keep(&State { boot: aftersync::mend::boot().unwrap(), layers }).unwrap();
    }
    records.list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_c", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"])]);
    let mut keeper = records.keeper(&mut lab);
    until(&mut keeper, "nothing was on its way", || (!home.is_loose()).then_some(()));
    lab.storage.write("lyr_a", 16384);
    if own == 0 {
        lab.storage.write("lyr_c", 8192);
        File::open(lab.storage.0.join("lyr_c")).unwrap().sync_all().unwrap();
    }
    lab.storage.write("lyr_c", (64 << 20) + 16384);
    look(&mut keeper);
    let upper = push(&lab.storage.0, "lyr_c", "virtax-push-lyr_c");
    std::thread::sleep(SOON);
    look(&mut keeper);
    assert!(upper.try_recv().is_err(), "what was written before it is not in the pool");
    lab.storage.push("lyr_a", 16384);
    until(&mut keeper, "it may go to the pool", || upper.try_recv().ok());
    assert_eq!(records.state("lyr_c"), Some(Here::Open));
    for _ in 0..20 {
        let wait = keeper.pass().unwrap();
        assert!(wait <= Duration::from_millis(50), "{wait:?}");
    }
    lab.storage.push("lyr_c", own + (1 << 20));
    until(&mut keeper, "it is noted", || (records.state("lyr_c") == Some(Here::Begun)).then_some(()));
    assert_eq!(look(&mut keeper), IDLE);
    lab.kernel = Some(keeper.into_kernel());
}

/// The control node is slow just after the server came up. A machine speaks of what it wrote to a layer that no list has yet.
#[test]
#[ignore = "needs root"]
fn a_layer_that_may_be_any_machines_is_not_taken_for_one_that_was_left() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let mut keeper = keeps(&records, &mut lab, &machine);
    let home = Home::new(&records.home.join("home")).unwrap();
    std::fs::remove_file(records.home.join("listing")).unwrap();
    let new = push(&lab.storage.0, "lyr_new", "virtax-push-lyr_new");
    let began = Instant::now();
    while new.try_recv().is_err() {
        assert!(began.elapsed() < Duration::from_secs(8));
        keeper.pass().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    lab.storage.write("lyr_new", 16384);
    lab.storage.push("lyr_new", 16384);
    machine.say(1);
    assert_eq!(machine.heard(SOON), [1]);
    lab.storage.write("lyr_new", 20480);
    let other = Machine::new(2);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    other.say(2);
    assert_eq!(other.heard(SOON), [2], "it was quicker than we are");
    look(&mut keeper);
    assert!(home.is_loose(), "what it said may hang on the new layer");
    lab.storage.push("lyr_new", 20480);
    until(&mut keeper, "all of it is there", || (!home.is_loose()).then_some(()));
    assert_ne!(records.state("lyr_new"), Some(Here::Left), "the pool has more of it than is on this server's disk");
    lab.kernel = Some(keeper.into_kernel());
}

/// The other disk of its machine is in no list. It speaks to nobody then, and what it writes comes to the pool all the same.
#[test]
#[ignore = "needs root"]
fn a_layer_that_no_gate_takes_in_keeps_nobody_from_being_mended() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    lab.storage.write("lyr_a", 8192);
    drop(lab.kernel.take());
    Kernel::off(pins()).unwrap();
    lab.kernel = Some(Kernel::up(pins(), &lab.storage.0).unwrap());
    lab.storage.write("lyr_b", 8192);
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")]), ("dsk_b", &[("lyr_b", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a", "dsk_never"]), (&other, &["dsk_b"])]);
    let mut keeper = records.keeper(&mut lab);
    let home = Home::new(&records.home.join("home")).unwrap();
    look(&mut keeper);
    lab.storage.write("lyr_a", 16384);
    look(&mut keeper);
    assert!(home.is_loose());
    lab.storage.push("lyr_b", 8192);
    look(&mut keeper);
    assert!(home.is_loose(), "the pool does not have all that was written");
    lab.storage.push("lyr_a", 16384);
    until(&mut keeper, "all of it is there", || (!home.is_loose()).then_some(()));
    lab.kernel = Some(keeper.into_kernel());
}

/// What is left of a layer of a disk that is gone says nothing to anybody.
#[test]
#[ignore = "needs root"]
fn a_directory_that_nothing_speaks_of_is_not_noted() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    std::fs::create_dir(lab.storage.0.join("lyr_gone")).unwrap();
    // The storage server names this one itself, and tells of it later.
    std::fs::create_dir(lab.storage.0.join("dsk_a%2e18f3")).unwrap();
    let keeper = all_is_there(&records, &mut lab, &machine);
    assert_eq!(records.state("lyr_gone"), None);
    assert_eq!(records.state("dsk_a%2e18f3"), Some(Here::Left));
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_layer_whose_files_cannot_be_read_keeps_no_other_machine_silent() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    lab.storage.write("lyr_b", 16384);
    let mut keeper = all_is_there(&records, &mut lab, &machine);
    assert_eq!(records.state("lyr_b"), Some(Here::Left));
    lab.storage.write("lyr_a", 16384);
    lab.storage.push("lyr_a", 8192);
    let mark = lab.storage.0.join("lyr_a/pushed");
    std::fs::remove_file(&mark).unwrap();
    std::fs::create_dir(&mark).unwrap();
    let other = Machine::new(2);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_b"])]);
    look(&mut keeper);
    lab.storage.push("lyr_b", 16384);
    other.say(1);
    until(&mut keeper, "it speaks", || other.heard(Duration::from_millis(5)).first().copied());
    lab.kernel = Some(keeper.into_kernel());
}

/// So that a power cut leaves no record of it which says that all of it is here, when the pool has it whole by then.
#[test]
#[ignore = "needs root"]
fn that_the_pool_has_some_of_a_layer_is_noted() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    lab.storage.write("lyr_a", 8192);
    let mut keeper = keeps(&records, &mut lab, &machine);
    assert_eq!(records.state("lyr_a"), Some(Here::Open));
    lab.storage.push("lyr_a", 4096);
    look(&mut keeper);
    assert_eq!(records.state("lyr_a"), Some(Here::Open), "the log's first block is not the machine's");
    lab.storage.push("lyr_a", 8192);
    until(&mut keeper, "it is noted", || (records.state("lyr_a") == Some(Here::Begun)).then_some(()));
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_list_that_was_late_puts_a_layer_in_its_place_all_the_same() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    let mut keeper = all_is_there(&records, &mut lab, &machine);
    lab.storage.write("lyr_a", 16384);
    std::fs::remove_file(records.home.join("listing")).unwrap();
    let mut goes = |push: std::sync::mpsc::Receiver<Vec<u8>>, limit: u64| {
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(limit) {
            keeper.pass().unwrap();
            if push.recv_timeout(Duration::from_millis(5)).is_ok() {
                return Some(began.elapsed());
            }
        }
        None
    };
    let again = || push(&lab.storage.0, "lyr_new", "virtax-push-lyr_new");
    assert!(goes(again(), 8000).is_some_and(|took| took > Duration::from_secs(2)), "a list may only be late");
    assert!(records.state("lyr_new").is_some(), "the pool has some of it, and a power cut may leave less here");
    assert!(goes(again(), 500).is_some(), "and it is not waited for with every read");
    records.list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_new", "live", "-")])]);
    let began = Instant::now();
    while goes(again(), 300).is_some() {
        assert!(began.elapsed() < Duration::from_secs(5), "what was written before it is not in the pool");
    }
    let upper = again();
    lab.storage.push("lyr_a", 16384);
    assert!(goes(upper, 1000).is_some());
    lab.kernel = Some(keeper.into_kernel());
}

#[test]
#[ignore = "needs root"]
fn a_disk_that_no_list_ever_has_is_not_asked_for_without_end() {
    let mut lab = Lab::new();
    let (records, machine) = (Records::new(&lab), Machine::new(1));
    records.list(&[]);
    records.held(&[(&machine, &["dsk_never"])]);
    drop(lab.kernel.take());
    let mut program = records.program("0");
    std::thread::sleep(Duration::from_secs(4));
    program.kill().unwrap();
    program.wait().unwrap();
    let asked = std::fs::read_to_string(records.home.join("asked")).unwrap().lines().count();
    assert!((2..60).contains(&asked), "{asked} times in four seconds");
}

/// A copy is made while a list is on its way that was asked for before: the machine stands still until its new layer is met.
/// Another one's disk is in no list, and nothing is gained by asking often for that.
#[test]
#[ignore = "needs root"]
fn a_layer_that_the_list_under_way_does_not_have_is_asked_for_at_once() {
    let mut lab = Lab::new();
    let (records, machine, other) = (Records::new(&lab), Machine::new(1), Machine::new(2));
    records.list(&[("dsk_a", &[("lyr_a", "live", "-")])]);
    records.held(&[(&machine, &["dsk_a"]), (&other, &["dsk_never"])]);
    drop(lab.kernel.take());
    let mut program = records.program("0.3");
    let asked = || std::fs::read_to_string(records.home.join("asked")).unwrap_or_default().lines().count();
    let asks = |times| {
        let began = Instant::now();
        while asked() < times {
            assert!(began.elapsed() < Duration::from_secs(5), "{} times", asked());
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    asks(1);
    std::thread::sleep(Duration::from_secs(4));
    let before = asked();
    let first = push(&lab.storage.0, "lyr_x", "virtax-orders");
    asks(before + 1);
    let began = Instant::now();
    let second = push(&lab.storage.0, "lyr_y", "virtax-orders");
    asks(before + 2);
    records.list(&[("dsk_a", &[("lyr_a", "frozen", "no"), ("lyr_x", "frozen", "no"), ("lyr_y", "live", "-")])]);
    let read = [first, second].map(|made| made.recv_timeout(Duration::from_secs(3)));
    let took = began.elapsed();
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(read.iter().all(Result::is_ok));
    assert!(took < Duration::from_millis(900), "{took:?}");
}

/// The program as an owner calls it, over what the tests pinned.
fn aftersync(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args(["--taps", "astest", "--pins", "/sys/fs/bpf/aftersync-test"])
        .args(arguments)
        .output()
        .unwrap()
}

fn text(of: &[u8]) -> String {
    String::from_utf8_lossy(of).into_owned()
}

/// It is the way out when the pool does not answer, and what waits then has waited long: TCP would send it again as late.
#[test]
#[ignore = "needs root"]
fn off_releases_what_waits() {
    let mut lab = Lab::new();
    let (one, other) = (lab.gated(1, &["lyr_a"]), Machine::new(2));
    // Nobody has told this one's gate what to wait for.
    lab.kernel().gate(&other.name).unwrap();
    lab.storage.write("lyr_a", 8192);
    for word in 0..200 {
        one.say(word);
    }
    other.say(7);
    assert_eq!((one.heard(SOON), other.heard(SOON)), (vec![], vec![]));
    drop(lab.kernel.take());
    let home = lab.storage.0.parent().unwrap().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let off = aftersync(&["--home", &home.display().to_string(), "off"]);
    assert!(off.status.success(), "{off:?}");
    assert_eq!(one.heard(SOON), (0..200).collect::<Vec<_>>());
    assert_eq!(other.heard(SOON), [7]);
    one.say(1000);
    assert_eq!(one.heard(SOON), [1000]);
    // It stays off when systemd starts virtax's worker, and us with it, until it is asked for again.
    assert!(home.join("off").exists());
    assert!(text(&off.stdout).contains("aftersync on"), "it says how to come back: {off:?}");
    let _ = aftersync(&["--home", &home.display().to_string(), "on"]);
    assert!(!home.join("off").exists());
}

#[test]
#[ignore = "needs root"]
fn status_names_a_machine_without_a_gate() {
    let lab = Lab::new();
    let (_one, other) = (lab.gated(1, &["lyr_a"]), Machine::new(2));
    let status = text(&aftersync(&["status"]).stdout);
    let line = status.lines().find(|line| line.starts_with(&other.name));
    assert!(line.is_some_and(|line| line.contains("no gate")), "{status}");
}

/// `aftersync on`, with a service that does nothing in place of ours, and what is done meanwhile.
fn on(lab: &Lab, meanwhile: impl FnOnce(&mut std::process::Child)) -> String {
    let home = lab.storage.0.parent().unwrap().join("home");
    let unit = Path::new("/run/systemd/system/aftersync.service");
    let systemctl = |arguments: &[&str]| assert!(Command::new("systemctl").args(arguments).status().unwrap().success());
    std::fs::write(unit, "[Service]\nExecStart=/bin/sleep 60\n").unwrap();
    systemctl(&["daemon-reload"]);
    let mut on = Command::new(env!("CARGO_BIN_EXE_aftersync"))
        .args([
            "--pins",
            &pins().display().to_string(),
            "--taps",
            "astest",
            "--home",
            &home.display().to_string(),
            "on",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    meanwhile(&mut on);
    let on = on.wait_with_output().unwrap();
    systemctl(&["stop", "aftersync.service"]);
    std::fs::remove_file(unit).unwrap();
    systemctl(&["daemon-reload"]);
    assert!(on.status.success(), "{on:?}");
    text(&on.stdout)
}

/// Whoever has read "on" looks at the gates next.
#[test]
#[ignore = "needs root"]
fn on_ends_when_every_machine_has_its_gate() {
    let lab = Lab::new();
    let machine = Machine::new(1);
    let mut early = None;
    let said = on(&lab, |on| {
        std::thread::sleep(Duration::from_millis(700));
        early = on.try_wait().unwrap();
        lab.kernel().know("lyr_a", None).unwrap();
        lab.kernel().gate(&machine.name).unwrap();
        lab.kernel().scope(&machine.name, &["lyr_a".to_owned()]).unwrap();
    });
    assert!(early.is_none(), "it ended before the gate stood");
    assert!(said.contains(&machine.name) && !said.contains("no gate"), "{said}");
    assert!(said.contains("every reply waits"), "{said}");
}

#[test]
#[ignore = "needs root"]
fn on_does_not_say_that_replies_wait_when_a_gate_is_missing() {
    let lab = Lab::new();
    let _machine = Machine::new(1);
    let said = on(&lab, |_| {});
    assert!(said.contains("no gate") && !said.contains("every reply waits"), "{said}");
}

/// The program makes the kernel side in a moment, and whoever looks then is not told of another build.
#[test]
#[ignore = "needs root"]
fn status_waits_for_what_is_being_made() {
    let lab = Lab::new();
    let machine = lab.gated(1, &["lyr_a"]);
    let mut whole = std::fs::read_dir(pins()).unwrap().map(|entry| entry.unwrap().path());
    let whole = whole.find(|path| path.display().to_string().contains("/build-")).unwrap();
    std::fs::remove_dir(&whole).unwrap();
    let status = std::thread::spawn(|| aftersync(&["status"]));
    std::thread::sleep(Duration::from_millis(400));
    std::fs::create_dir(&whole).unwrap();
    let status = status.join().unwrap();
    assert!(status.status.success() && text(&status.stdout).contains(&machine.name), "{status:?}");
}

/// The note says that all is on this server's disk. Believed after a power cut, it would have a short copy opened.
#[test]
#[ignore = "needs root"]
fn close_notes_nothing_while_the_storage_server_is_at_work() {
    let lab = Lab::new();
    let home = lab.storage.0.parent().unwrap().join("home");
    let close = || {
        let layers = lab.storage.0.display().to_string();
        aftersync(&["--home", &home.display().to_string(), "--layers", &layers, "close"])
    };
    let unit =
        |arguments: &[&str]| assert!(Command::new(arguments[0]).args(&arguments[1..]).status().unwrap().success());
    unit(&["systemd-run", "--quiet", "--unit", "virtax-storage.service", "sleep", "60"]);
    let closed = close();
    unit(&["systemctl", "stop", "virtax-storage.service"]);
    assert!(!closed.status.success() && !home.join("closed").exists(), "{closed:?}");
    let closed = close();
    assert!(closed.status.success() && home.join("closed").exists(), "{closed:?}");
}

#[test]
#[ignore = "needs root"]
fn without_root_it_says_so_and_judges_nothing() {
    let user = std::env::var("SUDO_USER").unwrap();
    for command in ["check", "status"] {
        let asked =
            Command::new("sudo").args(["-u", &user, env!("CARGO_BIN_EXE_aftersync"), command]).output().unwrap();
        let said = text(&asked.stderr);
        assert!(!asked.status.success() && said.contains("root") && !said.contains("does not fit"), "{asked:?}");
    }
}

#[test]
#[ignore = "needs root"]
fn the_installer_does_only_what_it_was_asked() {
    let install = |word: &str| Command::new("bash").args(["install.sh", word]).output().unwrap();
    let help = install("--help");
    assert!(help.status.success() && text(&help.stdout).contains("install.sh remove"), "{help:?}");
    for unknown in [install("uninstall"), Command::new("bash").args(["install.sh", "remove", "now"]).output().unwrap()]
    {
        assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
        assert!(text(&unknown.stderr).contains("install.sh remove"), "{unknown:?}");
    }
}
