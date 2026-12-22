/* SPDX-License-Identifier: MIT OR GPL-2.0-only */
/* The few fields of the kernel's own types we read. The loader finds where each one is on the kernel it runs on. */
#pragma once
#include <linux/bpf.h>
#include <linux/types.h>
#include <stdbool.h>
#include <stddef.h>

#pragma clang attribute push(__attribute__((preserve_access_index)), apply_to = record)
struct super_block { __u32 s_dev; };
struct inode { unsigned long i_ino; struct super_block *i_sb; };
struct qstr { const unsigned char *name; };
struct dentry { struct dentry *d_parent; struct qstr d_name; struct inode *d_inode; };
struct path { struct dentry *dentry; };
struct file { struct path f_path; };

struct sk_buff { char cb[48]; __u32 mark; };
struct qdisc_skb_cb { struct { unsigned int pkt_len; }; };
struct net_device { int ifindex; };
struct netdev_queue { struct net_device *dev; };
struct qdisc_skb_head { __u32 qlen; };
struct gnet_stats_queue { __u32 backlog; };
struct Qdisc {
	__u32 limit;
	struct netdev_queue *dev_queue;
	struct qdisc_skb_head q;
	struct gnet_stats_queue qstats;
};
#pragma clang attribute pop

struct bpf_sk_buff_ptr { struct sk_buff *skb; };
struct nlattr;
struct netlink_ext_ack;

struct Qdisc_ops {
	char id[16];
	int (*enqueue)(struct sk_buff *skb, struct Qdisc *sch, struct sk_buff **to_free);
	struct sk_buff *(*dequeue)(struct Qdisc *sch);
	int (*init)(struct Qdisc *sch, struct nlattr *arg, struct netlink_ext_ack *extack);
	void (*reset)(struct Qdisc *sch);
	void (*destroy)(struct Qdisc *sch);
};
