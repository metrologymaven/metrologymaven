#!/usr/bin/env python3
"""Fake agent fixture for ECO.COMM.GROW AC-6/AC-7: fails if its message contains GROW_TEST_FAIL_ON."""

from __future__ import annotations

import os
import sys

if __name__ == "__main__":
    raise SystemExit(7 if os.environ["GROW_TEST_FAIL_ON"] in " ".join(sys.argv[1:]) else 0)
