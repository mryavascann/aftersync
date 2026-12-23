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

    use aftersync::check;
    use aftersync::keep::{self, Keeper, Places};
    use aftersync::kernel::{Kernel, UNNOTED, UNSEEN};
    use aftersync::mend::{self, Home, Mended};
    use anyhow::Context;
    use clap::{Parser, Subcommand};

    /// Nothing leaves a virtax machine until what it wrote before is in the pool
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
        /// Keep a gate at every machine's tap; the gates stay when this ends
        Run,
        /// Show what waits, and what it waits for
        Status,
        /// Whether the virtax that is here writes what aftersync reads in the way it reads it: ask after virtax was changed
        Check,
        /// Take every gate away; what machines say leaves at once again
        Off,
        /// Before the storage server starts: if the server died, have what was open read from the pool
        Mend,
        /// After the storage server has ended in order: note that all is on this server's disk
        Close,
    }

    pub fn main() -> anyhow::Result<()> {
        let flags = Flags::parse();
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
                if Kernel::going_on(&flags.pins, &flags.layers)?.is_none() {
                    loosen(&home);
                }
                keep::run(Keeper::new(Kernel::up(&flags.pins, &flags.layers)?, places, home)?)
            }
            Command::Check => {
                println!("this virtax fits. {}", check::check(&places).context("this virtax does not fit")?);
                Ok(())
            }
            Command::Status => {
                let Some(kernel) = Kernel::standing(&flags.pins)? else {
                    println!("off: what machines say leaves at once");
                    return Ok(());
                };
                status(&kernel, &flags.taps)?;
                if flags.home.exists() && Home::new(&flags.home)?.is_loose() {
                    println!(
                        "not all that machines said before their gates stood is in the pool yet: until it is, a power cut leaves \
                         what it leaves without aftersync"
                    );
                    for layer in kernel.layers()?.iter().filter(|layer| layer.written > layer.durable) {
                        println!(
                            "  on its way: {}, {} KiB",
                            layer.name,
                            (layer.written - layer.durable).div_ceil(1024)
                        );
                    }
                }
                Ok(())
            }
            Command::Off => {
                // It would put them back.
                let _ = std::process::Command::new("systemctl").args(["stop", "aftersync.service"]).output();
                if flags.home.exists() {
                    loosen(&Home::new(&flags.home)?);
                }
                Kernel::off(&flags.pins)
            }
            Command::Mend => {
                let at_work = std::process::Command::new("systemctl")
                    .args(["is-active", "--quiet", "virtax-storage.service"])
                    .status()
                    .is_ok_and(|status| status.success());
                match Home::new(&flags.home)?.mend(&flags.layers, &mend::boot()?, at_work)? {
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
            Command::Close => Home::new(&flags.home)?.close(&flags.layers, &mend::boot()?),
        }
    }

    /// What cannot be noted does not keep the gates from being made, nor from being taken away.
    fn loosen(home: &Home) {
        if let Err(error) = home.loosen() {
            eprintln!(
                "that machines speak without a gate is not noted, and a power cut is mended as if they had not: {error:#}"
            );
        }
    }

    fn status(kernel: &Kernel, taps: &str) -> anyhow::Result<()> {
        println!(
            "{:<16}{:>8}{:>10}{:>10}{:>10}{:>10}{:>9}  WAITS FOR",
            "TAP", "WAITING", "OLDEST", "WAITED", "MEAN", "LONGEST", "DROPPED"
        );
        let layers = kernel.layers()?;
        for gate in kernel.gates()? {
            let waits = match &gate.layers {
                None => "not told yet: nothing leaves".to_owned(),
                Some(names) if names.iter().any(|name| name == UNSEEN) => {
                    "this virtax writes in a way this build does not see: nothing leaves".to_owned()
                }
                Some(names) if names.iter().any(|name| name == UNNOTED) => {
                    "a layer is not noted as open yet, and the log says why if it cannot be: nothing leaves".to_owned()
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
        for (tap, at) in keep::taps(taps)? {
            if kernel.is_stopped(at) && !kernel.is_gated(at) {
                println!("{tap:<16}its gate could not be made whole, the log says why: nothing leaves");
            }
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
