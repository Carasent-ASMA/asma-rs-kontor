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


def _starts():
    # No command lines, environment, owner filter or dependence on parentage.
    # A reparented or renamed process keeps its PID and birth time.
    before = _pids()
    now = int(time.time())
    with subprocess.Popen(["/bin/ps", "-A", "-o", "pid=,lstart="], env={"LC_ALL": "C", "TZ": "UTC"},
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
        try:
            stdout, stderr = child.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
    after = _pids()
    records = {}
    for row in stdout.splitlines():
        pid, stamp = row.strip().split(None, 1)
        pid = int(pid)
        if pid in records or pid <= 0:
            raise ValueError
        birth = datetime.strptime(stamp, "%a %b %d %H:%M:%S %Y")
        records[pid] = int(birth.replace(tzinfo=timezone.utc).timestamp())
    # The census must account for every process alive across the scan. The ps
    # child itself also supplies an independent UTC and freshness check.
    if (child.returncode or stderr or not {1, os.getpid()} <= before & after
            or not before & after <= records.keys() or not now - 1 <= records[child.pid] <= int(time.time())):
        raise ValueError
    return records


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
    births = _starts()
    now = int(time.time())
    if (not 0 < births[1] < start < end < now
            or any(b <= 0 or b > now or start <= b <= end for b in births.values())):
        raise ValueError
    # Stable on recheck. Retain no details of unrelated processes.
    return guidance._hash(["kontor.review.no-survivors.v1", trace, window, births[1]])
