#!/usr/bin/env python3
"""Replay the four merged-fifo commits from claude-g onto port-optane.

Each step applies a recovered diff, then checks every touched file's git blob
hash against the post-image hash that git itself recorded in the diff's
`index a..b` line on claude-g. A match means the file is byte-identical to the
original commit. Nothing is committed unless every hash matches.

The sweeps commit (8989a39) was amended after its diff was captured, with a
comment fix (patch5.py); that is replayed too and checked against 3373fed,
which is 8989a39's merged_store.rs as recorded in the next commit's diff.
"""
import os
import re
import subprocess
import sys

D = os.path.expanduser("~/paper/port-optane/")
W = os.path.expanduser("~/paper/pc-port")


def git(*a):
    return subprocess.run(["git", *a], cwd=W, capture_output=True, text=True)


if git("rev-parse", "--abbrev-ref", "HEAD").stdout.strip() != "port-optane":
    sys.exit("pc-port is not on port-optane")
if git("rev-parse", "HEAD").stdout != git("rev-parse", "slow-tier-cxl-node2").stdout:
    sys.exit("port-optane already has commits beyond slow-tier-cxl-node2; refusing to replay twice")
git("checkout", "--", ".")
if git("status", "--porcelain").stdout.strip():
    sys.exit("pc-port is not clean: " + git("status", "--porcelain").stdout)


def post_images(diff):
    return [(m.group(1), m.group(2)) for m in re.finditer(
        r"^diff --git a/(\S+) b/\S+\n(?:new file mode \d+\n)?index [0-9a-f]+\.\.([0-9a-f]+)", diff, re.M)]


def check(pairs):
    ok = True
    for path, want in pairs:
        got = git("hash-object", path).stdout.strip()
        good = got.startswith(want)
        ok = ok and good
        print("   %-62s want %s got %s %s" % (path, want, got[:7], "OK" if good else "MISMATCH"))
    return ok


for name in ("1-fifo", "2-clock", "3-sweeps", "4-overhead"):
    print("==", name)
    r = git("apply", "--index", D + name + ".diff")
    if r.returncode:
        sys.exit("   APPLY FAILED\n" + r.stderr[:3000])
    if not check(post_images(open(D + name + ".diff").read())):
        sys.exit("   hash mismatch; nothing committed for " + name)
    if name == "3-sweeps":
        r = subprocess.run(["python3", D + "patch5.py"], capture_output=True, text=True)
        print("   patch5:", (r.stdout + r.stderr).strip())
        if r.returncode:
            sys.exit(1)
        git("add", "-A")
        if not check([("src/merged_store.rs", "3373fed")]):
            sys.exit("   amended sweeps commit does not reproduce 3373fed")
    r = git("commit", "-q", "-F", D + name + ".msg")
    if r.returncode:
        sys.exit(r.stderr)
    print("   committed:", git("log", "--oneline", "-1").stdout.strip())

print(git("log", "--oneline", "-6").stdout)
print("PORT_OK")
