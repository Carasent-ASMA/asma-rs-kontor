"""Local proof for retirement of a closed review, never for a verdict."""

import ctypes
from datetime import datetime, timezone
import os
import subprocess
import sys
import time

from . import guidance


def _pids():
    # Bound the process inventory independently of ps. Darwin returns a count,
    # not a byte size. A full buffer might have omitted a surviving process.
    ids = (ctypes.c_int * 65536)()
    count = ctypes.CDLL("/usr/lib/libproc.dylib").proc_listallpids(ids, ctypes.sizeof(ids))
    if not 1 < count < len(ids) or len(set(ids[:count])) != count or min(ids[:count]) < 0:
        raise ValueError
    return set(ids[:count]) - {0}  # kernel_task


def _services():
    # Reparenting to PID 1 does not make an orphan a launchd job. Keep only
    # numeric PIDs from the service manager, never service names or arguments.
    result = subprocess.run(["/bin/launchctl", "list"], env={"LC_ALL": "C"}, capture_output=True,
                            check=True, text=True, timeout=5)
    lines = result.stdout.splitlines()
    if result.stderr or not lines or lines[0].split() != ["PID", "Status", "Label"]:
        raise ValueError
    pids = set()
    for row in lines[1:]:
        pid, _, _ = row.split(None, 2)
        if pid != "-":
            pids.add(int(pid))
    return pids


def _starts():
    # Retry only concurrent births missing from this snapshot. Never accept
    # a partial list as evidence. Validate the entire final snapshot.
    for _ in range(3):
        result = _inventory()
        if result is not None:
            return result
    raise ValueError


def _inventory():
    # Inventory the entire host, without command lines or environment.
    uid = os.getuid()
    if not uid or uid != os.geteuid():
        raise ValueError
    services = _services()
    before = _pids()
    now = int(time.time())
    args = ["/bin/ps", "-A", "-o", "pid=,ppid=,pgid=,ruid=,uid=,lstart="]
    with subprocess.Popen(args, env={"LC_ALL": "C", "TZ": "UTC"},
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
        try:
            stdout, stderr = child.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
    after = _pids()
    parents, records, other_jobs = {}, {}, set()
    for row in stdout.splitlines():
        pid, parent, group, real, effective, stamp = row.strip().split(None, 5)
        pid = int(pid)
        if pid in records or pid <= 0:
            raise ValueError
        parents[pid] = int(parent)
        # A plain unprivileged filter cannot change its real UID to
        # another account. Only independent group leaders parented by
        # launchd qualify here. The birth-window check still covers all UIDs.
        users = {int(real), int(effective)}
        if min(users) < 0:
            raise ValueError
        if parents[pid] == 1 and int(group) == pid and uid not in users:
            other_jobs.add(pid)
        birth = datetime.strptime(stamp, "%a %b %d %H:%M:%S %Y")
        records[pid] = int(birth.replace(tzinfo=timezone.utc).timestamp())
    # The census must account for every process alive across the scan. The ps
    # child itself also supplies an independent UTC and freshness check.
    if (child.returncode or stderr or not {1, os.getpid()} <= before & after
            or not before & after <= records.keys() or not now - 1 <= records[child.pid] <= int(time.time())):
        raise ValueError
    if not after <= records.keys():
        return None
    return records, parents, (services & _services()) | other_jobs


def _lineage(births, parents, services, start):
    # A helper could fork after the terminal reply and exit. Account for
    # every later process by tracing its live ancestry to a pre-review
    # process or an independently established service or other-account root.
    known = {pid for pid, birth in births.items() if birth < start}
    for pid in births:
        chain = set()
        while pid not in known:
            if pid in chain:
                raise ValueError
            chain.add(pid)
            parent = parents[pid]
            if parent == 1 and pid not in services:
                raise ValueError
            if parent not in births or births[parent] > births[pid]:
                raise ValueError
            pid = parent
        known.update(chain)


def retired(window, trace):
    """No surviving process born anywhere on this host during the original turn.

    Only for direct, non-spawning input filters recognized in reply. An
    unrelated surviving process also holds retirement. Never signal a PID.
    """
    if (sys.platform != "darwin" or not isinstance(window, list) or len(window) != 2
            or not all(type(x) is int for x in window) or not 0 < window[0] < window[1]):
        raise ValueError
    # Include both edge seconds and a margin for timestamp quantization.
    start, end = window[0] // 1000 - 2, window[1] // 1000 + 2
    births, parents, services = _starts()
    now = int(time.time())
    if (not 0 < births[1] < start < end < now
            or any(b <= 0 or b > now or start <= b <= end for b in births.values())):
        raise ValueError
    _lineage(births, parents, services, start)
    # Stable on recheck. Retain no details of unrelated processes.
    return guidance._hash(["kontor.review.no-survivors.v2", trace, window, births[1]])
