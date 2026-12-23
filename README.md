# aftersync

**aftersync holds back every reply of a virtax machine until what the machine wrote before it is in the pool.** When the server dies, a row that a client was told is committed is still there. The program, the database and virtax itself are not modified.

A database reports a commit once its disk has confirmed a flush. On virtax a flush [returns as soon as the storage server has the write](https://docs.virtax.dev/internals/storage), and the write reaches the pool in the background. That keeps a machine's disk fast. It also means that a worker that dies [loses what it had not pushed, at most 2 GiB per disk](https://docs.virtax.dev/concepts/disks): the rows are gone, and the client still has the reply that says they are safe.

Making every flush wait for the pool would close that, at the price of a wait per flush. aftersync lets the machine run on and delays only its replies: one wait per reply, however many flushes led to it. The gate is a packet queue written in eBPF, one per machine, and it keeps working when aftersync's own program is dead.

## What a dead server takes with it

![Every row that clients were told is committed, as a dot. With plain virtax the last of them are gone after the server's death; with aftersync none is.](docs/one-death.png)

Eight clients in a network of their own add rows to an ordinary Postgres in a virtax machine, and write down every row they were told is committed. The server dies under them. It comes back, the machine starts, and we count which of those rows are missing. Plain virtax and aftersync take turns on the same server. Each cell says how many rows are **gone**, of the rows that were told.

| How the server dies | Pool beside the server: plain virtax | with aftersync | Pool 10 ms away: plain virtax | with aftersync | Deaths, each side |
|---|---|---|---|---|---|
<!-- cuts -->

"Disk lost" deletes everything the storage server had on the worker's disk. In a "power cut" that disk keeps only what had been synced to it: the file system is shut down as it stands (`EXT4_IOC_SHUTDOWN`), every virtax process is killed, and all of it starts again.

<details><summary>More ways to die</summary>

| How the server dies | Pool beside the server: plain virtax | with aftersync | Pool 10 ms away: plain virtax | with aftersync | Deaths, each side |
|---|---|---|---|---|---|
<!-- more -->

</details>

Holding a reply takes time, so clients that wait for each row get fewer of them in:

| | Pool beside the server: plain virtax | with aftersync | Pool 10 ms away: plain virtax | with aftersync |
|---|---|---|---|---|
<!-- rates -->

## Two holes we found on the way

**A later write without an earlier one.** Right after a disk is copied, its writes go to a new layer, and virtax pushes the old layer and the new one side by side. If the server dies then, the pool can hold a later write without an earlier one, although the machine flushed between the two. In one of these deaths records 0 to 1,925 and 5,978 to 6,194 came back, and nothing in between. No such disk ever existed, and a database relies on a flushed write being there when a later one is. With aftersync, a layer's push waits until the layers below it are in the pool.

Here a program writes numbered 64 KiB records and flushes each before the next. Each number is one death: how many later records were there while earlier ones were not.

| How the server dies | Pool | Plain virtax | With aftersync |
|---|---|---|---|
<!-- order -->

**A local copy that is shorter than the pool's.** After a power cut, virtax opens the copy of a layer on the worker's own disk if there is one. That copy may end earlier than the pool's, because nothing had synced it. So a server can lose rows that were safely in the pool; the fourth row of the first table shows it. Before the storage server starts, `aftersync mend` sets such a copy aside, and virtax reads the layer from the pool. The copy is kept for a day.

## See it yourself

On a server with nothing else on it (Ubuntu 26.04, `/dev/kvm`, 8 GiB of memory), as a user who may use `sudo`:

```bash
git clone https://github.com/mryavascann/aftersync && cd aftersync
./prove.sh short     # about 5 minutes; without "short" about 8, with more ways to die and the order of writes
```

It makes the server a virtax node, runs the clients in a network namespace, kills virtax four times as described above, and prints what is gone:

<!-- proof -->

<!-- server -->
How far plain virtax is behind, and so how much it loses, changes from death to death.

## Put it on a node

aftersync is for a server that runs virtax by itself, control and worker in one. It needs kernel 6.17, as virtax does.

```bash
sudo ./install.sh            # the program built in this checkout, or else the released one, checked by its SHA-256
sudo aftersync status        # what is held now, and for which layer
sudo aftersync off           # releases everything and takes the gates away, until `sudo aftersync on`
sudo ./install.sh remove     # all of it goes, with the copies it set aside; machines and their disks are not touched
```

To build it: `sudo apt install clang libbpf-dev libelf-dev zlib1g-dev`, then `cargo build --release`. Machines keep running and connections stay open while it is installed. Replies pause until what is already on its way is in the pool.

```text
TAP              WAITING    OLDEST    WAITED      MEAN   LONGEST  DROPPED  WAITS FOR
virtax-x76b7093        0     0.0ns        84    32.5ms    61.2ms        0  nothing: all is in the pool
virtax-xebcc4be        1    13.1ms       101    27.5ms    49.5ms        0  lyr_03bfda43a46c82bbcaab (284 KiB on its way)
```

It is one Rust program with its eBPF inside, and two systemd units.

| What happens | What follows |
|---|---|
| aftersync's program is killed, or hangs | The gates are in the kernel and go on holding and releasing. systemd starts the program again, and it takes up the rest: placing new layers and keeping their order. |
| The storage server restarts, or is killed | Machines keep running, as they do without aftersync. |
| virtax is upgraded | `aftersync check` says whether the new version still writes the files we read. The installer asks it first and changes nothing if they do not fit. If the files ever hold writes that our eBPF program did not see, that machine's replies are held and the log says so. |
| The pool stops answering | Machines run on, and their replies wait. After 10 s the log names the machine and how much it waits for. `aftersync off` releases everything at once. With or without aftersync, virtax itself makes a machine's writes wait once too much of them is on its way. |
| aftersync cannot read or do something | It logs that once, tries again, and holds only the machine concerned. |
| aftersync is installed, switched off or upgraded | A reply that was sent without a gate is as safe as on plain virtax. `aftersync status` says so until all of it is in the pool, and names every machine that has no gate. |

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

**The gate.** At every machine's tap a program stands ahead of virtax's own. If everything written under the machine is in the pool, a packet passes untouched. If not, it goes through a packet queue that we wrote in eBPF (`Qdisc_ops`). Each waiting packet closes an *epoch*, and each write belongs to the epoch it was made in. However many layers and disks a machine has, a packet therefore needs just one number, and packets never change their order. While the first packet waits, the queue checks those numbers on a kernel timer: after 50 µs at first, then after an eighth of the time waited so far, at most 1 ms. When thousands are released at once they leave in portions, so that the kernel's own backlog does not overflow and drop them.

What is held is what a machine sends through its network card. `vx machine exec`, the console, `vx machine tunnel` and the SSH gateway use virtax's own channel to the machine and are not held.

**Which layers are under which machine.** A copy, a capture, a wake or a second disk changes that in the middle of traffic. virtax's own records say whose a layer is, but only a moment after its first write. So when the storage server opens a new layer, fanotify holds it there until the right gate knows the layer. Without that the new layer has to count for every machine until it is placed, and so it does while our program is not there.

**The order of layers.** To push a layer, the storage server reads that layer's files. fanotify holds that read until every layer below is in the pool.

## What it costs

Milliseconds until the client has its reply: the medians of two turns. "Every flush waits" is virtax with [one function changed](prove/flush-waits.py), so that a flush returns only when the pool has it.

| | Flushes | Pool beside the server: plain virtax | with aftersync | every flush waits | Pool 10 ms away: plain virtax | with aftersync | every flush waits |
|---|---|---|---|---|---|---|---|
<!-- cost -->

Where a reply takes one flush, as in Postgres, the two ways cost about the same. The more flushes it takes, the more aftersync saves.

<!-- stream -->

A machine that writes faster than its pool can take has its replies wait for the whole backlog. `aftersync status` shows how much that is.

## What is new here

Holding output until the writes behind it are durable is an old idea: [external synchrony](https://www.usenix.org/legacy/events/osdi06/tech/nightingale/nightingale_html/index.html) in a file system (2006), [PipeCloud](https://users.cs.utah.edu/~kobus/docs/pipecloud.pdf) for Xen and a second site (2011), [output gates](https://blog.cloudflare.com/durable-objects-easy-fast-correct-choose-three/) in Durable Objects, and this month [an attempt in a gVisor fork](https://github.com/gfire-sigs/gvx/blob/main/docs/moonshot-external-synchrony.md). We found no version one can install for KVM machines on Linux. These parts are ours:

- the hold is a packet queue in eBPF, which keeps working when the program that set it up is dead;
- machines whose disks change layers while they talk: copies, points, sleep and wake;
- the two holes above, found while testing this and closed from outside;
- a test that kills the server and counts, with plain virtax as its control.

## In this repository

| | |
|---|---|
| `src/bpf/aftersync.bpf.c` | the kernel side: what is written, what is in the pool, and the queue at the tap |
| `src/keep.rs` | keeps every gate informed of what is under its machine |
| `src/order.rs` | the order of layers |
| `src/mend.rs` | what happens at the start after a death |
| `tests/kernel.rs` | tests against a real kernel, with a stand-in for the storage server |
| `prove/` | the experiments. Each says at its top what it asks: `cut.py`, `order.py`, `keys.py`, `apps.py`, `install.py`, `change.py`, `pause.py`, `stream.py`, `born.py` |

`cargo test` needs no rights; `cargo test --test kernel -- --ignored --test-threads=1` needs root and a 6.17 kernel. `.github/workflows/check.yml` runs both on every push.

By team Yavascan, for the virtax Holiday Hackathon. MIT.
