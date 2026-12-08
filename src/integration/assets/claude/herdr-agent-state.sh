#!/bin/sh
# installed by herdr
# managed by herdr; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# HERDR_INTEGRATION_ID=claude
# HERDR_INTEGRATION_VERSION=12

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/herdr-claude-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

# statusline: installed as Claude's statusLine when there was none. It prints
# nothing, so Claude shows no status line, and reports rate_limits to herdr.
case "$action" in
  session | statusline) ;;
  *) exit 0 ;;
esac

[ "${HERDR_ENV:-}" = "1" ] || exit 0
[ -n "${HERDR_SOCKET_PATH:-}" ] || exit 0
[ -n "${HERDR_PANE_ID:-}" ] || exit 0
# Without python3 the statusline goes through herdr's own command instead.
if [ "$action" = statusline ] && ! command -v python3 >/dev/null 2>&1; then
  herdr_bin=${HERDR_BIN_PATH:-herdr}
  command -v "$herdr_bin" >/dev/null 2>&1 || exit 0
  "$herdr_bin" agent report-usage --from claude-statusline --pane "$HERDR_PANE_ID" \
    <"$hook_input_file" >/dev/null 2>&1 || true
  exit 0
fi
command -v python3 >/dev/null 2>&1 || exit 0

HERDR_ACTION="$action" HERDR_HOOK_INPUT_FILE="$hook_input_file" python3 - <<'PY'
import json
import os
import random
import socket
import time

source = "herdr:claude"
action = os.environ.get("HERDR_ACTION", "")
pane_id = os.environ.get("HERDR_PANE_ID")
socket_path = os.environ.get("HERDR_SOCKET_PATH")
hook_input_file = os.environ.get("HERDR_HOOK_INPUT_FILE")

if not pane_id or not socket_path:
    raise SystemExit(0)

hook_input = {}
if hook_input_file:
    try:
        with open(hook_input_file, encoding="utf-8") as handle:
            content = handle.read()
        if content.strip():
            hook_input = json.loads(content)
    except Exception:
        hook_input = {}

if action == "statusline":
    def window(limits, key, minutes):
        entry = limits.get(key) if isinstance(limits, dict) else None
        if not isinstance(entry, dict):
            return None
        used = entry.get("used_percentage")
        resets_at = entry.get("resets_at")
        if isinstance(used, bool) or not isinstance(used, (int, float)) or not used >= 0:
            return None
        if isinstance(resets_at, str):
            try:
                from datetime import datetime
                resets_at = datetime.fromisoformat(resets_at.replace("Z", "+00:00")).timestamp()
            except Exception:
                return None
        if isinstance(resets_at, bool) or not isinstance(resets_at, (int, float)):
            return None
        return {
            "window_minutes": minutes,
            # Half away from zero, as herdr rounds; round() rounds half to even.
            "used_percent": min(100, int(used + 0.5)),
            "resets_at": int(resets_at),
        }

    limits = hook_input.get("rate_limits")
    windows = [
        found
        for found in (window(limits, "five_hour", 300), window(limits, "seven_day", 10080))
        if found
    ]
    if not windows:
        raise SystemExit(0)
    request = {
        "id": f"{source}:usage:{int(time.time() * 1000)}",
        "method": "agent.report_usage",
        "params": {"pane_id": pane_id, "agent": "claude", "windows": windows},
    }
    try:
        client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        client.settimeout(0.5)
        client.connect(socket_path)
        client.sendall((json.dumps(request) + "\n").encode())
        try:
            client.recv(4096)
        except Exception:
            pass
        client.close()
    except Exception:
        pass
    raise SystemExit(0)

if "CURSOR_VERSION" in os.environ or "cursor_version" in hook_input:
    raise SystemExit(0)
hook_event_name = str(hook_input.get("hook_event_name") or "")
if hook_event_name != "SessionStart":
    raise SystemExit(0)
is_subagent = bool(hook_input.get("agent_id"))
if is_subagent:
    raise SystemExit(0)
request_id = f"{source}:{int(time.time() * 1000)}:{random.randrange(1_000_000):06d}"
report_seq = time.time_ns()
session_id = hook_input.get("session_id")
agent_session_id = session_id if isinstance(session_id, str) and session_id else None
transcript_path = hook_input.get("transcript_path")
agent_session_path = transcript_path if isinstance(transcript_path, str) and transcript_path else None
session_start_source = hook_input.get("source") if hook_event_name == "SessionStart" else None
if not isinstance(session_start_source, str) or not session_start_source:
    session_start_source = None
if agent_session_id:
    params = {
        "pane_id": pane_id,
        "source": source,
        "agent": "claude",
        "seq": report_seq,
        "agent_session_id": agent_session_id,
    }
    if agent_session_path:
        params["agent_session_path"] = agent_session_path
    if session_start_source:
        params["session_start_source"] = session_start_source
    request = {
        "id": request_id,
        "method": "pane.report_agent_session",
        "params": params,
    }
else:
    raise SystemExit(0)

try:
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(0.5)
    client.connect(socket_path)
    client.sendall((json.dumps(request) + "\n").encode())
    try:
        client.recv(4096)
    except Exception:
        pass
    client.close()
except Exception:
    pass
PY
