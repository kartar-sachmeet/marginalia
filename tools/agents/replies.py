#!/usr/bin/env python3
"""Read a coding agent's finished replies from its own session files.

Runs on the machine where the agent runs. The hub pipes this file to the Mac
over `hc exec -i`, so it must stay a single file using only the standard
library.

    python3 replies.py '{"agent": "claude-code", "pid": 123, "cwd": "/path"}'

Prints JSON: {"agent", "session", "source", "replies": [...]}, oldest reply
first. Each reply is {"id", "prompt", "text", "files", "started", "finished"}.
An agent whose session can't be found prints {"replies": [], "error": ...}
and the hub falls back to the terminal text.
"""

import datetime
import glob
import json
import os
import re
import subprocess
import sys
import time

# Only this many of the newest replies are returned; older ones were sent before.
DEFAULT_LIMIT = 30
HOME = os.path.expanduser("~")
CODEX_HOME = os.environ.get("CODEX_HOME") or os.path.join(HOME, ".codex")
SECONDS_PER_DAY = 24 * 60 * 60
# A new Codex writes its session header within moments of starting.
CODEX_START_TOLERANCE_SECONDS = 120
CODEX_COMMAND = "codex"
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

# Claude Code tools whose input names a file the agent changed.
CLAUDE_FILE_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit"}
# Prompts that are harness plumbing rather than something the owner typed.
CLAUDE_PLUMBING_PREFIXES = ("<command-", "<local-command", "<system-reminder", "<bash-", "Caveat:")
# The file-header lines of an apply_patch body (Codex, and others using it).
PATCH_FILE_LINE = re.compile(r"^\*\*\* (?:Add|Update|Delete) File: (.+)$", re.MULTILINE)
PATCH_MOVE_LINE = re.compile(r"^\*\*\* Move to: (.+)$", re.MULTILINE)
# Codex wraps project instructions and environment details as user messages.
CODEX_PLUMBING_PREFIXES = ("# AGENTS.md", "<environment_context", "<user_instructions", "<INSTRUCTIONS")


def main():
    request = json.loads(sys.argv[1])
    limit = int(request.get("limit", DEFAULT_LIMIT))
    reader = READERS.get(request["agent"])
    if reader is None:
        print(json.dumps({"agent": request["agent"], "replies": [], "error": "no reader for this agent"}))
        return
    try:
        result = reader(request)
    except Exception as error:  # a broken session file must not stop the hub
        result = {"replies": [], "error": f"{type(error).__name__}: {error}"}
    result["agent"] = request["agent"]
    result["replies"] = result.get("replies", [])[-limit:]
    print(json.dumps(result))


# --- finding the session file -------------------------------------------------


def process_table():
    """{pid: (parent pid, command name)} for every process."""
    try:
        output = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,comm="], capture_output=True, text=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        return {}
    table = {}
    for line in output.splitlines():
        parts = line.split(None, 2)
        if len(parts) == 3:
            table[int(parts[0])] = (int(parts[1]), os.path.basename(parts[2]))
    return table


def process_tree(pid):
    """The pid and all its descendants, parents first: agents often run in a shell or a child."""
    children = {}
    for child, (parent, _) in process_table().items():
        children.setdefault(parent, []).append(child)
    pids, index = [pid], 0
    while index < len(pids):
        pids.extend(sorted(children.get(pids[index], [])))
        index += 1
    return pids


def agent_process(pid, command):
    """The agent's own process: the terminal's pid may be the shell it was started from."""
    table = process_table()
    for candidate in process_tree(pid):
        if table.get(candidate, (None, ""))[1] == command:
            return candidate
    return pid


def open_files(pid):
    """Paths a process has open: /proc on Linux, lsof on macOS."""
    fd_dir = f"/proc/{pid}/fd"
    if os.path.isdir(fd_dir):
        paths = []
        try:
            entries = os.listdir(fd_dir)
        except OSError:  # sandboxed helpers can belong to another user
            return []
        for entry in entries:
            try:
                paths.append(os.readlink(os.path.join(fd_dir, entry)))
            except OSError:
                pass
        return paths
    try:
        output = subprocess.run(["lsof", "-p", str(pid), "-Fn"], capture_output=True, text=True).stdout
    except OSError:
        return []
    return [line[1:] for line in output.splitlines() if line.startswith("n")]


def open_file_matching(pid, pattern):
    for process in process_tree(pid):
        for path in open_files(process):
            if re.search(pattern, path):
                return path
    return None


def read_jsonl(path):
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                yield json.loads(line)
            except json.JSONDecodeError:
                continue  # the agent may be mid-write on the last line


# --- Claude Code ---------------------------------------------------------------


def claude_session(request):
    """Claude Code records each running process in ~/.claude/sessions/<pid>.json."""
    for pid in process_tree(int(request["pid"])):
        record = os.path.join(HOME, ".claude", "sessions", f"{pid}.json")
        if os.path.exists(record):
            with open(record) as handle:
                session_id = json.load(handle)["sessionId"]
            matches = glob.glob(os.path.join(HOME, ".claude", "projects", "*", f"{session_id}.jsonl"))
            if matches:
                return session_id, matches[0]
    return None, None


def claude_prompt_text(entry):
    """The owner's prompt, or None for tool results and harness messages."""
    if entry.get("type") != "user" or entry.get("isSidechain") or entry.get("isMeta") or entry.get("isCompactSummary"):
        return None
    content = (entry.get("message") or {}).get("content")
    if isinstance(content, list):
        if any(block.get("type") == "tool_result" for block in content):
            return None
        content = "\n".join(block.get("text", "") for block in content if block.get("type") == "text")
    if not isinstance(content, str) or not content.strip():
        return None
    if content.lstrip().startswith(CLAUDE_PLUMBING_PREFIXES):
        return None
    return content.strip()


def read_claude(request):
    session_id, path = claude_session(request)
    if path is None:
        return {"replies": [], "error": "no Claude Code session for this process"}
    replies, turn = [], None

    def finish():
        if turn and turn["text"]:
            replies.append(turn)

    for entry in read_jsonl(path):
        prompt = claude_prompt_text(entry)
        if prompt is not None:
            finish()
            turn = {"id": None, "prompt": prompt, "text": "", "files": [], "started": entry.get("timestamp"), "finished": None}
            continue
        if turn is None or entry.get("type") != "assistant" or entry.get("isSidechain"):
            continue
        for block in (entry.get("message") or {}).get("content") or []:
            kind = block.get("type")
            if kind == "tool_use":
                # Text before a tool call is narration; the reply is what follows the last call.
                turn["text"] = ""
                file_path = (block.get("input") or {}).get("file_path") or (block.get("input") or {}).get("notebook_path")
                if block.get("name") in CLAUDE_FILE_TOOLS and file_path and file_path not in turn["files"]:
                    turn["files"].append(file_path)
            elif kind == "text" and block.get("text", "").strip():
                turn["text"] = (turn["text"] + "\n\n" + block["text"].strip()).strip()
                turn["id"] = entry.get("uuid")
                turn["finished"] = entry.get("timestamp")
    finish()
    return {"session": session_id, "source": path, "replies": replies}


# --- Codex ---------------------------------------------------------------------


def message_text(payload):
    return "\n".join(
        block.get("text", "") for block in payload.get("content") or [] if block.get("type") in ("input_text", "output_text")
    ).strip()


def patched_files(text):
    # Codex often passes the patch inside a JavaScript string, with newlines escaped.
    text = text.replace("\\n", "\n")
    return PATCH_FILE_LINE.findall(text) + PATCH_MOVE_LINE.findall(text)


def process_age_seconds(pid):
    """How long the process has run, from `ps -o etime=` ([[dd-]hh:]mm:ss), on Linux and macOS."""
    try:
        text = subprocess.run(["ps", "-o", "etime=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    except OSError:
        return None
    if not text:
        return None
    days, _, clock = text.rpartition("-")
    seconds = 0
    for part in clock.split(":"):
        seconds = seconds * 60 + int(part)
    return seconds + int(days or 0) * SECONDS_PER_DAY


def codex_session_meta(path):
    with open(path, encoding="utf-8", errors="replace") as handle:
        first = json.loads(handle.readline() or "{}")
    return first.get("payload") or {} if first.get("type") == "session_meta" else {}


def codex_session_file(request):
    """The rollout file of a running Codex.

    Codex keeps it open, but newer builds hide their open files from other
    processes. Then a resumed session is named in argv, and a new one is the
    rollout in the same folder that started closest to when the process did.
    """
    pid = agent_process(int(request["pid"]), CODEX_COMMAND)
    path = open_file_matching(pid, r"/\.codex/sessions/.*rollout-.*\.jsonl$")
    if path:
        return path
    rollouts = glob.glob(os.path.join(CODEX_HOME, "sessions", "*", "*", "*", "rollout-*.jsonl"))
    for argument in request.get("argv") or []:
        for session_id in UUID.findall(argument):
            named = [rollout for rollout in rollouts if session_id in os.path.basename(rollout)]
            if named:
                return named[0]
    age = process_age_seconds(pid)
    if age is None:
        return None
    started = time.time() - age
    candidates = []
    for rollout in rollouts:
        if os.path.getmtime(rollout) < started:
            continue  # last written before this process existed
        meta = codex_session_meta(rollout)
        gap = abs(iso_seconds(meta.get("timestamp")) - started)
        if gap < CODEX_START_TOLERANCE_SECONDS:
            # The terminal's folder may not be where Codex started; it only breaks ties.
            candidates.append((meta.get("cwd") != request.get("cwd"), gap, rollout))
    return min(candidates)[2] if candidates else None


def iso_seconds(timestamp):
    if not timestamp:
        return 0.0
    return datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00")).timestamp()


def read_codex(request):
    path = codex_session_file(request)
    if path is None:
        return {"replies": [], "error": "no Codex session file for this process"}
    session_id = os.path.basename(path)[len("rollout-") : -len(".jsonl")]
    replies, turn = [], None

    def new_turn(timestamp):
        return {"id": None, "prompt": "", "text": "", "files": [], "started": timestamp, "finished": None}

    for entry in read_jsonl(path):
        payload = entry.get("payload") or {}
        kind, timestamp = payload.get("type"), entry.get("timestamp")
        if entry.get("type") == "event_msg" and kind == "task_started":
            turn = new_turn(timestamp)
        elif entry.get("type") == "response_item" and kind == "message" and payload.get("role") == "user":
            text = message_text(payload)
            if text and not text.startswith(CODEX_PLUMBING_PREFIXES):
                turn = turn or new_turn(timestamp)
                turn["prompt"] = (turn["prompt"] + "\n\n" + text).strip()
        elif entry.get("type") == "response_item" and kind in ("custom_tool_call", "function_call") and turn:
            for file_path in patched_files(payload.get("input") or payload.get("arguments") or ""):
                if file_path not in turn["files"]:
                    turn["files"].append(file_path)
        elif entry.get("type") == "event_msg" and kind == "task_complete":
            turn = turn or new_turn(timestamp)
            turn["id"] = payload.get("turn_id") or timestamp
            turn["text"] = (payload.get("last_agent_message") or "").strip()
            turn["finished"] = timestamp
            if turn["text"]:
                replies.append(turn)
            turn = None
    return {"session": session_id, "source": path, "replies": replies}


READERS = {
    "claude-code": read_claude,
    "claude": read_claude,
    "codex": read_codex,
}

if __name__ == "__main__":
    main()
