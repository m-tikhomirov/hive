#!/usr/bin/env python3
"""Run a private Comb with a few pages for browser tests.

Prints one JSON line once Comb serves and runs until stdin closes or a signal
arrives. Uses a release binary and no embedding model.
"""

import argparse
import json
import os
from pathlib import Path
import select
import socket
import sys
import uuid

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts"))

from release.acceptance import json_command, require, running, wait_for  # noqa: E402
from release.cancellation import check, pause  # noqa: E402
from release.progress import entry  # noqa: E402
from release.temporary import directory as private_directory  # noqa: E402

PAGES = {
    "components/payments": ("Payments", "component", "Nothing is known yet."),
    "components/orders": (
        "Orders",
        "component",
        "It sells. See [[gone]].\n\n## Relations\n\n- [[depends_on::components/payments]]",
    ),
    "review/merge": ("Merge two pages", "proposal", "See [[components/orders]]."),
}


# A person wrote this one, and an agent adds to it later.
HEADED = "---\ntitle: {}\ntype: {}\n---\n\n{}\n"
OWN = ("concepts/retries", HEADED.format("Retries", "concept", "We repeat what may have failed."))


class Curator:
    """An agent that writes through Hive's bridge; what a person writes needs no review."""

    def __init__(self, details):
        self.socket, self.credential = details["socket"], details["credential"]

    def __call__(self, operation, **fields):
        claim = {"kind": "agent", "id": "agent-1", "role": "curator"}
        request = {
            "protocol": 1,
            "credential": self.credential,
            "claim": {**claim, "execution": "execution-1", "turn": "turn-1"},
            "operation": {"op": operation, "request_id": str(uuid.uuid4()), "run": None, **fields},
        }
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(10)
            client.connect(self.socket)
            client.sendall(json.dumps(request).encode() + b"\n")
            reply = json.loads(client.makefile().readline())
        require(reply["status"] == "ok", f"Comb refused to {operation}")
        return reply["result"]


def fill(write):
    hashes = {}
    for slug, (title, kind, text) in PAGES.items():
        markdown = HEADED.format(title, kind, text)
        hashes[slug] = write("put", slug=slug, markdown=markdown, expected_hash=None)["hash"]
    slug = "components/payments"
    write(
        "append",
        slug=slug,
        text="The window is 12 hours.",
        source="retry.rs",
        summary="A charge is repeated for 12 hours. [evidence:new]",
        expected_hash=hashes[slug],
    )
    write("append", slug=OWN[0], text="Payments does it twice.", source="pay.rs")
    write("capture", text="The staging index is old.")


def serve(binary, work):
    root, listener, bridge = work / "orchard", work / "comb.sock", work / "bridge.json"
    env = dict(os.environ)
    json_command([str(binary), "init", str(root)], env=env)
    command = [str(binary), "--root", str(root), "--socket", str(listener)]
    with running(command + ["serve"], work / "serve.log", env) as server:
        wait_for(listener.exists, "Comb startup", server)
        create = ["credential", "create", "hive", "--bridge", "--out", str(bridge)]
        json_command(command + create, env=env)
        json_command(command + ["put", OWN[0]], env=env, body=OWN[1])
        fill(Curator(json.loads(bridge.read_text())))
        print(json.dumps({"command": command}), flush=True)
        while not select.select([sys.stdin], [], [], 0)[0] and not server.exited():
            check()
            pause(0.1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/comb")
    args = parser.parse_args()
    # Unix socket paths are short, so everything lives under /tmp.
    with private_directory(prefix="comb-web-", parent="/tmp") as work:
        serve(args.binary.resolve(strict=True), work)


if __name__ == "__main__":
    raise SystemExit(entry(main, name="daemon"))
