#!/usr/bin/env python3
"""A scripted stand-in for `codex app-server` (JSON-RPC over stdio) for the Codex driver tests.

The prompt text picks the scenario. Every request received is appended to `requests.jsonl`
next to this script, so tests can check what the driver sent.
"""

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LOG = os.path.join(HERE, "requests.jsonl")
THREAD_ID = "thr-fake-1"
turn_counter = [0]
server_request_counter = [0]
# Whether the client opted into the experimental API in `initialize`.
experimental = [False]
# Request fields the real app-server rejects without the experimental API.
EXPERIMENTAL_FIELDS = {
    "thread/start": ["runtimeWorkspaceRoots"],
    "thread/resume": ["runtimeWorkspaceRoots"],
    "turn/start": ["collaborationMode", "runtimeWorkspaceRoots"],
}


def take_marker(name):
    """Consumes a marker file a test drops next to this script; returns whether it was there."""
    path = os.path.join(HERE, name)
    if os.path.exists(path):
        os.remove(path)
        return True
    return False


def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def notify(method, params):
    params.setdefault("threadId", THREAD_ID)
    send({"jsonrpc": "2.0", "method": method, "params": params})


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    message = json.loads(line)
    with open(LOG, "a", encoding="utf-8") as log:
        log.write(json.dumps(message) + "\n")
    return message


def ask(method, params):
    """Sends a server request and returns the client's answer (answering anything else meanwhile)."""
    server_request_counter[0] += 1
    request_id = "srv-%d" % server_request_counter[0]
    params.setdefault("threadId", THREAD_ID)
    send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
    while True:
        message = read()
        if message.get("id") == request_id and "method" not in message:
            return message.get("result")
        handle(message)


def wait_for(method):
    """Reads until a client request named `method` arrives; returns it unanswered."""
    while True:
        message = read()
        if message.get("method") == method:
            return message
        handle(message)


def message_item(item_id, text, chunks=None):
    notify("item/started", {"item": {"type": "agentMessage", "id": item_id, "text": ""}})
    for chunk in chunks or [text]:
        notify("item/agentMessage/delta", {"itemId": item_id, "delta": chunk})
    notify("item/completed", {"item": {"type": "agentMessage", "id": item_id, "text": text}})


def complete(turn_id, status="completed", error=None):
    turn = {"id": turn_id, "status": status, "items": [], "error": error}
    notify("turn/completed", {"turn": turn})


def run_turn(turn_id, text):
    if text.startswith("cmd:"):
        command = text[len("cmd:"):]
        item = {"type": "commandExecution", "id": "cmd-1", "command": command, "cwd": "/w",
                "status": "inProgress", "aggregatedOutput": None}
        notify("item/started", {"item": item})
        answer = ask("item/commandExecution/requestApproval",
                     {"turnId": turn_id, "itemId": "cmd-1", "command": command, "cwd": "/w",
                      "startedAtMs": 0})
        decision = (answer or {}).get("decision")
        accepted = decision in ("accept", "acceptForSession")
        if accepted:
            notify("item/commandExecution/outputDelta", {"itemId": "cmd-1", "delta": "ran ok\n"})
        done = dict(item, status="completed" if accepted else "declined",
                    aggregatedOutput="ran ok\n" if accepted else None)
        notify("item/completed", {"item": done})
        message_item("msg-cmd", "decision:%s" % decision)
        complete(turn_id)
    elif text.startswith("edit:"):
        path = text[len("edit:"):]
        changes = [{"path": path, "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}]
        item = {"type": "fileChange", "id": "edit-1", "changes": changes, "status": "inProgress"}
        notify("item/started", {"item": item})
        answer = ask("item/fileChange/requestApproval",
                     {"turnId": turn_id, "itemId": "edit-1", "startedAtMs": 0})
        decision = (answer or {}).get("decision")
        notify("item/completed", {"item": dict(item, status="completed")})
        message_item("msg-edit", "decision:%s" % decision)
        complete(turn_id)
    elif text == "ask":
        answer = ask("item/tool/requestUserInput", {
            "turnId": turn_id, "itemId": "ask-1", "isBlocking": True,
            "questions": [{"id": "color", "header": "Color", "question": "Pick a color",
                           "isOther": False, "isSecret": False,
                           "options": [{"label": "Red", "description": ""},
                                       {"label": "Blue", "description": ""}]}],
        })
        picked = (((answer or {}).get("answers") or {}).get("color") or {}).get("answers") or []
        message_item("msg-ask", "picked:%s" % ",".join(picked))
        complete(turn_id)
    elif text == "wait_steer":
        notify("item/completed", {"item": {"type": "reasoning", "id": "r-wait",
                                           "summary": ["Waiting for input"], "content": []}})
        steer = wait_for("turn/steer")
        params = steer.get("params", {})
        if params.get("expectedTurnId") != turn_id:
            send({"jsonrpc": "2.0", "id": steer["id"],
                  "error": {"code": -32600, "message": "turn mismatch"}})
            complete(turn_id)
            return
        send({"jsonrpc": "2.0", "id": steer["id"], "result": {"turnId": turn_id}})
        steered = params.get("input", [{}])[0].get("text", "")
        message_item("msg-steer", "steered:%s" % steered)
        complete(turn_id)
    elif text == "hang":
        notify("item/completed", {"item": {"type": "reasoning", "id": "r-hang",
                                           "summary": ["Working"], "content": []}})
        interrupt = wait_for("turn/interrupt")
        send({"jsonrpc": "2.0", "id": interrupt["id"], "result": {}})
        complete(turn_id, status="interrupted")
    elif text == "limit":
        error = {"message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded",
                 "additionalDetails": None}
        notify("error", {"turnId": turn_id, "error": error, "willRetry": False})
        complete(turn_id, status="failed", error=error)
    elif text == "mcp":
        answer = ask("mcpServer/elicitation/request", {
            "turnId": turn_id, "serverName": "docs", "mode": "form",
            "message": 'Allow Codex to run tool "search"?',
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {"codex_approval_kind": "mcp_tool_call", "tool_name": "search",
                      "tool_params": {"q": "rust"}, "persist": ["session", "always"]},
        })
        message_item("msg-mcp", "mcp:%s" % (answer or {}).get("action"))
        complete(turn_id)
    elif text == "perm":
        requested = {"network": {"enabled": True}, "fileSystem": None}
        answer = ask("item/permissions/requestApproval", {
            "turnId": turn_id, "itemId": "perm-1", "cwd": "/w", "startedAtMs": 0,
            "reason": "needs the network", "permissions": requested,
        })
        granted = (answer or {}).get("permissions") or {}
        message_item("msg-perm", "perm:%s" % json.dumps(granted, sort_keys=True))
        complete(turn_id)
    elif text == "retry":
        notify("error", {"turnId": turn_id, "willRetry": True, "error": {
            "message": "Reconnecting... 2/5 (stream disconnected)", "codexErrorInfo": None,
            "additionalDetails": None}})
        message_item("msg-retry", "recovered")
        complete(turn_id)
    elif text == "secret":
        answer = ask("item/tool/requestUserInput", {
            "turnId": turn_id, "itemId": "ask-secret", "isBlocking": True,
            "questions": [{"id": "token", "header": "Token", "question": "API token?",
                           "isOther": True, "isSecret": True, "options": []}],
        })
        got = (((answer or {}).get("answers") or {}).get("token") or {}).get("answers") or []
        message_item("msg-secret", "token-length:%d" % len("".join(got)))
        complete(turn_id)
    elif text == "plan":
        notify("turn/plan/updated", {"turnId": turn_id, "explanation": None, "plan": [
            {"step": "Read the code", "status": "completed"},
            {"step": "Write the fix", "status": "inProgress"}]})
        notify("item/completed", {"item": {"type": "plan", "id": "plan-1",
                                           "text": "# Plan\n\n1. Do it"}})
        complete(turn_id)
    else:
        notify("item/started", {"item": {"type": "reasoning", "id": "r-1", "summary": [],
                                         "content": []}})
        notify("item/reasoning/summaryTextDelta",
               {"itemId": "r-1", "delta": "Thinking", "summaryIndex": 0})
        notify("item/reasoning/summaryTextDelta",
               {"itemId": "r-1", "delta": " hard", "summaryIndex": 0})
        notify("item/completed", {"item": {"type": "reasoning", "id": "r-1",
                                           "summary": ["Thinking hard"], "content": []}})
        reply = "fake-codex: %s" % text
        message_item("msg-1", reply, [reply[:6], reply[6:]])
        notify("thread/tokenUsage/updated", {"turnId": turn_id, "tokenUsage": {
            "last": {"totalTokens": 321, "inputTokens": 300, "cachedInputTokens": 0,
                     "outputTokens": 21, "reasoningOutputTokens": 0},
            "total": {"totalTokens": 321, "inputTokens": 300, "cachedInputTokens": 0,
                      "outputTokens": 21, "reasoningOutputTokens": 0},
            "modelContextWindow": 200000}})
        complete(turn_id)


def handle(message):
    method = message.get("method")
    request_id = message.get("id")
    params = message.get("params") or {}
    if request_id is None:
        return  # notifications such as `initialized`
    for field in EXPERIMENTAL_FIELDS.get(method, []):
        if field in params and not experimental[0]:
            send({"jsonrpc": "2.0", "id": request_id, "error": {
                "code": -32600,
                "message": "%s.%s requires experimentalApi capability" % (method, field)}})
            return
    if method == "initialize":
        capabilities = params.get("capabilities") or {}
        experimental[0] = capabilities.get("experimentalApi") is True
        send({"jsonrpc": "2.0", "id": request_id,
              "result": {"userAgent": "fake-codex/0.0.0", "codexHome": HERE,
                         "platformFamily": "unix", "platformOs": "macos"}})
    elif method == "thread/start" and take_marker("fail_start"):
        send({"jsonrpc": "2.0", "id": request_id,
              "error": {"code": -32600, "message": "model not supported"}})
    elif method == "thread/resume" and take_marker("fail_resume"):
        send({"jsonrpc": "2.0", "id": request_id,
              "error": {"code": -32603, "message": "config temporarily unavailable"}})
    elif method in ("thread/start", "thread/resume"):
        if method == "thread/resume" and params.get("threadId") != THREAD_ID:
            send({"jsonrpc": "2.0", "id": request_id,
                  "error": {"code": -32600,
                            "message": "no rollout found for thread id %s" % params.get("threadId")}})
            return
        send({"jsonrpc": "2.0", "id": request_id,
              "result": {"thread": {"id": THREAD_ID}, "model": "gpt-fake",
                         "modelProvider": "openai", "cwd": params.get("cwd"),
                         "reasoningEffort": "medium",
                         "approvalPolicy": "on-request", "approvalsReviewer": "user",
                         "sandbox": {"type": "workspaceWrite"}}})
    elif method == "turn/start":
        turn_counter[0] += 1
        turn_id = "turn-%d" % turn_counter[0]
        send({"jsonrpc": "2.0", "id": request_id,
              "result": {"turn": {"id": turn_id, "status": "inProgress", "items": []}}})
        notify("turn/started", {"turn": {"id": turn_id, "status": "inProgress", "items": []}})
        text = ""
        for item in params.get("input", []):
            if item.get("type") == "text":
                text = item.get("text", "")
                break
        if params.get("outputSchema") is not None:
            message_item("msg-json", json.dumps({"subject": "Fix things", "body": text}))
            complete(turn_id)
        else:
            run_turn(turn_id, text)
    elif method == "model/list":
        send({"jsonrpc": "2.0", "id": request_id, "result": {"nextCursor": None, "data": [
            {"id": "gpt-fake", "model": "gpt-fake", "displayName": "GPT Fake",
             "description": "A fake model", "hidden": False, "isDefault": True,
             "defaultReasoningEffort": "medium",
             "supportedReasoningEfforts": [
                 {"reasoningEffort": "low", "description": ""},
                 {"reasoningEffort": "medium", "description": ""},
                 {"reasoningEffort": "high", "description": ""}]}]}})
    elif method == "account/read":
        send({"jsonrpc": "2.0", "id": request_id,
              "result": {"account": {"type": "chatgpt", "email": "dev@example.com",
                                     "planType": "pro"},
                         "requiresOpenaiAuth": True}})
    elif method == "turn/interrupt":
        send({"jsonrpc": "2.0", "id": request_id, "result": {}})
    else:
        send({"jsonrpc": "2.0", "id": request_id,
              "error": {"code": -32601, "message": "unknown method %s" % method}})


def main():
    if len(sys.argv) < 2 or sys.argv[1] != "app-server":
        sys.stderr.write("fake codex only runs `app-server`\n")
        sys.exit(2)
    while True:
        handle(read())


if __name__ == "__main__":
    main()
