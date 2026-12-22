#!/usr/bin/env python3
"""Exercise the native runner, extension fixtures and exact runtime used for packaging."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading

import runtime
from package import TARGETS


def test_environment(home, node):
    """Use a disposable home and pass through only toolchain/OS variables."""
    allowed = {
        "PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC",
        "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMDATA", "PROGRAMW6432",
        "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "USER", "USERNAME",
        "LANG", "LC_ALL", "TERM", "SHELL", "SDKROOT", "DEVELOPER_DIR",
        "MACOSX_DEPLOYMENT_TARGET", "INCLUDE", "LIB", "LIBPATH", "VSINSTALLDIR",
        "CARGO_TARGET_DIR", "CARGO_BUILD_JOBS", "RUSTUP_TOOLCHAIN", "RUSTFLAGS",
    }
    env = {key: value for key, value in os.environ.items() if key.upper() in allowed}
    env.update(
        PATH=str(node.parent) + os.pathsep + os.environ["PATH"],
        CARGO_HOME=os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        CARGO_NET_OFFLINE="true",
        HOME=str(home), USERPROFILE=str(home), APPDATA=str(home), LOCALAPPDATA=str(home),
        XDG_CONFIG_HOME=str(home), XDG_DATA_HOME=str(home), XDG_CACHE_HOME=str(home),
        TEMP=str(home), TMP=str(home), TMPDIR=str(home),
        GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull,
        NODE_DISABLE_COMPILE_CACHE="1",
        npm_config_audit="false", npm_config_fund="false", npm_config_offline="true",
        npm_config_update_notifier="false", npm_config_ignore_scripts="true",
    )
    return env


def test_runtime(node, root, env, home):
    def run(*args):
        completed = subprocess.run(
            [node, *args], capture_output=True, encoding="utf-8",
            cwd=home, env=env, timeout=60, check=False,
        )
        if completed.returncode:
            raise RuntimeError(f"Node test failed: {completed.stderr}")
        return completed.stdout.strip()

    info = json.loads((root / "provenance.json").read_text(encoding="utf-8"))
    actual = run("-p", "(process.platform === 'win32' ? 'win' : process.platform) + '-' + process.arch + ' ' + process.versions.node")
    if actual != info["target"] + " " + runtime.NODE:
        raise ValueError(f"Unexpected Node.js binary: {actual}")
    npm = root / ("node_modules" if os.name == "nt" else "lib/node_modules") / "npm" / "bin"
    for command in ("npm", "npx"):
        if run(npm / (command + "-cli.js"), "--version") != info["npm"]["version"]:
            raise ValueError(f"Bundled {command} version mismatch")
    ts = root / "node_modules/typescript/lib"
    if run(ts / "tsc.js", "--version") != "Version " + runtime.TYPESCRIPT:
        raise ValueError("Bundled TypeScript version mismatch")
    # Send the same JSON line protocol used by the desktop client.
    sample = home / "sample.ts"
    code = "const point = { x: 2, y: 7 };\npoint."
    sample.write_text(code, encoding="utf-8")
    commands = [
        ("open", {"fileContent": code, "projectRootPath": str(home)}),
        ("completionInfo", {"line": 2, "offset": 7}),
        ("quickinfo", {"line": 1, "offset": 8}),
    ]
    requests = "".join(json.dumps({
        "seq": index, "type": "request", "command": command,
        "arguments": {"file": str(sample), **args},
    }) + "\n" for index, (command, args) in enumerate(commands, 1))
    # Keep stdin open until the responses have been flushed. On Unix a
    # closed input pipe can terminate tsserver before pending writes finish.
    responses = {}
    args = [node, ts / "tsserver.js", "--disableAutomaticTypingAcquisition",
            "--useInferredProjectPerProjectRoot"]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          encoding="utf-8", cwd=home, env=env) as server:
        timeout = threading.Timer(60, server.kill)
        timeout.start()
        try:
            server.stdin.write(requests)
            server.stdin.flush()
            for line in server.stdout:
                if not line.startswith("{"):
                    continue
                message = json.loads(line)
                if message.get("type") == "response" and message.get("success"):
                    responses[message["command"]] = message.get("body", {})
                if "completionInfo" in responses and "quickinfo" in responses:
                    break
        finally:
            server.stdin.close()
            server.wait()
            timeout.cancel()
        if server.returncode or not {"completionInfo", "quickinfo"} <= responses.keys():
            raise ValueError("The bundled TypeScript server failed to answer in time.")
    names = {item["name"] for item in responses["completionInfo"]["entries"]}
    if not {"x", "y"} <= names or "x: number" not in responses["quickinfo"]["displayString"]:
        raise ValueError("The bundled TypeScript server failed completion or type inspection.")
    print("Bundled Node, npm, npx, TypeScript completion and hover passed", flush=True)


def check_packaged_services(host, root, env):
    """Run the actual Rust UI tests next to the newly staged runtime."""
    build = subprocess.check_output([
        "cargo", "test", "--frozen", "--release", "--target", host,
        "--no-run", "--message-format=json", "--bin", "oxide",
    ], env=env)
    executables = []
    for line in build.splitlines():
        artifact = json.loads(line)
        if artifact.get("reason") == "compiler-artifact" and artifact.get("executable"):
            executables.append(Path(artifact["executable"]))
    if len(executables) != 1:
        raise RuntimeError("Expected one native Oxide test binary.")
    runner = root.parent / ("release-tests.exe" if os.name == "nt" else "release-tests")
    shutil.copy2(executables[0], runner)
    names = (
        "installed_typescript_completes_an_unsaved_member_and_shows_parameter_help",
        "switches_web_services_and_replays_early_completion_requests",
        "tsserver_auto_import_is_scoped_to_the_active_root_and_one_undo",
        "tsserver_upgrades_from_open_files_after_indexing_without_losing_pending_imports",
        "manual_completion_during_service_startup_does_not_depend_on_quick_suggestions",
        "live_typescript_member_detail_verbosity_and_signature_geometry",
        "live_typescript_rename_preview_cancels_then_applies_with_one_undo",
        "live_typescript_references_and_move_refactor_do_not_write_disk",
        "typescript_hover_and_definition_use_pointer_coordinates",
        "real_js_debug_javascript",
        "real_js_debug_typescript",
        "real_js_debug_native_review_pause_and_stop",
        "real_js_debug_worker_breakpoint",
        "real_js_debug_attach_detaches_without_killing_target",
        "real_js_debug_compiled_typescript_source_map",
        "real_host_split_groups_share_one_document_and_keep_focus",
        "real_host_command_inserts_snippet_and_completes",
        "real_host_edits_saves_opens_and_refreshes",
        "real_host_quick_input_and_document_language_round_trip",
    )
    tests = subprocess.check_output([runner, "--list", "--ignored"], env=env, text=True)
    for name in names:
        if "::" + name + ": test" not in tests:
            raise RuntimeError(f"Missing integration test {name}")
    run = subprocess.run([runner, "--ignored", "--test-threads=1", *names], env=env, text=True,
                         encoding="utf-8", errors="replace", stderr=subprocess.STDOUT,
                         stdout=subprocess.PIPE, timeout=300)
    print(run.stdout, flush=True)
    run.check_returncode()
    if f"test result: ok. {len(names)} passed" not in run.stdout:
        raise RuntimeError("The packaged language services did not run every requested integration test.")


def check(host, cache, offline):
    actual = subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
    if "host: " + host not in actual:
        raise ValueError(f"Expected a native {host} Rust toolchain.")
    cache.mkdir(exist_ok=True, parents=True)
    target = TARGETS[host]
    archives = runtime.downloads(target, cache, offline)
    with tempfile.TemporaryDirectory(dir=cache.parent, prefix="oxide-test-") as directory:
        root = Path(directory).resolve() / "runtime"
        home = root.parent / "home"
        home.mkdir()
        runtime.stage(target, *archives, root, False)
        node = root / ("node.exe" if os.name == "nt" else "bin/node")
        env = test_environment(home, node)
        test_runtime(node, root, env, home)
        import sys
        subprocess.run([sys.executable, "-B", "release/installer/test_installer.py"], env=env, check=True)
        subprocess.run([node, "--test", "tests/extension-host.cjs"], env=env, check=True)
        subprocess.run(["cargo", "test", "--frozen", "--release", "--target", host], env=env, check=True)
        check_packaged_services(host, root, env)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=sorted(TARGETS))
    parser.add_argument("cache", type=Path)
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    check(args.host, args.cache.resolve(), args.offline)
