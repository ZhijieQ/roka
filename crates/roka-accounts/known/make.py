"""Writes known.bin out of a list of passwords, one a line, the most used first: make.py <list> [how many].

known.bin holds the first four bytes of the SHA-256 of each, in order: of those a password may be at all (eight characters and more),
in small letters. The list it was made of last is that of the million most used in SecLists (xato-net-10-million-passwords-1000000.txt,
MIT)."""

import hashlib
import pathlib
import sys

most = int(sys.argv[2]) if len(sys.argv) > 2 else 100_000
kept: dict[str, None] = {}
for line in open(sys.argv[1], encoding="utf-8", errors="ignore"):
    password = line.rstrip("\r\n").lower()
    if len(password) >= 8:
        kept.setdefault(password)
    if len(kept) == most:
        break
prints = sorted({hashlib.sha256(password.encode()).digest()[:4] for password in kept})
pathlib.Path(__file__).with_name("known.bin").write_bytes(b"".join(prints))
print(f"{len(prints)} of {len(kept)} passwords")
