//! What we read of virtax's own records: which taps and disks a machine has, and which layers a disk stands on.
use std::collections::BTreeMap;

use anyhow::{Context, bail};
use serde::Deserialize;

/// A machine on this worker, as the worker keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Machine {
    #[serde(default)]
    pub taps: Vec<String>,
    #[serde(default)]
    pub volumes: Vec<String>,
}

/// A layer of a disk. A live one takes the machine's writes; a frozen one is whole once the pool has all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub name: String,
    pub live: bool,
    pub whole: bool,
}

pub type Machines = BTreeMap<String, Machine>;

/// A disk's layers, from the bottom up, by the disk's name.
pub type Disks = BTreeMap<String, Vec<Layer>>;

/// Reads the worker's `held.json`.
pub fn machines(held: &[u8]) -> anyhow::Result<Machines> {
    serde_json::from_slice(held).context("the worker's record of its machines")
}

/// Reads what `virtax-control layers` prints.
pub fn disks(listing: &str) -> anyhow::Result<Disks> {
    let mut disks = Disks::new();
    let mut disk = None;
    for line in listing.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["DISK", name] => disk = Some(disks.entry((*name).to_owned()).or_default()),
            [""] | ["OPEN" | "HELD", _] | ["LAYER", "IS", "WHOLE", "SEGMENTS"] => {}
            [name, state @ ("live" | "frozen"), whole @ ("-" | "yes" | "no"), _] => {
                disk.as_mut().with_context(|| format!("a layer before any disk: {line:?}"))?.push(Layer {
                    name: (*name).to_owned(),
                    live: *state == "live",
                    whole: *whole == "yes",
                });
            }
            _ => bail!("not a line of a listing of layers: {line:?}"),
        }
    }
    Ok(disks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_names_every_disks_layers_from_the_bottom_up() {
        let listing = "DISK\tdsk_a\nOPEN\tworker-0\nHELD\t-\nLAYER\tIS\tWHOLE\tSEGMENTS\nlyr_1\tfrozen\tyes\t4\nlyr_2\tfrozen\tno\t1\ndsk_a.18f\tlive\t-\t0\n\nDISK\tdsk_b\nOPEN\t-\nHELD\t-\nLAYER\tIS\tWHOLE\tSEGMENTS\n";
        let disks = disks(listing).unwrap();
        let layer = |name: &str, live, whole| Layer { name: name.to_owned(), live, whole };
        assert_eq!(
            disks["dsk_a"],
            [layer("lyr_1", false, true), layer("lyr_2", false, false), layer("dsk_a.18f", true, false)]
        );
        assert!(disks["dsk_b"].is_empty());
    }

    #[test]
    fn a_listing_in_another_shape_is_refused_and_not_half_read() {
        for listing in
            ["lyr_1\tfrozen\tyes\t4\n", "DISK\tdsk_a\nlyr_1\tmelting\tyes\t4\n", "DISK\tdsk_a\nlyr_1\tlive\n"]
        {
            assert!(disks(listing).is_err(), "{listing:?}");
        }
    }

    #[test]
    fn a_machine_is_read_by_what_we_need_of_it_whatever_else_is_kept() {
        let held = br#"{"mch_1": {"regions": [{"name": "r"}], "taps": ["virtax-x0011aab"], "volumes": ["dsk_a", "dsk_b"], "left": []}, "mch_2": {"regions": [], "taps": []}}"#;
        let machines = machines(held).unwrap();
        assert_eq!(machines["mch_1"].taps, ["virtax-x0011aab"]);
        assert_eq!(machines["mch_1"].volumes, ["dsk_a", "dsk_b"]);
        assert!(machines["mch_2"].volumes.is_empty());
    }
}
