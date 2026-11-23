#!/usr/bin/env python
"""Run Mozilla's ErrorList.h emitter from a trusted driver.

Usage:
    error_list_driver.py <gecko>/xpcom/base <output>

The driver lives in this repository, so a checkout-local `sitecustomize.py`
next to ErrorList.py is not on sys.path during interpreter startup. The
checkout directory is inserted only after startup, immediately before the
explicit ErrorList import.
"""

import os
import sys


def main(argv):
    if len(argv) != 2:
        sys.stderr.write("usage: error_list_driver.py <xpcom/base> <output>\n")
        return 2
    base = os.path.abspath(argv[0])
    output = os.path.abspath(argv[1])
    sys.path.insert(0, base)
    import ErrorList

    with open(output, "w", encoding="utf-8", newline="\n") as handle:
        ErrorList.error_list_h(handle)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
