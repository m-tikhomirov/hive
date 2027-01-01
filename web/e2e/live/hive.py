#!/usr/bin/env python3
"""Run a private Hive daemon with a deterministic agent provider for browser tests.

Prints one JSON line once Hive is ready and runs until stdin closes or a signal
arrives. Uses release binaries and never a real provider account or model.
"""

import argparse
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts"))

from release.acceptance import Cli, mock_login, ready, require, running, wait_for  # noqa: E402
from release.cancellation import check, pause  # noqa: E402
from release.files import atomic_copy, atomic_write_text, create_directory  # noqa: E402
from release.mock_provider import copy_codex_modules  # noqa: E402
from release.progress import entry  # noqa: E402
from release.temporary import directory as private_directory  # noqa: E402

ROLES = {
    "lead": {"sandbox": "workspace-write", "instructions": "Split work between others."},
    "implementor": {"sandbox": "workspace-write", "instructions": "Write and test changes."},
    "reviewer": {"sandbox": "read-only", "instructions": "Read and report findings."},
}


def provider(work):
    """The checked-in Codex protocol mock, made executable beside its modules."""
    path = work / "codex"
    version = 'if "--version" in sys.argv:\n    print("codex-cli 0.161.0"); sys.exit(0)\n'
    source = (ROOT / "tests/fixtures/runtime_provider.py").read_text()
    atomic_write_text(path, f"#!{sys.executable}\nimport sys\n{version}{source}", mode=0o700)
    for name in ("codex-schema.json", "mock_common.py"):
        atomic_copy(ROOT / "tests/fixtures" / name, work / name, mode=0o600)
    atomic_copy(ROOT / "scripts/release/files.py", work / "mock_files.py", mode=0o600)
    copy_codex_modules(ROOT, work)
    return path


def configuration(work):
    roles = {}
    for name, role in ROLES.items():
        instructions = work / f"{name}.md"
        atomic_write_text(instructions, role["instructions"])
        roles[name] = {
            "auth": "pool",
            "model": "gpt-5.6-terra",
            "effort": "medium",
            "instructions": str(instructions),
            "lifetime": "independent",
            "sandbox": role["sandbox"],
        }
    config = {
        "auth_profiles": {"mock": {"provider": "codex", "method": "subscription"}},
        "auth_groups": {"pool": {"mode": "ordered", "members": ["mock"]}},
        "roles": roles,
    }
    path = work / "config.json"
    atomic_write_text(path, json.dumps(config))
    return path


def stream_answers(state):
    """Ask the mock provider to stream commands, reasoning and text as it replies."""
    homes = [path for path in state.rglob("provider") if path.is_dir()]
    require(homes, "The mock login has no provider home")
    scenario = json.dumps({"live_deltas": True, "delta_delay": 0.01, "delta_chars": 4})
    for home in homes:
        atomic_write_text(home / "runtime-scenario.json", scenario)


def input_closed():
    import select

    readable, _, _ = select.select([sys.stdin], [], [], 0)
    return bool(readable) and not sys.stdin.read(1)


def serve(binary, work):
    project = work / "project"
    create_directory(project)
    config, state = configuration(work), work / "state"
    command = [str(binary), "--config", str(config), "--state-dir", str(state)]
    command += ["--codex-bin", str(provider(work))]
    env = dict(os.environ)
    mock_login(command, env=env)
    stream_answers(state)
    call = Cli([str(binary), "--state-dir", str(state)], timeout=10)
    with running(command + ["daemon", "run"], work / "daemon.log", env) as daemon:
        wait_for(lambda: ready(call, "agents"), "Hive daemon startup", daemon)
        details = {
            "binary": str(binary),
            "state": str(state),
            "project": str(project),
        }
        print(json.dumps(details), flush=True)
        # A test may also stop the daemon to see what the page makes of it.
        while not input_closed() and not daemon.exited():
            check()
            pause(0.1)
        if not daemon.exited():
            call("daemon", "stop")
        require(daemon.wait(timeout=20) == 0, "The Hive daemon did not stop cleanly")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/hivectl")
    args = parser.parse_args()
    # Unix socket paths are short, so the state lives under /tmp.
    with private_directory(prefix="hive-web-", parent="/tmp") as work:
        serve(args.binary.resolve(strict=True), work)


if __name__ == "__main__":
    raise SystemExit(entry(main, name="daemon"))
