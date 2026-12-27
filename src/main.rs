#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("aftersync runs where virtax runs: on Linux, from kernel 6.17");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use aftersync::check;
    use aftersync::keep::{self, Keeper, Places};
    use aftersync::kernel::{Kernel, UNNOTED, UNSEEN};
    use aftersync::mend::{self, Home, Mended, Storage};
    use anyhow::{Context, ensure};
    use clap::{Parser, Subcommand};

    /// Holds every reply of a virtax machine until what the machine wrote before it is in the pool
    #[derive(Parser)]
    #[command(version)]
    struct Flags {
        /// Where the storage server keeps its layers
        #[arg(long, global = true, default_value = "/var/lib/virtax/storage/layers")]
        layers: PathBuf,
        /// The worker's record of its machines
        #[arg(long, global = true, default_value = "/var/lib/virtax/worker/held.json")]
        held: PathBuf,
        /// What the names of the machines' taps begin with
        #[arg(long, global = true, default_value = "virtax-x")]
        taps: String,
        /// The command that lists every disk's layers
        #[arg(long, global = true, default_value = "virtax-control --config /etc/virtax/control.toml layers")]
        listing: String,
        /// Where aftersync keeps what it must know after the server died
        #[arg(long, global = true, default_value = "/var/lib/aftersync")]
        home: PathBuf,
        /// Where the kernel side is kept
        #[arg(long, global = true, default_value = "/sys/fs/bpf/aftersync")]
        pins: PathBuf,
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Subcommand)]
    enum Command {
        /// Show what is held at every machine's gate, and what it waits for
        Status,
        /// Whether the virtax that is here writes what aftersync reads in the way it reads it: ask after virtax was changed
        Check,
        /// Release all that is held and take every gate away, until `aftersync on`
        Off,
        /// Put a gate at every machine again
        On,
        /// For systemd: keep a gate at every machine's tap; the gates stay when this ends
        Run,
        /// For systemd, before the storage server starts: if the server died, see that nothing is opened short
        Mend,
        /// For systemd, after the storage server has ended: note that all is on this server's disk
        Close,
    }

    pub fn main() -> anyhow::Result<()> {
        let flags = Flags::parse();
        // SAFETY: a plain call.
        ensure!(unsafe { libc::geteuid() } == 0, "run it as root: what it reads is virtax's and the kernel's");
        let places = Places {
            layers: flags.layers.clone(),
            held: flags.held.clone(),
            taps: flags.taps.clone(),
            listing: flags.listing.split_whitespace().map(str::to_owned).collect(),
        };
        match flags.command {
            Command::Run => {
                let home = Home::new(&flags.home)?;
                // What is there is taken away before anything new stands, and nothing new may ever.
                let standing = Kernel::going_on(&flags.pins, &flags.layers)?.is_some();
                home.begin(&mend::boot()?, standing)?;
                keep::run(Keeper::new(Kernel::up(&flags.pins, &flags.layers)?, places, home)?)
            }
            Command::Check => {
                println!("this virtax fits. {}", check::check(&places).context("this virtax does not fit")?);
                Ok(())
            }
            Command::Status => show(&flags),
            Command::Off => {
                // It would put them back.
                let _ = std::process::Command::new("systemctl").args(["stop", "aftersync.service"]).output();
                if flags.home.exists() {
                    let home = Home::new(&flags.home)?;
                    if let Err(error) = home.off() {
                        eprintln!("virtax's worker brings the gates back when it is started again: {error:#}");
                    }
                    home.loosen_or_say();
                }
                Kernel::off(&flags.pins)?;
                println!("{OFF}");
                Ok(())
            }
            Command::On => {
                Home::new(&flags.home)?.on()?;
                let started =
                    std::process::Command::new("systemctl").args(["restart", "aftersync.service"]).status()?;
                ensure!(
                    started.success(),
                    "systemd did not start aftersync.service: `journalctl -u aftersync -u aftersync-mend` says why"
                );
                let began = Instant::now();
                let mut all = false;
                while !all && began.elapsed() < STANDS {
                    std::thread::sleep(Duration::from_millis(50));
                    all = stand(&flags).unwrap_or(false);
                }
                show(&flags)?;
                println!(
                    "{}",
                    if all {
                        "aftersync is on: every reply waits until what its machine wrote before it is in the pool"
                    } else {
                        "aftersync is on, but not all of it is in place yet: `aftersync status` shows what is missing, and `journalctl -u aftersync` why"
                    }
                );
                Ok(())
            }
            Command::Mend => {
                match Home::new(&flags.home)?.mend(&flags.layers, &mend::boot()?, storage())? {
                    Mended::Nothing(why) => println!("nothing to mend: {why}"),
                    Mended::SetAside(layers) => {
                        println!(
                            "the server died; to be read from the pool: {}. What was here of them is in {} for a day",
                            layers.join(", "),
                            mend::aside(&flags.layers).display()
                        )
                    }
                }
                Ok(())
            }
            Command::Close => Home::new(&flags.home)?.close(&flags.layers, &mend::boot()?, storage_is_at_work()),
        }
    }

    const OFF: &str = "off: replies leave at once. `aftersync on` puts the gates back";
    const DOWN: &str = "no gate stands, although aftersync is not switched off: \
                        `journalctl -u aftersync -u aftersync-mend` says why";

    /// After this long `on` shows what stands and what is still to come: a pool that does not answer takes its time.
    const STANDS: Duration = Duration::from_secs(10);
    /// In less the kernel side is made.
    const MADE: Duration = Duration::from_secs(2);

    /// Whether every machine that runs has its gate, every gate knows what is under it, and all is in the pool that was
    /// written before.
    fn stand(flags: &Flags) -> anyhow::Result<bool> {
        let Some(kernel) = Kernel::standing(&flags.pins)? else { return Ok(false) };
        let knows =
            |names: &Option<Vec<String>>| names.as_ref().is_some_and(|names| !names.iter().any(|n| n == UNNOTED));
        Ok(keep::taps(&flags.taps)?.values().all(|at| kernel.is_gated(*at))
            && kernel.gates()?.iter().all(|gate| knows(&gate.layers))
            && kernel.look()?.strangers == 0
            && !Home::new(&flags.home)?.is_loose())
    }

    /// The gates as they are. While the kernel side is being made it is looked at again.
    fn standing(flags: &Flags) -> anyhow::Result<Option<Kernel>> {
        let began = Instant::now();
        loop {
            let found = Kernel::standing(&flags.pins);
            let made = match &found {
                Ok(Some(_)) => true,
                Ok(None) => !matches!(state("aftersync.service").as_str(), "active" | "activating" | "reloading"),
                Err(_) => false,
            };
            if made || began.elapsed() > MADE {
                return found;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn show(flags: &Flags) -> anyhow::Result<()> {
        let Some(kernel) = standing(flags)? else {
            let down = flags.home.exists() && !flags.home.join("off").exists();
            println!("{}", if down { DOWN } else { OFF });
            return Ok(());
        };
        status(&kernel, &flags.taps)?;
        if flags.home.exists() && Home::new(&flags.home)?.is_loose() {
            println!(
                "not all that was written before the gates stood is in the pool yet: until it is, replies that are out \
                 already are as safe as without aftersync"
            );
            for layer in kernel.layers()?.iter().filter(|layer| layer.written > layer.durable) {
                println!("  on its way: {}, {} KiB", layer.name, (layer.written - layer.durable).div_ceil(1024));
            }
        }
        Ok(())
    }

    /// How systemd says a unit does; empty when there is nobody to ask.
    fn state(unit: &str) -> String {
        let asked = std::process::Command::new("systemctl").args(["is-active", unit]).output();
        asked.map(|asked| String::from_utf8_lossy(&asked.stdout).trim().to_owned()).unwrap_or_default()
    }

    fn storage_is_at_work() -> bool {
        matches!(state("virtax-storage.service").as_str(), "active" | "reloading" | "refreshing")
    }

    /// Where virtax's installer notes what it has put in place on a worker.
    const INSTALLED: &str = "/var/lib/virtax/installed-server-version-worker";

    fn storage() -> Storage {
        if storage_is_at_work() {
            return Storage::AtWork;
        }
        std::fs::read_to_string(INSTALLED).map_or(Storage::Trusts, |record| Storage::of(&record))
    }

    fn status(kernel: &Kernel, taps: &str) -> anyhow::Result<()> {
        println!(
            "{:<16}{:>8}{:>10}{:>10}{:>10}{:>10}{:>9}  WAITS FOR",
            "TAP", "WAITING", "OLDEST", "WAITED", "MEAN", "LONGEST", "DROPPED"
        );
        let layers = kernel.layers()?;
        for gate in kernel.gates()? {
            let waits = match &gate.layers {
                None => "not told yet what is under it: all is held".to_owned(),
                Some(names) if names.iter().any(|name| name == UNSEEN) => {
                    "this virtax writes in a way this build does not see: all is held".to_owned()
                }
                Some(names) if names.iter().any(|name| name == UNNOTED) => {
                    "a layer is not noted as open yet, and the log says why if it cannot be: all is held".to_owned()
                }
                Some(names) => {
                    let on_its_way: Vec<String> = layers
                        .iter()
                        .filter(|layer| names.contains(&layer.name) && layer.written > layer.durable)
                        .map(|layer| {
                            format!(
                                "{} ({} KiB on its way)",
                                layer.name,
                                (layer.written - layer.durable).div_ceil(1024)
                            )
                        })
                        .collect();
                    if on_its_way.is_empty() { "nothing: all is in the pool".to_owned() } else { on_its_way.join(", ") }
                }
            };
            println!(
                "{:<16}{:>8}{:>10}{:>10}{:>10}{:>10}{:>9}  {waits}",
                gate.tap,
                gate.waiting,
                format!("{:.1?}", gate.oldest),
                gate.waited,
                format!("{:.1?}", gate.mean),
                format!("{:.1?}", gate.longest),
                gate.dropped
            );
        }
        let taps = keep::taps(taps)?;
        for (tap, at) in &taps {
            match (kernel.is_stopped(*at), kernel.is_gated(*at)) {
                (true, false) => {
                    println!("{tap:<16}its gate is being made: all is held. If this stays, the log says why")
                }
                (false, _) => println!("{tap:<16}no gate: its replies leave at once"),
                (true, true) => {}
            }
        }
        if taps.is_empty() {
            println!("no machine runs here");
        }
        if let left @ ("inactive" | "failed") = state("aftersync.service").as_str() {
            println!(
                "aftersync.service is {left}: these gates go on, and a new machine gets none. `aftersync on` starts it"
            );
        }
        let look = kernel.look()?;
        if look.strangers > 0 {
            println!(
                "layers written that no disk is known to have, so that every machine waits for them: {}",
                look.strangers
            );
        }
        if look.blind > 0 {
            println!(
                "the pool took more than was seen written, {} times: this virtax writes in a way this build does not see",
                look.blind
            );
        }
        Ok(())
    }
}
