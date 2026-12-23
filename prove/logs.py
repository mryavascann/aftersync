"""What the storage server's own files say, read past virtax and past aftersync, so that both sides are judged the same way."""
import os, struct

LAYERS = "/var/lib/virtax/storage/layers"
SAMPLE = 4096


def _read(path):
    try:
        with open(path, "rb") as f: return f.read()
    except FileNotFoundError: return b""


def _files(layer):
    try: names = os.listdir(layer)
    except FileNotFoundError: return []
    return sorted((int(name), os.path.join(layer, name)) for name in names if name.isdigit())


def _data_end(path):
    """Where the data in a file ends that was made full size at once."""
    end = at = 0
    with open(path, "rb") as f:
        while True:
            try: at = os.lseek(f.fileno(), at, os.SEEK_DATA)
            except OSError: return end
            end = at = os.lseek(f.fileno(), at, os.SEEK_HOLE)


def behind():
    """How many KiB of all logs the pool does not have yet: what this server's death would take with it."""
    left = 0
    for name in os.listdir(LAYERS):
        layer = os.path.join(LAYERS, name)
        record, mark = _read(f"{layer}/layer"), _read(f"{layer}/pushed")
        own = struct.unpack_from("<Q", record, 24)[0] if len(record) >= 32 else 0
        pushed = max(struct.unpack_from("<Q", mark, 16)[0] if len(mark) >= 24 else 0, own + 4096)
        end = 0
        for number, path in _files(layer):
            try: size = os.path.getsize(path); data = _data_end(path) if number * size >= own else 0
            except FileNotFoundError: continue     # it is in the pool, and taken away
            if data: end = max(end, number * size + data)
        left += max(0, end - pushed)
    return left // 1024


def records(layer, round_, most, only_first=False):
    """The numbers of the records of ordered.c that are in a layer's log. A record is one pair of numbers, again and again."""
    found = set()
    for _, path in _files(layer):
        try:
            with open(path, "rb") as f: end = _data_end(path); log = f.read(1 << 20 if only_first else end)
        except FileNotFoundError: continue
        for at in range(0, len(log) - 32, SAMPLE):
            a, b, again, too = struct.unpack_from("<4Q", log, at)
            if (a, b) == (again, too) and round_ in (a, b) and (n := b if a == round_ else a) < most:
                found.add(n)
                if only_first: return found
    return found
