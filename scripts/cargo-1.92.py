"""Build with Rust 1.92 using the locked crates.io adapter and one syntax backport.

Run from any directory with Python 3.9+ and rustup. Cargo 1.92 cannot read the
optional include tables in .cargo/config.toml, so invoke it from a temporary
directory. Cargo's paths override leaves Cargo.lock and the registry untouched.
"""
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def main():
    root = Path(__file__).resolve().parents[1]
    cargo = ["cargo", "+1.92.0"]
    args = ["--manifest-path", str(root / "Cargo.toml"), "--locked"]
    host = next(line.split()[1] for line in subprocess.check_output(
        ["rustc", "+1.92.0", "-vV"], text=True
    ).splitlines() if line.startswith("host:"))
    with tempfile.TemporaryDirectory() as temp:
        metadata = json.loads(subprocess.check_output(
            cargo + ["metadata", "--format-version", "1", "--filter-platform", host] + args,
            cwd=temp,
        ))
        package, = (p for p in metadata["packages"]
                    if p["name"] == "acp-adapter" and p["version"] == "0.23.0")
        local = Path(temp) / "acp-adapter"
        shutil.copytree(Path(package["manifest_path"]).parent, local)
        source = local / "src/claude/transcript.rs"
        text = source.read_text(encoding="utf8")
        before = '''            Some("user") if let Some(notification) = task_notification(&entry) => {
                collect(&mut history, claude.message(&notification));
            }
            Some("user") => {'''
        after = '''            Some("user") => {
                if let Some(notification) = task_notification(&entry) {
                    collect(&mut history, claude.message(&notification));
                    continue;
                }'''
        if text.count(before) != 1:
            raise RuntimeError("Unexpected acp-adapter transcript implementation")
        source.write_text(text.replace(before, after), encoding="utf8")
        command = sys.argv[1:] or ["check"]
        return subprocess.call(cargo + ["--config", "paths=" + json.dumps([local.as_posix()])]
                               + command + args, cwd=temp)


if __name__ == "__main__":
    sys.exit(main())
