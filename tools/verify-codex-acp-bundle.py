"""Read-only identity check; never launches or installs anything."""
import argparse
import hashlib
import hmac
import json
from pathlib import Path
import re
import stat

NAME = "@agentclientprotocol/codex-acp"
VERSION = "2.16.1"
PACKAGE = f"node_modules/{NAME}"
ENTRY = f"{PACKAGE}/dist/index.js"


def checked_stat(path):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
        raise ValueError("links and reparse points are not permitted")
    if stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
        return info
    if stat.S_ISDIR(info.st_mode):
        return info
    raise ValueError("only directories and single-link regular files are permitted")


def inspect(root):
    for component in reversed((root, *root.parents)):
        if not stat.S_ISDIR(checked_stat(component).st_mode):
            raise ValueError("bundle path must consist of directories")
    records = {}
    names = set()
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            name = path.relative_to(root).as_posix()
            folded = name.casefold()
            if folded in names or any(
                part.endswith((".", " ")) or re.search(r'[<>:"\\|?*\x00-\x1f]', part)
                for part in path.relative_to(root).parts
            ):
                raise ValueError("ambiguous Windows bundle path")
            names.add(folded)
            info = checked_stat(path)
            if stat.S_ISDIR(info.st_mode):
                pending.append(path)
                records[name] = None
            else:
                with path.open("rb") as file:
                    digest = hashlib.file_digest(file, "sha256").hexdigest()
                after = checked_stat(path)
                if (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns) != (
                    info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns
                ):
                    raise ValueError("bundle changed during inspection")
                records[name] = digest
    for path in ("node.exe", ENTRY, f"{PACKAGE}/package.json", "package-lock.json"):
        if not records.get(path):
            raise ValueError(f"missing required bundle file: {path}")
    def read_json(path):
        data = (root / path).read_bytes()
        if hashlib.sha256(data).hexdigest() != records[path]:
            raise ValueError("bundle changed during inspection")
        return json.loads(data)

    manifest = read_json(f"{PACKAGE}/package.json")
    declared_bin = manifest.get("bin")
    if isinstance(declared_bin, dict):
        declared_bin = declared_bin.get("codex-acp")
    if (manifest.get("name"), manifest.get("version"), declared_bin) != (
        NAME, VERSION, "dist/index.js"
    ):
        raise ValueError("unexpected Codex ACP package identity")
    lock = read_json("package-lock.json")
    if lock.get("packages", {}).get(PACKAGE, {}).get("version") != VERSION:
        raise ValueError("package lock does not pin the expected Codex ACP version")
    manifest_bytes = json.dumps(
        ["vela-codex-acp-bundle-v1", records], sort_keys=True, ensure_ascii=True,
        separators=(",", ":")
    ).encode("ascii")
    return {
        "bundleSha256": hashlib.sha256(manifest_bytes).hexdigest(),
        "nodeSha256": records["node.exe"],
        "entrySha256": records[ENTRY],
        "adapterVersionDeclared": VERSION,
        "liveValidation": "NOT RUN",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", required=True, type=Path)
    parser.add_argument("--expected-sha256", required=True)
    args = parser.parse_args()
    if not args.bundle.is_absolute():
        parser.error("bundle path must be absolute")
    if not re.fullmatch(r"[0-9a-fA-F]{64}", args.expected_sha256):
        parser.error("expected SHA-256 must be 64 hexadecimal digits")
    try:
        report = inspect(args.bundle)
        if not hmac.compare_digest(report["bundleSha256"], args.expected_sha256.lower()):
            raise ValueError("bundle SHA-256 does not match the independently trusted value")
    except (OSError, ValueError, AttributeError, TypeError) as error:
        parser.exit(1, f"Bundle refused: {error}\n")
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
