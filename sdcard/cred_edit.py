#!/usr/bin/env python3
"""
cred_edit.py — Edit CRED.TXT on a USB interposer SD card.

Reads and writes the plaintext IPCRED credential format understood by
the interposer firmware. Run with --help for usage.

NOTE: This script works with the current plaintext credential format.
When encrypted credentials are implemented this script will be replaced.

Usage:
    python3 cred_edit.py list
    python3 cred_edit.py add  NAME [--label L] [--username U] [--password P]
    python3 cred_edit.py edit NAME [--label L] [--username U] [--password P]
    python3 cred_edit.py remove NAME
    python3 cred_edit.py show NAME

The default credential file is CRED.TXT in the same directory as this script.
Use --file to specify a different path.
"""

import argparse
import os
import sys

MAX_ENTRIES = 16
MAX_FILE_BYTES = 4096
MAGIC = "IPCRED"
FIELDS = ("label", "username", "password")


# ── Parser ─────────────────────────────────────────────────────────────────────

def parse_cred_file(text):
    """Parse IPCRED text into an ordered list of dicts.

    Each dict has keys: 'name', and optionally 'label', 'username', 'password'.
    Order is preserved (insertion order).
    """
    lines = text.splitlines()
    if not lines or lines[0].strip() != MAGIC:
        raise ValueError(f"File does not start with '{MAGIC}'")

    entries = []
    current = None

    for line in lines[1:]:
        line = line.strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            if current is not None:
                entries.append(current)
            current = {"name": line[1:-1]}
            continue
        if current is None:
            continue
        for field in FIELDS:
            prefix = field + "="
            if line.startswith(prefix):
                val = line[len(prefix):]
                # Strip optional surrounding quotes
                if len(val) >= 2 and val[0] == '"' and val[-1] == '"':
                    val = val[1:-1]
                current[field] = val
                break

    if current is not None:
        entries.append(current)

    return entries


def render_cred_file(entries):
    """Render an ordered list of entry dicts back to IPCRED text."""
    lines = [MAGIC, ""]
    for entry in entries:
        lines.append(f"[{entry['name']}]")
        for field in FIELDS:
            if field in entry:
                val = entry[field]
                # Quote values that contain '=' or leading/trailing whitespace
                if "=" in val or val != val.strip():
                    val = f'"{val}"'
                lines.append(f"{field}={val}")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


# ── File I/O ───────────────────────────────────────────────────────────────────

def load(path):
    if not os.path.exists(path):
        return []
    with open(path, "r", encoding="utf-8") as f:
        text = f.read()
    return parse_cred_file(text)


def save(path, entries):
    text = render_cred_file(entries)
    encoded = text.encode("utf-8")
    if len(encoded) > MAX_FILE_BYTES:
        raise ValueError(
            f"File would be {len(encoded)} bytes — exceeds firmware limit of {MAX_FILE_BYTES}"
        )
    if len(entries) > MAX_ENTRIES:
        raise ValueError(
            f"{len(entries)} entries — exceeds firmware limit of {MAX_ENTRIES}"
        )
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def find_entry(entries, name):
    for i, e in enumerate(entries):
        if e["name"].lower() == name.lower():
            return i
    return None


# ── Commands ───────────────────────────────────────────────────────────────────

def cmd_list(entries):
    if not entries:
        print("No credentials.")
        return
    for i, e in enumerate(entries):
        parts = [e["name"]]
        if "username" in e:
            parts.append(f"username={e['username']}")
        if "label" in e:
            parts.append(f"label={e['label']}")
        print(f"  {i+1:2}. {' | '.join(parts)}")


def cmd_show(entries, name):
    i = find_entry(entries, name)
    if i is None:
        print(f"Entry not found: {name}", file=sys.stderr)
        sys.exit(1)
    e = entries[i]
    print(f"[{e['name']}]")
    for field in FIELDS:
        if field in e:
            print(f"  {field} = {e[field]}")


def cmd_add(entries, name, label, username, password):
    if find_entry(entries, name) is not None:
        print(f"Entry already exists: {name}", file=sys.stderr)
        print("Use 'edit' to modify an existing entry.", file=sys.stderr)
        sys.exit(1)
    entry = {"name": name}
    if label    is not None: entry["label"]    = label
    if username is not None: entry["username"] = username
    if password is not None: entry["password"] = password
    entries.append(entry)
    return entries


def cmd_edit(entries, name, label, username, password):
    i = find_entry(entries, name)
    if i is None:
        print(f"Entry not found: {name}", file=sys.stderr)
        sys.exit(1)
    if label    is not None: entries[i]["label"]    = label
    if username is not None: entries[i]["username"] = username
    if password is not None: entries[i]["password"] = password
    return entries


def cmd_remove(entries, name):
    i = find_entry(entries, name)
    if i is None:
        print(f"Entry not found: {name}", file=sys.stderr)
        sys.exit(1)
    removed = entries.pop(i)
    print(f"Removed: {removed['name']}")
    return entries


# ── Main ───────────────────────────────────────────────────────────────────────

def main():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    default_cred = os.path.join(script_dir, "CRED.TXT")

    parser = argparse.ArgumentParser(
        description="Edit CRED.TXT on a USB interposer SD card."
    )
    parser.add_argument(
        "--file", default=default_cred, metavar="PATH",
        help=f"Path to credential file (default: {default_cred})"
    )
    sub = parser.add_subparsers(dest="command", required=True)

    sub.add_parser("list", help="List all credential entries")

    p_show = sub.add_parser("show", help="Show all fields for one entry")
    p_show.add_argument("name", help="Entry name (case-insensitive)")

    p_add = sub.add_parser("add", help="Add a new entry")
    p_add.add_argument("name", help="Entry name (shown on device display)")
    p_add.add_argument("--label",    metavar="TEXT")
    p_add.add_argument("--username", metavar="TEXT")
    p_add.add_argument("--password", metavar="TEXT")

    p_edit = sub.add_parser("edit", help="Update fields on an existing entry")
    p_edit.add_argument("name", help="Entry name (case-insensitive)")
    p_edit.add_argument("--label",    metavar="TEXT")
    p_edit.add_argument("--username", metavar="TEXT")
    p_edit.add_argument("--password", metavar="TEXT")

    p_rm = sub.add_parser("remove", help="Remove an entry")
    p_rm.add_argument("name", help="Entry name (case-insensitive)")

    args = parser.parse_args()

    try:
        entries = load(args.file)
    except ValueError as e:
        print(f"Error reading {args.file}: {e}", file=sys.stderr)
        sys.exit(1)

    modified = False

    if args.command == "list":
        cmd_list(entries)
    elif args.command == "show":
        cmd_show(entries, args.name)
    elif args.command == "add":
        entries = cmd_add(entries, args.name,
                          args.label, args.username, args.password)
        modified = True
    elif args.command == "edit":
        entries = cmd_edit(entries, args.name,
                           args.label, args.username, args.password)
        modified = True
    elif args.command == "remove":
        entries = cmd_remove(entries, args.name)
        modified = True

    if modified:
        try:
            save(args.file, entries)
            print(f"Saved {args.file} ({len(entries)} entries)")
        except ValueError as e:
            print(f"Error: {e}", file=sys.stderr)
            sys.exit(1)


if __name__ == "__main__":
    main()
