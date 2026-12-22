"""Tell the Host that a long managed run got further, so its time limit counts
from now (`PROGRESS` in crates/host/src/transport/material_processor.rs)."""

import sys
import time

_EVERY = 5
_last = 0.0


def beat():
    global _last
    if time.monotonic() - _last >= _EVERY:
        _last = time.monotonic()
        sys.stderr.write("devdesk-progress\n")
        sys.stderr.flush()
