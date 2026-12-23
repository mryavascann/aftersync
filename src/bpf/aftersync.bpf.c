// SPDX-License-Identifier: MIT OR GPL-2.0-only
//
// What a machine says waits here, in the kernel, until the pool has what the machine wrote before it said it.
//
//   wrote     sees the storage server write its files: a layer's log (what a machine wrote) and the server's own mark of
//             how much of that log the pool has. Per layer it keeps both.
//   leaving   stands at the machine's tap, before virtax. With nothing to wait for, a frame goes on untouched.
//   aftersync a packet queue. It lets a frame go once every layer under the machine has settled what was written before
//             the frame came.
//   back      gives a frame that waited back to the tap, where virtax takes it as if it had just been said.
//
// None of it needs a program of ours to be alive: with ours dead, frames still wait for what they need, and still leave.
#include "kernel.h"
#include <bpf/bpf_core_read.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>

char LICENSE[] SEC("license") = "Dual MIT/GPL";

#define READ_ONCE(x) (*(volatile typeof(x) *)&(x))
#define WRITE_ONCE(x, value) (*(volatile typeof(x) *)&(x) = (value))

#define NAME 64				/* a layer's directory, as the storage server spells it */
#define LAYERS 64			/* layers under one machine that are not whole in the pool */
#define SLOTS 16			/* layers nobody has told us of */
#define CROWD (SLOTS + 1)
#define MARKS 32			/* must be a power of two */
#define SEGMENT (64ULL << 20)
#define BLOCK 4096
/* The mark of a frame on its way through the queue, and of one that has been through it; below it, its number. */
#define SENT_ASIDE 0x60000000
#define GIVEN_BACK 0x70000000
#define NUMBER 0x0fffffff
#define TCX_NEXT (-1)
#define TCX_DROP 2
#define QUEUED 0
#define DROPPED 1
#define ROOM 20000			/* frames of one machine that may wait */
#define SOONEST 50000ULL		/* ns between two looks at a frame that waits */
#define LATEST 1000000ULL
/* Frames let go and not back at the tap yet. The kernel has room for a thousand on their way (netdev_max_backlog, which all
 * machines share), takes 64 of them at a time, and throws away what is too much. Each of ours goes through there twice, and
 * once more where a machine is reached over a pair of cards; a large one may be cut into frames of PART bytes for that. */
#define ABROAD 16
#define PART 1500
#define PAUSE 20000ULL			/* ns until those are looked at again */
#define LOST 1000000ULL			/* ns after which one that is not back will not come */

/* An epoch is the time between two frames that had to wait. A write belongs to the epoch it was made in, and a frame needs
 * every write up to its own epoch: so what a frame needs is one number, whatever the layers under its machine become. */
struct mark { __u64 end, epoch; };

struct layer {
	struct bpf_spin_lock lock;
	__u32 known;			/* the program that looks after the gates has said whose it is */
	__u64 written, durable;		/* bytes of its log: written here, and in the pool */
	__u64 settled;			/* every write up to this epoch is in the pool */
	__u32 first, marks;
	struct mark mark[MARKS];
	__u32 place, pad;		/* of one nobody has told us of: its slot, counted from 1, or CROWD */
};

/* With more layers than there is room for, `layers` says how many there are, and nothing leaves. */
struct scope { __u32 layers; __u32 pad; char layer[LAYERS][NAME]; };

/* A layer nobody has told us of may be under any machine: until someone does, it is under every one. */
struct slot { __u32 taken; __u32 pad; char layer[NAME]; };
#define WRITING 1
#define TAKEN 2

struct frame {
	struct sk_buff __kptr *skb;
	struct bpf_list_node node;
	__u64 epoch, since;
	__u32 size, pad;
};

#define __contains(name, member) __attribute__((btf_decl_tag("contains:" #name ":" #member)))

struct gate {
	struct bpf_spin_lock lock;
	__u32 tap;			/* its index */
	struct bpf_list_head queue __contains(frame, node);
	/* Frames sent to the queue, let go by it, and back at the tap or lost on the way there. They are numbered, so that the
	 * next one that is back tells of those that were lost. */
	__u32 sent, given, back, pad;
	__u64 given_at;
	__u64 waiting;
	__u64 waited, dropped;
	__u64 sum_ns, longest_ns;
	__u64 since;			/* when the frame at the head came; 0: none waits */
};

struct host {
	__u64 directory;		/* where the storage server keeps its layers: inode and device */
	__u32 device;
	__u32 strangers;		/* layers written that nobody has told us whose they are */
	__u64 epoch;
	__u64 blind;			/* times the pool had more than we saw written */
	__u32 crowd, pad;		/* strangers that no slot was free for: with any, nothing leaves */
};

struct { __uint(type, BPF_MAP_TYPE_ARRAY); __uint(max_entries, 1); __type(key, __u32); __type(value, struct host); } hosts SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_HASH); __uint(max_entries, 16384); __type(key, char[NAME]); __type(value, struct layer); } layers SEC(".maps");
/* A layer as it starts, for a value too large for the stack. */
struct blank { char bytes[sizeof(struct layer)]; };
struct { __uint(type, BPF_MAP_TYPE_ARRAY); __uint(max_entries, 1); __type(key, __u32); __type(value, struct blank); } blanks SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_HASH); __uint(max_entries, 4096); __type(key, __u32); __type(value, struct scope); } scopes SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_HASH); __uint(max_entries, 4096); __type(key, __u32); __type(value, __u32); } sides SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_HASH); __uint(max_entries, 4096); __type(key, __u32); __type(value, struct gate); } gates SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_ARRAY); __uint(max_entries, SLOTS); __type(key, __u32); __type(value, struct slot); } slots SEC(".maps");
struct { __uint(type, BPF_MAP_TYPE_RINGBUF); __uint(max_entries, 1 << 16); } events SEC(".maps");

extern void *bpf_obj_new_impl(__u64 local_type_id, void *meta) __ksym;
extern void bpf_obj_drop_impl(void *kptr, void *meta) __ksym;
extern int bpf_list_push_back_impl(struct bpf_list_head *head, struct bpf_list_node *node, void *meta, __u64 off) __ksym;
extern struct bpf_list_node *bpf_list_pop_front(struct bpf_list_head *head) __ksym;
extern struct bpf_list_node *bpf_list_front(struct bpf_list_head *head) __ksym;
extern void bpf_kfree_skb(struct sk_buff *skb) __ksym;
extern void bpf_qdisc_skb_drop(struct sk_buff *skb, struct bpf_sk_buff_ptr *to_free) __ksym;
extern void bpf_qdisc_bstats_update(struct Qdisc *sch, const struct sk_buff *skb) __ksym;
extern void bpf_preempt_disable(void) __ksym;
extern void bpf_preempt_enable(void) __ksym;
extern void bpf_qdisc_watchdog_schedule(struct Qdisc *sch, __u64 expire, __u64 delta_ns) __ksym;

#define frame_of(n) ((struct frame *)((void *)(n) - __builtin_offsetof(struct frame, node)))

static __always_inline struct host *the_host(void)
{
	__u32 zero = 0;

	return bpf_map_lookup_elem(&hosts, &zero);
}

/* ---- What the storage server writes ---- */

static __always_inline void note_written(struct layer *l, __u64 end, __u64 epoch)
{
	struct mark *last;

	bpf_spin_lock(&l->lock);
	if (end <= l->durable)
		goto out;
	if (l->durable >= l->written) {
		/* Nothing was on its way: all that was written before this epoch is in the pool. */
		l->settled = epoch - 1;
		l->marks = 0;
	}
	if (end > l->written)
		l->written = end;
	last = &l->mark[(l->first + l->marks - 1) & (MARKS - 1)];
	if (l->marks && (epoch <= last->epoch || l->marks >= MARKS)) {
		/* The newest mark takes this write in. With no room for one more, what needs that mark waits a little longer; its
		 * epoch stays, or what came between the two would be let go too soon. */
		last->end = l->written;
	} else {
		last = &l->mark[(l->first + l->marks) & (MARKS - 1)];
		last->end = l->written;
		last->epoch = epoch;
		l->marks++;
	}
out:
	bpf_spin_unlock(&l->lock);
}

static __always_inline bool note_durable(struct layer *l, __u64 through)
{
	bool blind, some = false;
	struct mark *m;
	int i;

	bpf_spin_lock(&l->lock);
	/* A log that is opened again goes on in its next file. More than that in the pool than we saw written: someone writes
	 * it in a way we do not see. */
	blind = l->written && through > l->written + SEGMENT + BLOCK;
	if (through > l->written)
		l->written = through;
	for (i = 0; i < MARKS; i++) {
		m = &l->mark[l->first & (MARKS - 1)];
		if (!l->marks || m->end > through)
			break;
		l->settled = m->epoch;
		l->first++;
		l->marks--;
		some = true;
	}
	/* Nothing was written between the last mark that settled and the next one. */
	if (some && l->marks)
		l->settled = l->mark[l->first & (MARKS - 1)].epoch - 1;
	l->durable = through;
	bpf_spin_unlock(&l->lock);
	return blind;
}

static __always_inline bool begin(const char *name)
{
	__u32 zero = 0;
	struct blank *blank = bpf_map_lookup_elem(&blanks, &zero);

	return blank && !bpf_map_update_elem(&layers, name, blank, BPF_NOEXIST);
}

static __always_inline __u32 take_slot(const char *name)
{
	struct slot *slot;
	__u32 i, at;

	for (i = 0; i < SLOTS; i++) {
		at = i;
		slot = bpf_map_lookup_elem(&slots, &at);
		if (slot && !READ_ONCE(slot->taken) && !__sync_val_compare_and_swap(&slot->taken, 0, WRITING)) {
			__builtin_memcpy(slot->layer, name, NAME);
			__sync_fetch_and_add(&slot->taken, TAKEN - WRITING);
			return i + 1;
		}
	}
	return CROWD;
}

static __always_inline void leave_slot(struct host *h, __u32 place)
{
	__u32 at = place - 1;
	struct slot *slot = bpf_map_lookup_elem(&slots, &at);

	if (slot)
		__sync_lock_test_and_set(&slot->taken, 0);
	else
		__sync_fetch_and_sub(&h->crowd, 1);
	__sync_fetch_and_sub(&h->strangers, 1);
}

/* A layer nobody has told us of. Its slot is taken before it is there: whoever looks in between waits. */
static __always_inline struct layer *stranger(struct host *h, const char *name)
{
	struct layer *l;
	__u32 place;

	__sync_fetch_and_add(&h->strangers, 1);
	place = take_slot(name);
	if (place == CROWD)
		__sync_fetch_and_add(&h->crowd, 1);
	if (begin(name)) {
		bpf_ringbuf_output(&events, (void *)name, NAME, 0);
		l = bpf_map_lookup_elem(&layers, name);
		if (l)
			WRITE_ONCE(l->place, place);
		return l;
	}
	/* Another thread was first; or there is no room for it, and what is written to it is not seen. */
	leave_slot(h, place);
	l = bpf_map_lookup_elem(&layers, name);
	if (!l)
		__sync_fetch_and_add(&h->blind, 1);
	return l;
}

struct pushed { char magic[4]; __u32 version; __u64 tag, through; };

static __always_inline void saw(struct file *file, const char *buf, long long *pos, long ret)
{
	char own[16] = {}, name[NAME] = {}, comm[16] = {};
	struct dentry *entry, *directory;
	struct host *h = the_host();
	__u64 ordinal = 0, epoch;
	long long end = 0;
	struct pushed pushed;
	struct inode *home;
	struct layer *l;
	int i;

	if (!h || ret <= 0)
		return;
	entry = file->f_path.dentry;
	directory = entry->d_parent;
	home = directory->d_parent->d_inode;
	if (!home || home->i_ino != h->directory || home->i_sb->s_dev != h->device)
		return;
	bpf_probe_read_kernel_str(own, sizeof(own), entry->d_name.name);
	bpf_probe_read_kernel_str(name, sizeof(name), directory->d_name.name);
	epoch = READ_ONCE(h->epoch);

	if (!bpf_strncmp(own, sizeof("pushed.new"), "pushed.new")) {
		if (bpf_probe_read_user(&pushed, sizeof(pushed), buf) || bpf_strncmp(pushed.magic, 4, "VXPU"))
			return;
		l = bpf_map_lookup_elem(&layers, name);
		if (!l)
			l = stranger(h, name);
		if (l && note_durable(l, pushed.through) && READ_ONCE(l->known))
			__sync_fetch_and_add(&h->blind, 1);
		return;
	}
	for (i = 0; i < sizeof(own) && own[i]; i++) {
		if (own[i] < '0' || own[i] > '9')
			return;
		ordinal = ordinal * 10 + own[i] - '0';
	}
	/* What these threads write came from the pool. */
	bpf_get_current_comm(comm, sizeof(comm));
	if (!i || !bpf_strncmp(comm, 13, "virtax-chunks"))
		return;
	l = bpf_map_lookup_elem(&layers, name);
	if (!l)
		l = stranger(h, name);
	bpf_probe_read_kernel(&end, sizeof(end), pos);
	if (l)
		note_written(l, ordinal * SEGMENT + end, epoch);
}

/* The kernel does not begin a program on a processor where it has been cut into and is not done: a write that ends just then
 * goes by unseen. So it is not cut into, but for a few instructions, and there are two of it, one after the other: what the
 * first missed the second sees. To see a write twice changes nothing. */
SEC("fexit/vfs_write")
int BPF_PROG(wrote, struct file *file, const char *buf, size_t count, long long *pos, long ret)
{
	bpf_preempt_disable();
	saw(file, buf, pos, ret);
	bpf_preempt_enable();
	return 0;
}

SEC("fexit/vfs_write")
int BPF_PROG(wrote_again, struct file *file, const char *buf, size_t count, long long *pos, long ret)
{
	bpf_preempt_disable();
	saw(file, buf, pos, ret);
	bpf_preempt_enable();
	return 0;
}

/* Takes a layer in: from here on it is under the machines whose scope names it, and under no other. One program does it, so
 * that a stranger is counted out exactly once. `written` and `durable` are what its files say, for what was written before
 * we could see it; 0 when we saw it from its first byte. */
struct known { char layer[NAME]; __u64 written, durable; };
#define AGAIN 2

SEC("syscall")
int know(struct known *asked)
{
	struct host *h = the_host();
	__u64 written, durable;
	struct layer *l;
	char name[NAME];
	__u32 before;
	bool ours;

	if (!h)
		return -1;
	__builtin_memcpy(name, asked->layer, NAME);
	ours = begin(name);
	l = bpf_map_lookup_elem(&layers, name);
	if (!l)
		return -1;
	/* It is being made at this moment. */
	if (!ours && !READ_ONCE(l->known) && !READ_ONCE(l->place))
		return AGAIN;
	written = asked->written;
	durable = asked->durable;
	bpf_spin_lock(&l->lock);
	if (durable > l->durable)
		l->durable = durable;
	if (written > l->written) {
		l->written = written;
		if (!l->marks) {
			l->marks = 1;
			l->mark[l->first & (MARKS - 1)].epoch = 1;
		}
		l->mark[(l->first + l->marks - 1) & (MARKS - 1)].end = written;
	}
	/* What we did not see being written may be from before any frame that waits. */
	if (written && l->written > l->durable)
		l->settled = 0;
	before = l->known;
	l->known = 1;
	bpf_spin_unlock(&l->lock);
	if (!before && !ours)
		leave_slot(h, READ_ONCE(l->place));
	return 0;
}

/* ---- What the machine says ---- */

static __always_inline bool layer_settled(const char *name, __u64 epoch)
{
	struct layer *l = bpf_map_lookup_elem(&layers, name);

	return l && (READ_ONCE(l->written) <= READ_ONCE(l->durable) || READ_ONCE(l->settled) >= epoch);
}

/* Whether all that was written under this machine up to `epoch` is in the pool. */
static __always_inline bool settled(__u32 side, __u64 epoch)
{
	struct host *h = the_host();
	__u32 i, at, taken;
	struct scope *s;
	struct slot *slot;

	if (!h || READ_ONCE(h->crowd))
		return false;
	/* The slots before the scope: a layer gets into the scope first, and out of its slot then. */
	for (i = 0; READ_ONCE(h->strangers) && i < SLOTS; i++) {
		at = i;
		slot = bpf_map_lookup_elem(&slots, &at);
		taken = slot ? READ_ONCE(slot->taken) : 0;
		if (taken == WRITING || (taken && !layer_settled(slot->layer, epoch)))
			return false;
	}
	s = bpf_map_lookup_elem(&scopes, &side);
	if (!s || s->layers > LAYERS)
		return false;
	for (i = 0; i < LAYERS && i < s->layers; i++)
		if (!layer_settled(s->layer[i], epoch))
			return false;
	return true;
}

SEC("tcx/ingress")
int leaving(struct __sk_buff *skb)
{
	__u32 tap = skb->ifindex, *side = bpf_map_lookup_elem(&sides, &tap), next;
	struct gate *g = side ? bpf_map_lookup_elem(&gates, side) : NULL;

	if (!g)
		return TCX_DROP;
	if ((skb->mark & ~NUMBER) == GIVEN_BACK) {
		next = (skb->mark + 1) & NUMBER;
		if (((next - READ_ONCE(g->back)) & NUMBER) <= NUMBER / 2)
			WRITE_ONCE(g->back, next);
		skb->mark = 0;
		return TCX_NEXT;
	}
	/* One that need not wait still goes behind those that do. */
	if (!((READ_ONCE(g->sent) - READ_ONCE(g->back)) & NUMBER) && settled(*side, ~0ULL))
		return TCX_NEXT;
	skb->mark = SENT_ASIDE | (__sync_fetch_and_add(&g->sent, 1) & NUMBER);
	return bpf_redirect(*side, 0);
}

SEC("tcx/ingress")
int back(struct __sk_buff *skb)
{
	__u32 end = skb->ifindex, *side = bpf_map_lookup_elem(&sides, &end);
	struct gate *g = side ? bpf_map_lookup_elem(&gates, side) : NULL;

	if (!g || (skb->mark & ~NUMBER) != SENT_ASIDE)
		return TCX_DROP;
	skb->mark = GIVEN_BACK | (skb->mark & NUMBER);
	return bpf_redirect(g->tap, BPF_F_INGRESS);
}

static __always_inline unsigned int size_of(const struct sk_buff *skb)
{
	return ((struct qdisc_skb_cb *)skb->cb)->pkt_len;
}

SEC("struct_ops/enqueue")
int BPF_PROG(enqueue, struct sk_buff *skb, struct Qdisc *sch, struct bpf_sk_buff_ptr *to_free)
{
	__u32 side = sch->dev_queue->dev->ifindex, size = size_of(skb);
	struct gate *g = bpf_map_lookup_elem(&gates, &side);
	struct host *h = the_host();
	struct frame *f;

	/* Only what `leaving` sent here is the machine's. */
	if (!g || !h || (skb->mark & ~NUMBER) != SENT_ASIDE)
		goto drop;
	if (sch->q.qlen >= sch->limit)
		goto count;
	f = bpf_obj_new_impl(bpf_core_type_id_local(struct frame), NULL);
	if (!f)
		goto count;
	/* Read after the frame came, so never less than what was written before the machine said it. */
	f->epoch = __sync_fetch_and_add(&h->epoch, 1);
	f->since = bpf_ktime_get_ns();
	f->size = size;
	skb = bpf_kptr_xchg(&f->skb, skb);
	if (skb)
		bpf_qdisc_skb_drop(skb, to_free);
	bpf_spin_lock(&g->lock);
	bpf_list_push_back_impl(&g->queue, &f->node, NULL, 0);
	bpf_spin_unlock(&g->lock);
	g->waiting++;
	sch->q.qlen++;
	sch->qstats.backlog += size;
	return QUEUED;
count:
	__sync_fetch_and_add(&g->dropped, 1);
drop:
	bpf_qdisc_skb_drop(skb, to_free);
	return DROPPED;
}

SEC("struct_ops/dequeue")
struct sk_buff *BPF_PROG(dequeue, struct Qdisc *sch)
{
	__u32 side = sch->dev_queue->dev->ifindex;
	struct gate *g = bpf_map_lookup_elem(&gates, &side);
	__u64 epoch = 0, since = 0, now, wait;
	struct sk_buff *skb = NULL;
	__u32 size = 0, abroad;
	struct bpf_list_node *n;
	struct frame *f;

	if (!g)
		return NULL;
	bpf_spin_lock(&g->lock);
	n = bpf_list_front(&g->queue);
	if (n) {
		epoch = frame_of(n)->epoch;
		since = frame_of(n)->since;
		size = frame_of(n)->size;
	}
	bpf_spin_unlock(&g->lock);
	WRITE_ONCE(g->since, since);
	if (!n)
		return NULL;
	now = bpf_ktime_get_ns();
	if (!settled(side, epoch)) {
		/* Look again soon at first, and less often the longer it takes: late by an eighth of the wait at most. */
		wait = (now - since) >> 3;
		wait = wait < SOONEST ? SOONEST : wait > LATEST ? LATEST : wait;
		bpf_qdisc_watchdog_schedule(sch, now + wait, 0);
		return NULL;
	}
	abroad = (g->given - READ_ONCE(g->back)) & NUMBER;
	if (abroad && abroad >= ABROAD / (1 + size / PART) && now - g->given_at < LOST) {
		bpf_qdisc_watchdog_schedule(sch, now + PAUSE, 0);
		return NULL;
	}
	bpf_spin_lock(&g->lock);
	n = bpf_list_pop_front(&g->queue);
	bpf_spin_unlock(&g->lock);
	if (!n)
		return NULL;
	f = frame_of(n);
	skb = bpf_kptr_xchg(&f->skb, skb);
	bpf_obj_drop_impl(f, NULL);
	if (!skb)
		return NULL;
	g->given = (skb->mark + 1) & NUMBER;
	g->given_at = now;
	g->waiting--;
	g->waited++;
	g->sum_ns += now - since;
	if (now - since > g->longest_ns)
		g->longest_ns = now - since;
	sch->q.qlen--;
	sch->qstats.backlog -= size_of(skb);
	bpf_qdisc_bstats_update(sch, skb);
	return skb;
}

SEC("struct_ops/init")
int BPF_PROG(init, struct Qdisc *sch, struct nlattr *arg, struct netlink_ext_ack *extack)
{
	sch->limit = ROOM;
	return 0;
}

SEC("struct_ops/reset")
void BPF_PROG(reset, struct Qdisc *sch)
{
	__u32 side = sch->dev_queue->dev->ifindex;
	struct gate *g = bpf_map_lookup_elem(&gates, &side);
	struct bpf_list_node *n;
	struct sk_buff *skb;
	struct frame *f;
	int i;

	if (!g)
		return;
	bpf_for(i, 0, ROOM) {
		skb = NULL;
		bpf_spin_lock(&g->lock);
		n = bpf_list_pop_front(&g->queue);
		bpf_spin_unlock(&g->lock);
		if (!n)
			break;
		f = frame_of(n);
		skb = bpf_kptr_xchg(&f->skb, skb);
		if (skb)
			bpf_kfree_skb(skb);
		bpf_obj_drop_impl(f, NULL);
	}
	g->waiting = 0;
	sch->q.qlen = 0;
	sch->qstats.backlog = 0;
	WRITE_ONCE(g->since, 0);
}

SEC("struct_ops/destroy")
void BPF_PROG(destroy, struct Qdisc *sch)
{
}

SEC(".struct_ops.link")
struct Qdisc_ops aftersync = {
	.enqueue = (void *)enqueue,
	.dequeue = (void *)dequeue,
	.init = (void *)init,
	.reset = (void *)reset,
	.destroy = (void *)destroy,
	.id = "aftersync",
};
