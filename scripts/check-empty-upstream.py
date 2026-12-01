#!/usr/bin/env python3
"""Live check: an upstream that answers 200 with an empty body must not reach
the client as a successful empty stream.

Two fake upstreams are expected on loopback:
  127.0.0.1:20152 -> 200, zero bytes
  127.0.0.1:20153 -> 200, one "ok" completion

The provider `openai-compatible-chat-emptycheck` has one connection per fake
upstream, so the first attempt always hits the empty one.
"""
import http.client
import json
import sqlite3
import sys
import time

DB = "/var/lib/9router-test/db/data.sqlite"
PROVIDER = "openai-compatible-chat-emptycheck"
MODEL = f"{PROVIDER}/fake-model"


def api_key():
    con = sqlite3.connect(DB)
    try:
        return con.execute("SELECT key FROM apiKeys WHERE name='local' LIMIT 1").fetchone()[0]
    finally:
        con.close()


def set_active(name, active):
    con = sqlite3.connect(DB)
    try:
        con.execute("UPDATE providerConnections SET isActive=? WHERE id=?", (1 if active else 0, name))
        con.commit()
    finally:
        con.close()


def call(port, key):
    body = json.dumps({
        "model": MODEL, "stream": True, "max_tokens": 8,
        "messages": [{"role": "user", "content": "hi"}],
    }).encode()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
    started = time.perf_counter()
    conn.request("POST", "/v1/chat/completions", body=body, headers={
        "Authorization": f"Bearer {key}", "Content-Type": "application/json",
    })
    resp = conn.getresponse()
    raw = resp.read()
    text = ""
    frames = 0
    if resp.status == 200:
        for line in raw.split(b"\n"):
            s = line.strip()
            if not s:
                continue
            frames += 1
            if s.startswith(b"data:") and b"[DONE]" not in s:
                try:
                    payload = json.loads(s[5:])
                    text += ((payload.get("choices") or [{}])[0].get("delta") or {}).get("content") or ""
                except Exception:
                    pass
    conn.close()
    return {
        "status": resp.status,
        "frames": frames,
        "text": text,
        "elapsed_ms": (time.perf_counter() - started) * 1000,
        "body": raw[:200].decode("utf-8", "replace"),
    }


def report(label, result):
    print(f"  {label}: status={result['status']} frames={result['frames']} "
          f"text={result['text'][:20]!r} {result['elapsed_ms']:.0f}ms")
    if result["status"] != 200:
        print(f"    body: {result['body']}")


def main():
    key = api_key()
    failures = []

    print("case 1: only the empty account is active")
    set_active("ec-b", False)
    for label, port in (("app :20139", 20139), ("gateway :20140", 20140)):
        result = call(port, key)
        report(label, result)
        if result["status"] == 200:
            failures.append(f"{label}: empty upstream surfaced as a 200 success")
        if "empty" not in result["body"].lower() and result["status"] != 200:
            failures.append(f"{label}: error does not name the cause")

    print("\ncase 2: the healthy account is active again")
    set_active("ec-b", True)
    for label, port in (("app :20139", 20139), ("gateway :20140", 20140)):
        result = call(port, key)
        report(label, result)
        if result["status"] != 200 or "ok" not in result["text"].lower():
            failures.append(f"{label}: rotation to the healthy account did not happen")

    print()
    if failures:
        for item in failures:
            print("FAIL:", item)
        return 1
    print("PASS: empty upstream triggers rotation, and a clear error when no account is left")
    return 0


if __name__ == "__main__":
    sys.exit(main())
