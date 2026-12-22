#!/usr/bin/env python3
"""Plan a private Linux localhost server rehearsal without starting it."""
import argparse
import os
from pathlib import Path
import re
import sys

CONFIG = "sixm-server.toml"
RESOURCE_NAME = re.compile(r"[a-z0-9][a-z0-9_-]{0,31}", re.ASCII)


def config_text(slots, resource):
    return f"""# Private IPv4 localhost rehearsal only.
bind = "127.0.0.1"
port = 0
name = "SixM first host rehearsal"
max_players = {slots}
ambient = false
scoped_sync = false
record = ""
perf_every = 0
assets = false
lobby = "local"
directory = ""
health_port = 0
http_handlers = false
dashboard_port = 0
resources = "{'resources' if resource else ''}"
required_resource = "{resource or ''}"
server_cfg = "{'startup.cfg' if resource else ''}"
"""


def write_sample(destination, content):
    if not destination.is_absolute() or not destination.name or ".." in destination.parts:
        raise ValueError("choose a new absolute directory under an existing plain parent")
    parent = destination.parent
    if parent.resolve(strict=True) != parent:
        raise ValueError("choose a parent with no symbolic links or aliases in its path")
    dir_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    parent_fd = os.open(parent, dir_flags)
    try:
        os.mkdir(destination.name, mode=0o700, dir_fd=parent_fd)
        sample_fd = os.open(destination.name, dir_flags, dir_fd=parent_fd)
        try:
            os.fchmod(sample_fd, 0o700)
            fd = os.open(
                CONFIG, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                0o600, dir_fd=sample_fd,
            )
            with os.fdopen(fd, "w", encoding="ascii", newline="") as output:
                os.fchmod(output.fileno(), 0o600)
                output.write(content)
        finally:
            os.close(sample_fd)
    finally:
        os.close(parent_fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--slots", type=int, choices=(2, 4, 8, 16), default=2,
                        help="local capacity setting (default: 2; not a capacity test)")
    parser.add_argument("--required-resource", metavar="NAME",
                        help="one prepared resource; lowercase ASCII letters/digits, _ or -, up to 32 characters")
    parser.add_argument("--write-sample", metavar="NEW_DIR", type=Path,
                        help="create only a new private folder containing the sample")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this rehearsal planner supports Linux only")
    resource = args.required_resource
    if resource is not None and not RESOURCE_NAME.fullmatch(resource):
        parser.error("invalid resource identifier")
    sample = config_text(args.slots, resource)
    if args.write_sample is not None:
        try:
            write_sample(args.write_sample, sample)
        except FileExistsError:
            parser.exit(1, "sample refused: destination already exists; nothing overwritten\n")
        except (OSError, ValueError):
            parser.exit(1, "sample not completed: use a new absolute directory under a stable plain parent; "
                           "do not use any incomplete folder\n")
        print(f"Created private sample: {CONFIG}")
    else:
        print("Preview only. No files written.\n")
        print(sample, end="")
    print("\nWORKDIR is the directory containing the sample.")
    if resource:
        print(f"Prepare the trusted manifest and scripts in WORKDIR/resources/{resource}.")
        print(f"Create WORKDIR/startup.cfg yourself and add exactly: ensure {resource}")
    print(f"Run your trusted server binary with --check-config {CONFIG} from WORKDIR.")
    print(f"Run it separately with --check-host-layout {CONFIG} . from WORKDIR.")
    print("Those checks do not start the server or establish readiness.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
