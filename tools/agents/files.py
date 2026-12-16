"""Reads the files an agent's reply changed or mentioned, for the agent hub.

Runs on the agent's machine (piped there through `hc exec -i`, like replies.py),
so it needs only the standard library. Input, as the first argument, JSON:

    {"cwd": "/path/the/agent/works/in", "paths": ["src/a.rs", "/abs/b.md"], "max_bytes": 2000000}

Output, JSON: one entry per path that is a readable regular file, in order:

    {"files": [{"asked": "src/a.rs", "path": "/abs/src/a.rs", "data": "<base64>"}],
     "skipped": [{"asked": "...", "why": "too large"}]}
"""

import base64
import json
import os
import sys

# Suffixes like `:12` or `#L12-L20` point at lines; the file is what's wanted.
LINE_SUFFIX_SEPARATORS = ("#", ":")


def without_line_suffix(path):
    for separator in LINE_SUFFIX_SEPARATORS:
        head, found, tail = path.rpartition(separator)
        if found and head and (tail.replace("-", "").replace("L", "").isdigit() or not tail):
            path = head
    return path


def resolve(cwd, asked):
    path = os.path.expanduser(without_line_suffix(asked.strip()))
    if path.startswith("file://"):
        path = path[len("file://"):]
    return os.path.normpath(path if os.path.isabs(path) else os.path.join(cwd or ".", path))


def main():
    request = json.loads(sys.argv[1])
    files, skipped, seen = [], [], set()
    for asked in request["paths"]:
        path = resolve(request.get("cwd"), asked)
        if path in seen:
            continue
        seen.add(path)
        if not os.path.isfile(path):
            continue  # a mention that isn't a file here: not worth reporting
        try:
            size = os.path.getsize(path)
            if size > request["max_bytes"]:
                skipped.append({"asked": asked, "why": f"too large ({size} bytes)"})
                continue
            with open(path, "rb") as handle:
                data = handle.read()
        except OSError as error:
            skipped.append({"asked": asked, "why": str(error)})
            continue
        files.append({"asked": asked, "path": path, "data": base64.b64encode(data).decode()})
    print(json.dumps({"files": files, "skipped": skipped}))


if __name__ == "__main__":
    main()
