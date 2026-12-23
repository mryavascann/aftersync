# aftersync

**Nothing a virtax machine says on the network leaves it before what it wrote to its disk earlier is in the pool.** When the server dies, a row that a client was told is committed is still there. The program, the database and virtax itself stay as they are.

A database says "committed" once its disk has confirmed a flush. On virtax a flush [returns as soon as the storage server has the write](https://docs.virtax.dev/internals/storage), and the write goes to the pool in the background. That is what makes a machine's disk fast. It is also why a worker that dies [loses what it had not pushed, at most 2 GiB per disk](https://docs.virtax.dev/concepts/disks): the rows are gone, and the client still has the answer that says they are safe.

There are two ways to close that. Make every flush wait for the pool, and each one costs a trip to it. Or let the machine run on, and hold back only its *answers* until they are true: one wait for an answer, however many flushes it took. aftersync does the second, in the kernel, one gate per machine.

## What a server's death takes with it

Eight clients outside the server add rows to an ordinary Postgres in a virtax machine and write down each row they were told is committed. The server dies under them. It comes back, the machine starts, and we count which of those rows are not there. Plain virtax and aftersync take turns on the same server.

| The server dies | Pool | Plain virtax: told, then gone | With aftersync: told, then gone |
|---|---|---|---|
<!-- cuts -->

With aftersync a client is told of fewer rows in the same time, because each answer waits until it is true:

| Pool | | A client waits, median | Rows a second, eight clients |
|---|---|---|---|
<!-- rates -->

It is not about Postgres. The same with Redis, which syncs every write here, and with Gitea, which writes too slowly for the pool to fall behind:

| | Pool | Plain virtax: told, then gone | With aftersync: told, then gone |
|---|---|---|---|
<!-- programs -->

The last table is about the disk as a whole. Right after a disk is copied, its writes go to a new layer, and virtax pushes the old layer and the new one side by side. If the server dies then, the pool can hold a later write without an earlier one, though the machine flushed between the two. In one of these deaths records 0 to 1,925 and 5,978 to 6,194 came back, and nothing in between. No such disk ever existed, and no database is built to recover from it. Here a program writes numbered 64 KiB records and flushes each before the next. Each number is one death of the server.

| The server dies, after a copy | Pool | Plain virtax: later records there, earlier ones not | With aftersync |
|---|---|---|---|
<!-- order -->

## See it yourself

On a server with nothing else on it (Ubuntu 26.04, `/dev/kvm`, 8 GiB of memory), as a user who may use `sudo`:

```bash
git clone https://github.com/mryavascann/aftersync && cd aftersync
./prove.sh short     # about 5 minutes; without "short", about 8, with more ways to die and the order of writes
```

It makes the server a virtax node, runs the clients in a network namespace of their own, lets the server die four times, and prints what is gone:

```text
the server dies                                            rows told  of them gone  table and index whole
with its machines' disks              plain virtax             8,737             2  yes
with its machines' disks              with aftersync           5,291             0  yes
the power goes, after a copy          plain virtax             8,637         8,637  yes
the power goes, after a copy          with aftersync           4,968             0  yes
```

Every number on this page comes from `prove/`, run on GitHub's hosted runners (4 cores, nested virtualisation, virtax 0.1.18); the raw results are in `prove/numbers/`. How far plain virtax falls behind, and so how much it loses, changes from death to death.

## Put it on a node

```bash
sudo ./install.sh            # what is built here, or the released program; machines keep running, connections stay open
aftersync status             # what waits now, and for which layer
sudo ./install.sh remove     # all of it goes; machines and their disks are not touched
```

```text
TAP              WAITING    OLDEST    WAITED      MEAN   LONGEST  DROPPED  WAITS FOR
virtax-x76b7093        0     0.0ns        84    32.5ms    61.2ms        0  nothing: all is in the pool
virtax-xebcc4be        1    13.1ms       101    27.5ms    49.5ms        0  lyr_03bfda43a46c82bbcaab (284 KiB on its way)
```

It is one Rust program with its eBPF inside, and two systemd units. It needs kernel 6.17, as virtax does, and a node that is both control and worker.

| What happens | What follows |
|---|---|
| Our program is killed, or hangs | The gates live in the kernel and go on holding and letting go. systemd starts the program again, and ends one that gives no sign of life. The first table has a row in which the server dies meanwhile. |
| virtax's storage server is started again, or killed | Machines live on, as they do without us. |
| virtax is upgraded | `aftersync check` says whether the new version still writes what we read. The installer asks it first and changes nothing if it does not fit. A gate whose machine's writes are in the files and were not seen being written closes, and the log says so. |
| The pool stops answering | Machines run on, and what they say waits. After 10 s the log names the machine and how much it waits for. `aftersync off` lets everything go. |
| Something of ours cannot be read or done | It is said once and tried again, and only the machine it is about stays silent. |
| aftersync is installed, switched off, upgraded, or cannot start after a boot | Without a gate a machine speaks as on plain virtax. Until all it said then is in the pool, a power cut leaves what it leaves without aftersync, and `aftersync status` says so. |
| The server is shut down in order | Nothing is set aside at the next start. |

## How it works

```text
   machine ──flush──▶ storage server ──log──▶ worker's disk          virtax, unchanged
      │                     │
      │                     └──push──▶ pool
   answer                   ┊           ┊
      ▼                  written     durable                         read as the files are written
  ┌ tap ┐   needs epoch 41   ┊           ┊
  │ gate│ ─────▶ [ 41 │ 41 │ 42 ] ─ settled ≥ 41 ? ─▶ virtax ─▶ client
  └─────┘         a packet queue in eBPF
```

**1. What is written and what is safe.** virtax keeps each layer of a disk as a log in 64 MiB files, with a small `pushed` file that says how much of the log the pool has. An eBPF program on `vfs_write` sees the storage server write both, and keeps two numbers per layer: written, and in the pool. They are up to date the moment the write returns; no file is polled, and virtax is not asked.

**2. The gate.** At every machine's tap stands a program ahead of virtax's own. If all that was written under the machine is in the pool, the frame passes untouched. If not, it goes through a packet queue that we wrote in eBPF (`Qdisc_ops`, new enough that few have used it). Each frame that waits closes an *epoch*, and each write belongs to the epoch it was made in. So however many layers and disks a machine stands on, a frame needs just one number, and its order never changes. While the first frame waits, the queue looks at those numbers again on a kernel timer: after 50 µs at first, then after an eighth of the time waited so far, 1 ms at most. What waited together is let go in portions, large frames counted by their size: the kernel has room for a thousand frames on their way, for all machines together, and throws away the rest.

**3. Which layers are under which machine.** A copy, a capture, a wake or a second disk changes that in the middle of traffic. virtax's own records say whose a layer is, but only a moment after its first write. Until a new layer is placed, every machine waits for what is on its way in it, since it could be any machine's. To keep that moment from reaching the neighbours, the storage server is held as it opens a new layer (fanotify) until the right gate knows about it.

**4. The order of layers.** The storage server's push of a layer reads that layer's files. fanotify lets us hold that read until every layer below is in the pool. This is what keeps a disk from ever having its later half only.

**5. After the server died.** virtax opens the copy on the worker's own disk if there is one, and after a power cut that copy may be *shorter* than the pool's: a server that had been idle for a second, with everything in the pool, can still lose rows it told of (the "after a second" row in the first table). Before the storage server starts, `aftersync mend` sets such a copy aside, and virtax reads the layer from the pool. The copy is kept beside the layers for a day.

What a gate holds is what a machine says on its network. `vx machine exec`, the console, `vx machine tunnel` and the SSH gateway reach a machine over virtax's own line, not over its network card, and pass at once.

## What it costs

Median of 25 in ms, and in brackets what one in ten takes longer than; two turns each. The last column is virtax with [one function changed](prove/flush-waits.py) so that every flush waits for the pool.

| | Pool | Plain virtax | With aftersync | Every flush waits |
|---|---|---|---|---|
<!-- cost -->

<!-- stream -->

A machine that writes faster than its pool takes will have its answers wait for the whole backlog. That is the promise at work: `aftersync status` shows how much is on its way.

## What is new here

Holding output until the writes behind it are durable is an old and good idea: [external synchrony](https://www.usenix.org/legacy/events/osdi06/tech/nightingale/nightingale_html/index.html) in a file system (2006), [PipeCloud](https://users.cs.utah.edu/~kobus/docs/pipecloud.pdf) for Xen and a second site (2011), [output gates](https://blog.cloudflare.com/durable-objects-easy-fast-correct-choose-three/) in Durable Objects, and this month [an attempt in a gVisor fork](https://github.com/gfire-sigs/gvx/blob/main/docs/moonshot-external-synchrony.md). We found no version one can install for KVM machines on Linux. These parts are ours:

- the hold itself is a packet queue in eBPF, which goes on working when the program that set it up is dead;
- a machine whose disks change layers while it speaks: copies, points, sleep and wake;
- the hole between two layers of one disk, found while testing this, and closed from outside with fanotify;
- the shorter copy after a power cut, found the same way;
- a test that kills the server and counts, with plain virtax as its control.

## In this repository

| | |
|---|---|
| `src/bpf/aftersync.bpf.c` | the kernel side: what is written, what is in the pool, and the queue at the tap |
| `src/keep.rs` | keeps every gate told what is under its machine |
| `src/order.rs` | the order of layers |
| `src/mend.rs` | what happens at the start after a death |
| `tests/kernel.rs` | tests against a real kernel, with a stand-in for the storage server |
| `prove/` | the experiments. Each says at its top what it asks: `cut.py`, `order.py`, `keys.py`, `apps.py`, `install.py`, `change.py`, `pause.py`, `stream.py`, `born.py` |

`cargo test` needs no rights; `cargo test --test kernel -- --ignored --test-threads=1` needs root and a 6.17 kernel. `.github/workflows/check.yml` runs both on every push.

By team Yavascan, for the virtax Holiday Hackathon. MIT.
