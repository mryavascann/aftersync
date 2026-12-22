"""The other way to the same promise: a guest's flush returns once the pool has what was written before it.
flush-waits.py SRC changes virtax's storage server so, with its own `settled_to`; 0.1.18."""
import sys
p = sys.argv[1] + "/worker/storage/src/engine/disk.rs"; s = open(p, encoding="utf-8").read()
old = "    pub fn flush(&self) -> Result<(), DiskError> {\n        Ok(())\n    }\n"
new = """    pub fn flush(&self) -> Result<(), DiskError> {
        if let Some(live) = self.chain().live.as_ref() {
            let (_, end) = live.pushed_and_end();
            live.settled_to(end, Instant::now() + Duration::from_secs(60));
        }
        Ok(())
    }
"""
if s.count(old) != 1: raise SystemExit("this is not the flush that was looked for")
open(p, "w", encoding="utf-8", newline="\n").write(s.replace(old, new))
