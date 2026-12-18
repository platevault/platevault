#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Print the number of tests a nextest JUnit report says it ran.

nextest always writes the report, with `tests` on the root <testsuites> element,
even for an empty partition or a run that selected nothing (probed with
nextest 0.9.154: `tests="0"`). So a report that is missing, is not XML, or has no
valid `tests` count is absent evidence, never a zero: this exits 1 and prints
nothing on stdout. A count that was read, including 0, is printed.

Usage: rust-junit-count.py path/to/junit.xml
"""
import sys
import xml.etree.ElementTree as ET


def main():
    if len(sys.argv) != 2:
        print("usage: rust-junit-count.py <junit.xml>", file=sys.stderr)
        return 2
    path = sys.argv[1]
    try:
        root = ET.parse(path).getroot()
    except (OSError, ET.ParseError) as exc:
        print("::error::cannot read the nextest report %s: %s" % (path, exc), file=sys.stderr)
        return 1
    raw = root.get("tests") if root.tag == "testsuites" else None
    if raw is None or not raw.isascii() or not raw.isdigit():
        print("::error::%s has no valid tests count on its <testsuites> root (got %r)" % (path, raw),
              file=sys.stderr)
        return 1
    print(int(raw))
    return 0


if __name__ == "__main__":
    sys.exit(main())
