#!/usr/bin/env python3
"""SQLite's latest release, as sqlite.org's download page tells scripts
(its "Download product data" comment): the amalgamation's
`VERSION URL SHA3` on one line, and the test sources' `tests URL SHA3` on
the next. The factory compares the first with a repository's oxlift.toml."""
import re
import sys
import urllib.request

PAGE = "https://sqlite.org/download.html"
req = urllib.request.Request(PAGE, headers={"User-Agent": "oxlift-factory"})
text = urllib.request.urlopen(req, timeout=60).read().decode("utf-8", "replace")
rows = re.findall(r"^PRODUCT,([\d.]+),(\S+),\d+,([0-9a-f]{64})$", text, re.M)
amalg = [r for r in rows if "/sqlite-amalgamation-" in r[1]]
src = [r for r in rows if "/sqlite-src-" in r[1]]
if not amalg or not src:
    sys.exit("latest.py: sqlite.org's download page names no amalgamation")
v, url, sha = amalg[0]
print(v, "https://sqlite.org/" + url, sha)
print("tests", "https://sqlite.org/" + src[0][1], src[0][2])
