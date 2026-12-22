#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Decode the changed-file CSV of the `changes` job into one path per line.

dorny/paths-filter's `list-files: csv` quotes a name that holds a comma or a
quote, so splitting on commas would cut such a name in two and lose the last
record's terminator. Reads stdin, prints each non-empty name on its own line.
Empty input prints nothing and exits 0. Malformed CSV (an unterminated quote)
exits 1, so a caller under `set -o pipefail` fails closed.
Accepted gap: a name holding a line break prints across lines.
"""
import csv
import sys


def main():
    data = sys.stdin.read()
    if not data.strip():
        return 0
    try:
        rows = list(csv.reader([data], strict=True))
    except csv.Error as exc:
        print("csv-paths: cannot decode the changed-file list: %s" % exc, file=sys.stderr)
        return 1
    for row in rows:
        for name in row:
            if name:
                print(name)
    return 0


if __name__ == "__main__":
    sys.exit(main())
