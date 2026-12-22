#!/usr/bin/env python3
"""Assemble or check a private Linux server-and-bot staging directory, offline."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import stat
import sys

BIN_LIMIT = 128 * 1024 * 1024
SMALL_LIMIT = 1024 * 1024
TOTAL_LIMIT = 2 * BIN_LIMIT + 6 * SMALL_LIMIT
FILES = {
    "sixm-server": (0o700, BIN_LIMIT),
    "revived-bot": (0o700, BIN_LIMIT),
    "loopback.toml": (0o600, SMALL_LIMIT),
    "HEADLESS-STAGING.md": (0o600, SMALL_LIMIT),
    "LICENSE": (0o600, SMALL_LIMIT),
    "LEGAL.md": (0o600, SMALL_LIMIT),
    "SOURCE.txt": (0o600, SMALL_LIMIT),
}
MANIFEST = "SHA256SUMS"
CHUNK = 128 * 1024


class Invalid(ValueError):
    pass


def exact_hex(value, length):
    if re.fullmatch(rf"[0-9a-f]{{{length}}}", value) is None:
        raise argparse.ArgumentTypeError(f"expected {length} lowercase hex characters")
    return value


def plain(path):
    path = Path(os.path.abspath(path))
    if path.resolve(strict=False) != path:
        raise Invalid("symlink paths are not supported")
    return path


def require_file(info, limit):
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or not 0 < info.st_size <= limit:
        raise Invalid("expected a bounded single-link regular file")


def read_file(path, limit, *, mode=None, sink=None, collect=False):
    path = plain(path)
    before = path.lstat()
    require_file(before, limit)
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as src:
        info = os.fstat(src.fileno())
        require_file(info, limit)
        if not os.path.samestat(before, info):
            raise Invalid("input changed before opening")
        if mode is not None and (info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != mode):
            raise Invalid(f"{path.name}: wrong owner or mode")
        size = 0
        result = bytearray()
        digest = hashlib.sha256()
        while data := src.read(min(CHUNK, limit + 1 - size)):
            size += len(data)
            if size > limit:
                raise Invalid(f"{path.name}: file exceeds limit")
            if collect:
                result.extend(data)
            if sink is not None:
                sink.write(data)
            digest.update(data)
        if size != info.st_size:
            raise Invalid(f"{path.name}: size changed during read")
        return digest.hexdigest(), size, bytes(result)


def output_file(path, mode, created):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    created.append(path)
    file = os.fdopen(fd, "wb")
    try:
        os.fchmod(fd, mode)
        return file
    except BaseException:
        file.close()
        raise


def manifest(entries):
    return "".join(f"{entries[name]}  {name}\n" for name in sorted(FILES)).encode("ascii")


def check(root, expected):
    root = plain(root)
    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
        raise Invalid("expected a private directory owned by the current user (0700)")
    remaining = set(FILES) | {MANIFEST}
    with os.scandir(root) as listing:
        for entry in listing:
            if entry.name not in remaining:
                raise Invalid("unexpected staging entry")
            remaining.remove(entry.name)
    if remaining:
        raise Invalid("missing staging entry")
    entries = {}
    total = 0
    for name, (mode, limit) in FILES.items():
        entries[name], size, _ = read_file(root / name, limit, mode=mode)
        total += size
    actual, size, recorded = read_file(root / MANIFEST, SMALL_LIMIT, mode=0o600, collect=True)
    if total + size > TOTAL_LIMIT or recorded != manifest(entries):
        raise Invalid("staging manifest mismatch")
    if expected is not None and actual != expected:
        raise Invalid("known manifest SHA-256 mismatch")
    return actual


def stage(args):
    root = plain(args.directory)
    if args.server_sha256 == args.bot_sha256:
        raise Invalid("server and bot must be distinct artifacts")
    source = Path(__file__).resolve().parents[2]
    if read_file(source / "Cargo.lock", SMALL_LIMIT)[0] != args.lock_sha256:
        raise Invalid("Cargo.lock SHA-256 mismatch")
    inputs = {
        "sixm-server": (args.server, args.server_sha256),
        "revived-bot": (args.bot, args.bot_sha256),
        "loopback.toml": (source / "tools/sixm/headless-loopback.toml", None),
        "HEADLESS-STAGING.md": (source / "tools/sixm/HEADLESS-STAGING.md", None),
        "LICENSE": (source / "LICENSE", None),
        "LEGAL.md": (source / "LEGAL.md", None),
    }
    provenance = (
        "Source repository: https://github.com/smacket-dev/SixM\n"
        f"Source commit (operator supplied): {args.source_commit}\n"
        f"Cargo.lock SHA-256 (measured from staging checkout): {args.lock_sha256}\n"
        "Private Linux headless staging only; provenance is recorded, not authenticated.\n"
    ).encode("ascii")
    created = []
    root.mkdir(mode=0o700, parents=False, exist_ok=False)
    try:
        root.chmod(0o700)
        entries = {}
        total = len(provenance)
        for name, (path, expected) in inputs.items():
            mode, limit = FILES[name]
            with output_file(root / name, mode, created) as dst:
                entries[name], size, _ = read_file(path, limit, sink=dst)
            total += size
            if expected is not None and entries[name] != expected:
                raise Invalid(f"{name}: supplied SHA-256 mismatch")
        with output_file(root / "SOURCE.txt", 0o600, created) as dst:
            dst.write(provenance)
        entries["SOURCE.txt"] = hashlib.sha256(provenance).hexdigest()
        payload = manifest(entries)
        if total + len(payload) > TOTAL_LIMIT:
            raise Invalid("staging total exceeds limit")
        with output_file(root / MANIFEST, 0o600, created) as dst:
            dst.write(payload)
        return check(root, hashlib.sha256(payload).hexdigest())
    except BaseException:
        # Only unlink our exclusive files. Never traverse or remove other entries.
        for path in reversed(created):
            path.unlink()
        root.rmdir()
        raise


def restore(args):
    source = plain(args.source)
    root = plain(args.directory)
    if root == source or source in root.parents:
        raise Invalid("restore destination must be outside the source kit")
    expected = args.manifest_sha256
    check(source, expected)
    actual, size, recorded = read_file(source / MANIFEST, SMALL_LIMIT, mode=0o600, collect=True)
    if actual != expected:
        raise Invalid("known manifest SHA-256 mismatch")

    created = []
    root.mkdir(mode=0o700, parents=False, exist_ok=False)
    try:
        root.chmod(0o700)
        entries = {}
        total = size
        for name, (mode, limit) in FILES.items():
            with output_file(root / name, mode, created) as dst:
                entries[name], copied, _ = read_file(source / name, limit, mode=mode, sink=dst)
            total += copied
        if total > TOTAL_LIMIT or manifest(entries) != recorded:
            raise Invalid("staging manifest mismatch")
        with output_file(root / MANIFEST, 0o600, created) as dst:
            dst.write(recorded)
        return check(root, expected)
    except BaseException:
        # As for stage, only remove files exclusively created by this operation.
        for path in reversed(created):
            path.unlink()
        root.rmdir()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    create = sub.add_parser("stage")
    create.add_argument("directory", type=Path)
    create.add_argument("--server", type=Path, required=True)
    create.add_argument("--bot", type=Path, required=True)
    for name in ("server", "bot", "lock"):
        create.add_argument(f"--{name}-sha256", type=lambda v: exact_hex(v, 64), required=True)
    create.add_argument("--source-commit", type=lambda v: exact_hex(v, 40), required=True)
    verify = sub.add_parser("check")
    verify.add_argument("directory", type=Path)
    verify.add_argument("--manifest-sha256", type=lambda v: exact_hex(v, 64))
    recover = sub.add_parser("restore")
    recover.add_argument("source", type=Path)
    recover.add_argument("directory", type=Path)
    recover.add_argument("--manifest-sha256", type=lambda v: exact_hex(v, 64), required=True)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this staging tool supports Linux only")
    try:
        if args.action == "stage":
            digest = stage(args)
        elif args.action == "restore":
            digest = restore(args)
        else:
            digest = check(args.directory, args.manifest_sha256)
    except (Invalid, OSError, RuntimeError) as exc:
        problem = str(exc) if isinstance(exc, Invalid) else "path or filesystem operation failed"
        print(f"{args.action} refused: {problem}", file=sys.stderr)
        return 2
    print(f"{args.action} ok; manifest SHA-256 {digest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
