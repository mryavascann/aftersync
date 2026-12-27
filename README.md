# aftersync

**aftersync holds back what a virtax machine sends over the network until the pool, the shared storage behind its disks, has everything the machine had written by then.** When the server dies, the pool has every row that a client saw acknowledged. Nothing changes inside the machine, and virtax runs unmodified. [The video](https://youtu.be/FA7VrR7q7-g) shows one server die twice, without it and with it.

![Every acknowledged row of one run, as a dot. With plain virtax the last of them are missing after the server's death; with aftersync none is.](docs/one-death.png)

<!-- picture -->
One death on each side: the pool, 2 ms away, stops answering, and 6 s later the server dies, and its own copy of the disk with it. Plain virtax went on acknowledging rows and lost 40,166 of 121,292. With aftersync the clients waited, and none of 15,499 was lost, although aftersync's own program had been killed 8.5 s before ([every row](prove/numbers/silent-0/silent-0.json)).
<!-- /picture -->

A database acknowledges a commit once its disk has confirmed a flush. On virtax a flush [returns as soon as the storage server has the write](https://docs.virtax.dev/internals/storage), and the write reaches the pool in the background. That keeps a machine's disk fast. It also means that a server that dies can lose what it had not pushed ([the docs put it at up to 2 GiB per disk](https://docs.virtax.dev/concepts/disks)), and rows that a client saw acknowledged can be among it. [No setting makes a flush wait for the pool](https://github.com/boxd-sh/virtax/blob/v0.1.23/sdk/rust/src/disk.rs#L90).

aftersync does three things about that:

1. **It delays the reply, not the flush.** One wait per reply, however many flushes led to it. Each machine gets a gate for that, a packet queue written in eBPF, which keeps working when aftersync's own program is dead.
2. **It keeps the layers of a disk in order.** A virtax disk is a chain of layers, and a copy of the disk puts a new one on top. Right after that, [virtax can bring a later write to the pool before an earlier one](#two-holes-we-found-on-the-way). With aftersync a layer's push waits for the layers below it.
3. **Where virtax is older than 0.1.21, it sets a short local copy aside.** After a power cut the server's own copy of a layer can end earlier than the pool's, and [such a virtax can open it all the same](#two-holes-we-found-on-the-way). aftersync moves that copy away before virtax starts, and virtax reads the layer from the pool. Since 0.1.21 virtax finds out itself which copy it may read, and aftersync leaves them alone.

<!-- price -->
The price is latency, and it depends on the pool. With one 10 ms away, a client of the Postgres below waits 42 ms for a row instead of 1. An upload to Nextcloud, with 41 flushes, takes 221 to 289 ms instead of 196 to 264, and 848 to 1,649 if every flush waits: the means of [three runs](#the-same-runs-three-times) ([more of this](#what-it-costs)).
<!-- /price -->

## Check it

The first two need only Python 3 and a clone of this repository, the third [a throwaway server](#see-it-yourself), and the last two a virtax node with [aftersync on it](#put-it-on-a-node).

| We say | You run | You see | It takes |
|---|---|---|---|
| Plain virtax lost rows that a client saw acknowledged, and aftersync lost none | `python3 prove/table.py prove/numbers/silent-0/silent-0.json` | the two deaths of the picture, counted again from every row that a client was told of | 1 s |
| The numbers on this page are what the experiments found | `python3 prove/readme.py prove/numbers; git diff --stat README.md` | the numbers made again from the raw results, and no difference. It refuses if a row was lost with aftersync. | 2 s |
| **Kill the server:** no acknowledged row dies with it | `./prove.sh short` | four deaths on your own server, two of them with plain virtax, and what each one took | about 5 min |
| **Kill our program:** the gate goes on holding and releasing | `sudo systemctl kill -s KILL aftersync; sudo aftersync status` | every machine still behind its gate, and a higher `WAITED` each time you ask, for one that is writing. systemd starts the program again within seconds. | 1 s |
| It comes and goes under running machines | `sudo ./install.sh remove; sudo ./install.sh` | every machine behind its gate again, and its connections still open | 4 s |

## What is lost when a server dies

Eight clients in a network namespace of their own add rows to an unmodified Postgres in a virtax machine, and write down every row that was acknowledged. In the middle of that the server dies. It comes back, the machine starts, and we count which acknowledged rows are missing. Plain virtax and aftersync take turns on the same server.

- **Disk lost:** every layer that the storage server kept on the server's own disk is deleted, and virtax reads the machine's disk from the pool. What virtax's control program keeps on that disk stays: it is [the only record of which part of the pool holds which disk](https://docs.virtax.dev/setup/backups).
- **Power cut:** the server's disk stays, with only what had been synced to it. In some of the deaths the machine had just been captured (`vx machine capture`): that freezes the newest layer of a disk that is being written, as a copy does.
- **Pool:** a loop device of its own in the same server ("beside the server"), or that device delayed by device-mapper until a synced write to it takes 10 ms ("10 ms away").

Each cell says how many acknowledged rows were **lost**, of how many, added up over the deaths in the last column. A client sends its next row when it has the reply to the last one, so with aftersync there are fewer.

| How the server dies | Pool | Plain virtax | With aftersync | Deaths on each side |
|---|---|---|---|---|
<!-- cuts -->
| Disk lost | 10 ms away | **1,486** of 93,697 | **0** of 2,549 | 4 |
| Disk lost, when the pool had not answered for 3 s | 10 ms away | **45,867** of 89,288 | **0** of 1,459 | 2 |
| Power cut | 10 ms away | **189** of 67,359 | **0** of 2,206 | 3 |
| Power cut, right after the machine was captured | 10 ms away | **77** of 66,117 | **0** of 1,133 | 3 |
<!-- /cuts -->

<!-- total -->
In this table and the folded one below, the server died 59 times with aftersync, with 280,701 acknowledged rows, keys and issues. None was lost.
<!-- /total -->

We simulate a power cut: the file system is shut down without writing anything more (`EXT4_IOC_SHUTDOWN`), every virtax process is killed, the file system is mounted again and virtax starts. It then goes on from its local copy, or from the pool [where that has more](#two-holes-we-found-on-the-way).

<details><summary>More ways to die, and the same ones with the pool elsewhere</summary>

| How the server dies | Pool | Plain virtax | With aftersync | Deaths on each side |
|---|---|---|---|---|
<!-- more -->
| Disk lost | beside the server | **245** of 113,191 | **0** of 59,092 | 5 |
| All of the storage server's directory lost, and virtax then told to go on from the pool | 10 ms away | **160** of 32,899 | **0** of 1,058 | 2 |
| Power cut | beside the server | **4** of 86,150 | **0** of 40,075 | 4 |
| Power cut, right after the machine was captured | beside the server | **0** of 82,190 | **0** of 37,373 | 4 |
| Power cut, one second after the pool had everything | 10 ms away | **0** of 38,248 | **0** of 1,504 | 2 |
| Power cut, one second after the pool had everything | beside the server | **0** of 56,946 | **0** of 26,591 | 3 |
| Disk lost, with aftersync's own program killed before | 10 ms away | not run | **0** of 2,357 | 3 |
| Disk lost, with aftersync's own program killed before | beside the server | not run | **0** of 26,502 | 3 |
| Disk lost, with the database on two disks | 10 ms away | **638** of 88,211 | **0** of 4,113 | 3 |
| Disk lost, when the pool had not answered for 8 s | 10 ms away | **53,085** of 80,432 | **0** of 1,489 | 1 |
| Power cut, when the pool had not answered for 7 s and the disk was copied twice meanwhile | 10 ms away | **3,350** of 103,621 | **0** of 1,131 | 2 |
| Two power cuts: before the first the disk is copied twice, the pool does not answer and aftersync's program is killed; after it all of the disk is read and more is written | beside the server | not run | **0** of 23,797 | 3 × 2 |
| Disk lost, with Redis (`appendfsync always`) in place of Postgres | 10 ms away | **4,948** of 113,842 | **0** of 4,128 | 3 |
| Disk lost, with Redis (`appendfsync always`) in place of Postgres | beside the server | **626** of 103,202 | **0** of 43,755 | 3 |
| Disk lost, with Gitea in place of Postgres, and issues in place of rows | beside the server | **0** of 393 | **0** of 389 | 3 |
<!-- /more -->

</details>

What the clients saw meanwhile:

| Pool | | Plain virtax | With aftersync |
|---|---|---|---|
<!-- rates -->
| beside the server | A client waits, median | 1.1 ms | 2.1 ms |
| beside the server | Rows a second, all eight | 6,202 | 3,117 |
| 10 ms away | A client waits, median | 1.0 ms | 41.5 ms |
| 10 ms away | Rows a second, all eight | 6,891 | 170 |
<!-- /rates -->

A push to the pool that is 10 ms away takes about 20 ms, and what is written while one is under way goes with the next. So a reply waits for one push or for two; in seven of the ten deaths behind this table the median reply waited for two.

## Two holes we found on the way

**A later write without an earlier one.** Right after a copy, virtax pushes the old layer and the new one side by side. If the server dies while the old one is still on its way, the pool can hold a later write without an earlier one, although the machine flushed between the two. In one of these deaths records 0 to 1,925 and 10,956 to 11,918 came back, and nothing in between. A database relies on a flushed write being there when a later one is. With aftersync, a layer's push waits until the layers below it are in the pool.

Here a program writes numbered 64 KiB records and flushes each before the next, faster than the pool takes them: a pool of 64 GiB, at most 40 MB a second. Each number is one death: how many records survived although an earlier one was missing.

| How the server dies | Pool | Plain virtax | With aftersync |
|---|---|---|---|
<!-- order -->
| Disk lost 600 ms after a copy | beside the server | 165, 963, 93, 963 | 0, 0, 0, 0 |
| Disk lost 100 ms after a copy | 10 ms away | 174, 108, 201, 149 | 0, 0, 0, 0 |
<!-- /order -->

<!-- often -->
Whether it happens is a matter of timing. In [three runs of all this](#the-same-runs-three-times) it happened in 16 of 24 deaths on plain virtax, and in 0 of 24 with aftersync.
<!-- /often -->

**A local copy that is shorter than the pool's, before virtax 0.1.21.** After a power cut, virtax opened the copy of a layer on the server's own disk. Unless the pool had the whole layer, it looked first whether the pool had a later 64 MiB file of it, but not how far the pool's last file went. While it ran, it synced that copy only before a checkpoint, as a rule once in 64 MiB of writes, and no more once a disk copy or a capture had frozen the layer. So the copy could end earlier than the pool's, and a server could lose rows that were already safe in the pool.

virtax 0.1.21 closed this: it [looks whether the pool goes on where its own copy ends](https://github.com/boxd-sh/virtax/blob/v0.1.23/worker/storage/src/engine/engine.rs#L2422), and if so reads the layer from the pool. Of a layer that the pool has whole, it reads its own copy only as far as it knows that to be synced. On an older virtax, `aftersync mend` sets such a copy aside before the storage server starts, and keeps it for a day.

Holding replies did not help against that: the rows were in the pool, and virtax did not see that its own copy was shorter. Setting copies aside does not help when the pool is behind. It took both. With virtax 0.1.20 and the pool 10 ms away, every cell adds up two deaths:

| How the server dies | Neither | Replies held only | Copies set aside only | Both |
|---|---|---|---|---|
<!-- parts -->
| Disk lost, when the pool had not answered for 3 s | **32,764** of 64,801 | **0** of 1,094 | **32,365** of 63,409 | **0** of 1,102 |
| Power cut, right after the machine was captured | **16,046** of 32,076 | **1,096** of 1,096 | **64** of 31,541 | **0** of 1,085 |
<!-- /parts -->

## See it yourself

On a throwaway server (Ubuntu 26.04 with `/dev/kvm`; ours had 4 cores and 16 GiB of memory), as a user who may use `sudo`:

```bash
git clone https://github.com/mryavascann/aftersync && cd aftersync
./prove.sh short     # about 5 minutes; without "short" about 6, with more ways to die and the order of writes
```

Without such a server: fork this repository, enable its workflows under Actions and start `one-command`. It does the same on a GitHub runner.

The script makes the server a virtax node, runs the clients in a network namespace, kills virtax four times as described above, and prints what is lost. "Intact" means that Postgres starts and its table and index agree, on whatever is still there:

<!-- proof -->
```text
the server dies                                          acknowledged     lost   database intact
disk lost, the pool was silent        plain virtax             44,430   22,730   yes
disk lost, the pool was silent        with aftersync              557        0   yes
power cut                             plain virtax             21,461      128   yes
power cut                             with aftersync            1,054        0   yes
```
<!-- /proof -->

<!-- server -->
Every result on this page comes from `prove/` and `film/`, run on GitHub's hosted runners (4 cores, 16 GiB of memory, nested virtualisation) with virtax 0.1.23, but for the one table that names another. The raw results are in `prove/numbers/`, the logs [here](https://github.com/mryavascann/aftersync/actions/runs/52129676396) [and here](https://github.com/mryavascann/aftersync/actions/runs/52136157587).
<!-- /server -->

They were measured with aftersync as it was at [0b1a13d](https://github.com/mryavascann/aftersync/tree/0b1a13d), and the other two of the three runs below with 98992fc and e80d70a. What it does was the same in all of them and has not changed since, only what it says.

### The same runs, three times

Since the experiment on the order of writes got its present form, all the experiments ran three times, with virtax 0.1.23 (`parts` with 0.1.20) and with an aftersync that did the same. While it was on, it lost no row in any of them. What plain virtax loses, and what a flush that waits costs, is a matter of timing and of the runner:

| Run | Rows lost with aftersync | Later writes without an earlier one: plain virtax | With aftersync | An upload to Nextcloud, pool 10 ms away, ms: plain virtax | With aftersync | Every flush waits |
|---|---|---|---|---|---|---|
<!-- again -->
| [1](https://github.com/mryavascann/aftersync/actions/runs/52127617746) | 0 of 267,469 | 6 of 8 | 0 of 8 | 196 | 221 | 848 |
| [2, on this page](https://github.com/mryavascann/aftersync/actions/runs/52129676396) | 0 of 280,701 | 8 of 8 | 0 of 8 | 264 | 289 | 1,649 |
| [3](https://github.com/mryavascann/aftersync/actions/runs/52134167862) | 0 of 150,981 | 2 of 8 | 0 of 8 | 218 | 245 | 1,362 |
<!-- /again -->

The raw results of the other two, and why the third is marked as failed, are in [`prove/again/`](prove/again).

## Put it on a node

aftersync is for a server that runs virtax by itself, control and worker in one: it asks virtax's control program there which layers a disk has. It needs kernel 6.17 or later, as virtax does. The pool must not be on the server's own disk, where [virtax's one-server guide](https://docs.virtax.dev/setup/install/one-server) puts it: a lost disk would take the pool too. `/var/lib/virtax/control`, virtax's record of which part of the pool holds which disk, has to survive as well.

```bash
git clone https://github.com/mryavascann/aftersync && cd aftersync
sudo ./install.sh            # the program built in this checkout, or else the released one, checked by its SHA-256
sudo aftersync status        # what is held now, and for which layer
sudo aftersync off           # releases everything and takes the gates away; `sudo aftersync on` puts them back
sudo ./install.sh remove     # removes everything it installed and the copies it set aside, and touches no machine or disk
```

To build it: `sudo apt install gcc make pkg-config clang libbpf-dev libelf-dev zlib1g-dev`, then `cargo build --release` with Rust from [rustup.rs](https://rustup.rs). `off` lasts through a restart of virtax, until `on` or another `./install.sh`. Machines keep running and connections stay open while it is installed. Replies pause once, until the pool has caught up.

What `status` said in one of the runs, with the pool 10 ms away:

```text
TAP              WAITING    OLDEST    WAITED      MEAN   LONGEST  DROPPED  WAITS FOR
virtax-xdda06ce        8    13.7ms      1522    18.6ms    50.0ms        0  dsk_75fbdc960136b9d3c0d3%2e18f525efadf88ad9 (180 KiB on its way)
```

It is one Rust program with its eBPF inside, and two systemd units.

| What happens | What follows |
|---|---|
| aftersync's program is killed, or hangs | The gates are in the kernel and go on holding and releasing. systemd starts the program again within seconds. Until then layers are pushed in virtax's own order, and every machine waits for a new layer. |
| The storage server restarts, or is killed | Machines keep running, as they do without aftersync. |
| virtax is upgraded | `aftersync check` says whether the new version still writes the files we read; the installer asks it first. If the files ever hold writes that our eBPF program did not see, that machine's replies are held and the log says so. |
| The pool stops answering | Machines run on, and their replies wait, without a time limit: a reply released early could acknowledge a row that is then lost. After 10 s the log names the machine. `aftersync off` releases everything at once. |
| aftersync cannot read or do something | It logs that once, tries again, and holds only the machine concerned. |
| aftersync is installed, switched off or upgraded | Replies sent while a machine has no gate carry the same risk as on plain virtax. `aftersync status` names every machine without one. |

### When the storage server's directory is gone

If all of `/var/lib/virtax/storage` is gone after a crash in which every machine had its gate, and virtax's other records are not, aftersync does not let the storage server start. No machine runs then, although `vx machine list` may still say `running`, and `journalctl -u aftersync-mend` asks: "Is its disk mounted?" If it was only unmounted, mount it: everything comes back by itself within a minute. If it is lost, virtax does not go on by itself either: a storage server with a new store [does not serve a disk that was open](https://github.com/boxd-sh/virtax/blob/v0.1.23/worker/storage/src/engine/engine.rs#L2640), because "what the pool has of it may lack its newest writes". virtax cannot know whether it does. With aftersync the pool lacks nothing that a client was told of over the network, so it is safe to go on from there.

That is one of the deaths in the folded table above. Go on from the pool like this. The empty `layers` directory tells aftersync that the old one was given up, and keeps the storage server from taking its store for a new one:

```bash
sudo systemctl stop virtax-worker virtax-storage
sudo sh -c 'rm -rf /var/lib/virtax/storage/* && mkdir -p /var/lib/virtax/storage/layers'
sudo systemctl start virtax-storage virtax-worker
```

virtax then reads the disk from the pool. [A test](prove/install.py) types these three lines on a server that lost the directory, and counts.

## How it works

```text
   machine ──flush──▶ storage server ──log──▶ worker's disk          virtax, unchanged
      │                     │
      │                     └──push──▶ pool
   reply                    ┊           ┊
      ▼                  written     durable                         seen as the files are written
  ┌ tap ┐   needs epoch 41   ┊           ┊
  │ gate│ ─────▶ [ 41 │ 41 │ 42 ] ─ settled ≥ 41 ? ─▶ virtax ─▶ client
  └─────┘         a packet queue in eBPF
```

**What is written and what is safe.** virtax keeps each layer of a disk as a log in 64 MiB files, with a small `pushed` file that says how much of the log the pool has. An eBPF program on `vfs_write` sees the storage server write both and keeps two numbers per layer: written, and in the pool. They are up to date the moment the write returns. No file is polled, and virtax is not asked.

**The gate.** At every machine's tap a program stands ahead of virtax's own. If everything written under the machine is in the pool, a packet passes untouched. If not, it goes through a packet queue that we wrote in eBPF (`Qdisc_ops`). Each waiting packet closes an *epoch*, and each write belongs to the epoch it was made in. So a packet carries a single number, and it may leave once every write up to that epoch is in the pool, on however many layers and disks. Packets stay in order. While the first packet waits, the queue checks those numbers on a kernel timer: after 50 µs at first, then after an eighth of the time waited so far, at most 1 ms. When thousands are released at once they leave in portions, so that the kernel's own backlog does not overflow and drop them.

What is held is what a machine sends through its network card. `vx machine exec`, `logs`, `fs`, `call`, `tunnel` and `console`, and the SSH gateway, use virtax's own channel to the machine and are not held.

**Which layers are under which machine.** A copy, a capture, a wake or a second disk changes that in the middle of traffic. virtax's own records say which disk a layer belongs to, but reading them takes longer than the layer's first write, and some layers are recorded only after it. So when the storage server opens a new layer, fanotify holds it there until the right gate knows the layer.

**The order of layers.** To push a layer, the storage server reads that layer's files. fanotify holds that read until every layer below is in the pool.

## What it costs

Milliseconds until the client has its reply: the medians of two turns. The two pools were measured on different runners, so compare along a row, not down a column. "Every flush waits" is virtax with [one function changed](prove/flush-waits.py), so that a flush returns only when the pool has the disk's newest layer up to there.

| | Flushes per reply | Pool | Plain virtax | With aftersync | Every flush waits |
|---|---|---|---|---|---|
<!-- cost -->
| A row in Postgres, eight clients at once | 1, shared | beside the server | 1.3 | 1.6 to 2.5 | 1.4 to 1.5 |
| A row in Postgres, eight clients at once | 1, shared | 10 ms away | 1.0 | 22 | 23 to 59 |
| A new issue in Gitea | 26 | beside the server | 61 to 62 | 53 to 60 | 88 to 92 |
| A new issue in Gitea | 26 | 10 ms away | 51 to 58 | 73 to 76 | 351 to 583 |
| A small upload to Nextcloud | 41 | beside the server | 271 to 272 | 266 to 269 | 369 to 400 |
| A small upload to Nextcloud | 41 | 10 ms away | 262 to 266 | 286 to 292 | 1,188 to 2,109 |
<!-- /cost -->

A row in Postgres waited for one push here, and mostly for two in the deaths above. With one flush per reply and the pool beside the server, aftersync saves nothing. The more flushes a reply takes, and the farther away the pool is, the more aftersync saves.

<!-- stream -->
A download from a machine runs at 870 MB/s with aftersync and 866 without. While the machine also writes and flushes, 84 to 85 times a second, it is 797 MB/s with aftersync and 830 without.
<!-- /stream -->

A machine that writes faster than its pool can take has its replies wait for the whole backlog. `aftersync status` shows how much that is.

## What is new here

Holding output until what is behind it is safe is an old idea: [external synchrony](https://www.usenix.org/legacy/events/osdi06/tech/nightingale/nightingale_html/index.html) in a file system (2006), [Remus](https://www.usenix.org/legacy/event/nsdi08/tech/full_papers/cully/cully_html/index.html) (2008) and [COLO in QEMU](https://www.qemu.org/docs/master/system/qemu-colo.html) with a second copy of the whole machine, [PipeCloud](https://users.cs.utah.edu/~kobus/docs/pipecloud.pdf) for the disks of Xen machines and a second site (2011), [output gates](https://blog.cloudflare.com/durable-objects-easy-fast-correct-choose-three/) in Durable Objects, and this month [a proposal for a gVisor fork](https://github.com/gfire-sigs/gvx/blob/main/docs/moonshot-external-synchrony.md). We found none that can be installed under running KVM machines without keeping a second copy of them. These parts are ours:

- the hold is a packet queue in eBPF, which keeps working when the program that set it up is dead;
- machines whose disks change layers while they talk: copies, points, sleep and wake;
- the two holes above, found while testing this and closed from outside, the second only for a virtax that has not closed it itself;
- a test that kills the server and counts, with plain virtax as its control.

## In this repository

| | |
|---|---|
| `src/bpf/aftersync.bpf.c` | the kernel side: what is written, what is in the pool, and the queue at the tap |
| `src/keep.rs` | keeps every gate informed of what is under its machine |
| `src/order.rs` | the order of layers |
| `src/mend.rs` | what happens at the start after a death |
| `tests/kernel.rs` | tests against a real kernel, with a stand-in for the storage server |
| `prove/` | the experiments, each with its question in the first lines, and `numbers/`, what they found |

`cargo test` needs no root; `cargo test --test kernel -- --ignored --test-threads=1` needs root and kernel 6.17 or later. `.github/workflows/check.yml` runs both on every push.

By team Yavascan, for the virtax Holiday Hackathon. MIT.
