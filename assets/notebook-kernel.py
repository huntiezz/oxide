"""Small stdio adapter for the user's installed Jupyter Python kernel.

Rust starts this process with the reviewed absolute interpreter and an isolated
runtime directory. Notebook metadata never supplies arguments or a kernelspec.
"""
import json
import os
import queue
import secrets
import subprocess
import sys
import time

sys.stdout.reconfigure(encoding="utf-8")
sys.stdin.reconfigure(encoding="utf-8")


def send(**msg):
    print(json.dumps(msg, ensure_ascii=False, allow_nan=False, separators=(",", ":")), flush=True)


def execute(client, child, ticket, cell):
    event = dict(action="cell", ticket=ticket, id=cell["id"], index=cell["index"])
    send(**event, state="running")
    msg = client.execute(cell["text"], allow_stdin=False, stop_on_error=True)
    outputs = []
    order = None
    size = 0
    truncated = False
    failed = False
    pending_clear = False
    displays = {}
    sent_at = time.monotonic()
    while True:
        try:
            part = client.get_iopub_msg(timeout=0.25)
        except queue.Empty:
            if child.poll() is not None:
                raise RuntimeError("The kernel exited during execution.")
            continue
        if part.get("parent_header", {}).get("msg_id") != msg:
            continue
        kind = part["msg_type"]
        body = part["content"]
        if kind == "status" and body["execution_state"] == "idle":
            break
        if kind == "execute_input":
            order = body.get("execution_count")
            continue
        if kind == "clear_output":
            pending_clear = True
            if body.get("wait"):
                continue
        if kind not in ("clear_output", "stream", "execute_result", "display_data", "update_display_data", "error"):
            continue
        if pending_clear:
            outputs.clear()
            displays.clear()
            pending_clear = truncated = False
            size = 0
        if kind == "clear_output":
            continue
        if kind == "error":
            failed = True
        if truncated:
            continue
        if kind == "stream":
            out = dict(output_type=kind, name=body["name"], text=body["text"])
        elif kind == "error":
            out = dict(output_type=kind, ename=body["ename"], evalue=body["evalue"], traceback=body["traceback"])
        else:
            out = dict(output_type="display_data", data=body["data"], metadata=body.get("metadata", {}))
            if kind == "execute_result":
                out.update(output_type=kind, execution_count=body.get("execution_count", order))
        size += len(json.dumps(out, ensure_ascii=False).encode("utf-8"))
        display = body.get("transient", {}).get("display_id")
        if size > 1_048_576 or len(outputs) >= 512:
            outputs.append(dict(output_type="stream", name="stderr", text="\nOutput truncated at the cell limit.\n"))
            truncated = True
        elif kind == "stream" and outputs and outputs[-1].get("name") == body["name"]:
            outputs[-1]["text"] += body["text"]
        elif kind == "update_display_data" and display in displays:
            outputs[displays[display]] = out
        else:
            if display:
                displays[display] = len(outputs)
            outputs.append(out)
        now = time.monotonic()
        if now - sent_at > (0.25 if size > 65536 else 0.06):
            send(**event, state="running", outputs=outputs, executionOrder=order)
            sent_at = now
    # Consume the matching shell response so long-lived sessions stay bounded.
    while True:
        reply = client.get_shell_msg(timeout=10)
        if reply.get("parent_header", {}).get("msg_id") == msg:
            failed |= reply["content"].get("status") != "ok"
            break
    send(**event, state="complete", outputs=outputs, executionOrder=order, success=not failed)
    return not failed


def main():
    if sys.stdin.readline() != "start\n":
        return
    try:
        from jupyter_client import BlockingKernelClient
        from jupyter_client.connect import write_connection_file
        import ipykernel  # Required in this exact environment.
    except ImportError as exc:
        raise RuntimeError("Install ipykernel and jupyter_client in the selected Python environment.") from exc
    path = os.path.join(os.environ["JUPYTER_RUNTIME_DIR"], "kernel.json")
    write_connection_file(path, ip="127.0.0.1", key=secrets.token_hex(32).encode())
    client = BlockingKernelClient(connection_file=path)
    client.load_connection_file()
    argv = [sys.executable, "-I", "-u", "-m", "ipykernel_launcher", "-f", path]
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    if os.name == "posix":
        os.environ["JPY_PARENT_PID"] = str(os.getpid())
    with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, creationflags=flags) as child:
        try:
            client.start_channels()
            client.wait_for_ready(timeout=30)
            send(action="ready")
            for line in sys.stdin:
                request = json.loads(line)
                for cell in request["cells"]:
                    if not execute(client, child, request["ticket"], cell):
                        break
                send(action="done", ticket=request["ticket"])
        finally:
            client.stop_channels()
            if child.poll() is None:
                child.kill()


try:
    main()
except Exception as exc:
    send(action="failed", error=str(exc)[:1024] or type(exc).__name__)

