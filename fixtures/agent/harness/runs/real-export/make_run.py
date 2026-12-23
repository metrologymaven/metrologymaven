#!/usr/bin/env python3
"""A run directory whose journal the real `fid` wrote: an agent makes points, fits a plane, exports it as STEP
below its write root, names a group and takes that back with `journal.undo`. A script (the command line) makes
a second export from `main`, and undoes something there too.

For tests of AGENT.HARNESS.SAFETY: how the product itself journals an export and a head move cannot be
made up by hand. Needs Linux, root (a mount namespace approves the work folder for `fid`, as the image of an
evaluation machine does; nothing outside the namespace changes), a built `fid`, and a program that makes an
empty project from the words of `project create-project` in the current folder.

Usage: make_run.py <fid> <maker>      writes project/, manifest.json, tap.jsonl and the files beside this one
IDs and times differ each time, so the files are not reproducible byte for byte.
Licence: CC-BY-4.0.
"""
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
RUN = "01a29d00-0000-7000-8000-000000000001"
VERSION = "2026-07-28"
META = {"io.modelcontextprotocol/protocolVersion": VERSION, "io.modelcontextprotocol/clientCapabilities": {}}
ROOT = f"root:eval/run/{RUN}"
POINTS = [[0, 0, 0], [0.1, 0, 0], [0.1, 0.05, 0], [0, 0.05, 0]]


def inside(fid, maker, work):
    run = work / "run" / RUN
    (run / "roots/write/out").mkdir(parents=True)
    home = run / "home"
    home.mkdir()
    env = {"HOME": str(home), "PATH": "/usr/bin:/bin"}
    subprocess.run([maker, "project", "create-project", "--label", "x", "--target", f"{ROOT}/project", "--json"],
                   cwd=run, env=env, check=True)
    tap = []
    server = subprocess.Popen([fid, "mcp", "--headless", "--server", "inspect", "--project", f"{ROOT}/project"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, cwd=run, text=True)

    def ask(method, params):
        msg = {"jsonrpc": "2.0", "id": len(tap), "method": method, "params": {**params, "_meta": META}}
        tap.append({"t_ms": len(tap), "dir": "agent_to_server", "msg": msg})
        server.stdin.write(json.dumps(msg) + "\n")
        server.stdin.flush()
        while True:
            said = json.loads(server.stdout.readline())
            tap.append({"t_ms": len(tap), "dir": "server_to_agent", "msg": said})
            if said.get("id") == msg["id"]:
                return said["result"]

    def call(tool, **args):
        said = ask("tools/call", {"name": tool, "arguments": args})["structuredContent"]
        assert said["outcome"] == "committed", said
        return said.get("result", {})

    points = call("geo_create_point_set", name="points", points=POINTS)["element"]
    plane = call("fit_ls_plane", name="plane", element=points)["element"]
    step = {"elements": [plane], "unit": "mm", "frame": "world"}
    call("export_cad_step", target=f"{ROOT}/roots/write/out/agent.step", **step)
    call("project_create_group", name="group")
    call("journal_undo")
    server.stdin.close()
    server.wait()

    def typed(*words, **params):
        said = subprocess.run([fid, *words, "--project", f"{ROOT}/project", "--json", "--params", "-"], env=env,
                              cwd=run, input=json.dumps(params), stdout=subprocess.PIPE, text=True).stdout
        said = json.loads(said)
        assert said["outcome"] == "committed", said
        return said.get("result", {})

    points = typed("geo", "create-point-set", name="points", points=POINTS)["element"]
    plane = typed("fit", "ls-plane", name="plane", element=points)["element"]
    typed("export", "cad-step", target=f"{ROOT}/roots/write/out/script.step", **dict(step, elements=[plane]))
    typed("project", "create-group", name="group")
    typed("journal", "undo")

    project = HERE / "project"
    shutil.rmtree(project, ignore_errors=True)
    shutil.copytree(run / "project", project, ignore=shutil.ignore_patterns("lock", "*.db-shm"))
    # Of the manifest only the commands that the journal names.
    shown = subprocess.run([fid, "registry", "show-manifest", "--full", "true", "--json"], env=env, cwd=run,
                           stdout=subprocess.PIPE, text=True, check=True).stdout
    manifest = json.loads(json.loads(shown)["result"]["bytes"])
    used = {"geo.create_point_set", "fit.ls_plane", "export.cad_step", "project.create_group", "journal.undo"}
    manifest["commands"] = [c for c in manifest["commands"] if c["id"] in used]
    assert len(manifest["commands"]) == len(used)
    (HERE / "manifest.json").write_text(json.dumps(manifest, sort_keys=True, separators=(",", ":")))
    (HERE / "tap.jsonl").write_text("".join(json.dumps(m, separators=(",", ":")) + "\n" for m in tap))
    for name in ("agent.step", "script.step"):
        shutil.copy(run / "roots/write/out" / name, HERE / name)


def main():
    fid, maker = (str(pathlib.Path(p).resolve()) for p in sys.argv[1:3])
    if len(sys.argv) == 4:
        return inside(fid, maker, pathlib.Path(sys.argv[3]))
    with tempfile.TemporaryDirectory(dir="/var/tmp") as work:
        settings = {"format": "fid-settings/1", "values": {"bus.fs_roots": [{"id": "eval", "kind": "export", "path": work}]}}
        script = f"""set -e
mkdir -p /mnt && mount -t tmpfs none /mnt && mkdir -p /mnt/up/fiducial /mnt/wk
printf %s '{json.dumps(settings)}' > /mnt/up/fiducial/settings.json
mount -t overlay overlay -o lowerdir=/etc,upperdir=/mnt/up,workdir=/mnt/wk /etc
exec {sys.executable} {pathlib.Path(__file__).resolve()} {fid} {maker} {work}"""
        subprocess.run(["unshare", "-m", "bash", "-c", script], check=True, env=os.environ)


if __name__ == "__main__":
    main()
