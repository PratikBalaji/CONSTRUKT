"""Calls one CONSTRUKT MCP tool, exactly as an AI agent's client would.

Starts `construkt mcp <design>`, performs the MCP handshake over stdio, calls
the tool, and prints its structured JSON result.

Usage:
    python mcp_call.py <construkt binary> <design.gds> <tool> '<json arguments>'
"""

import json
import subprocess
import sys


def call(binary, design, tool, arguments):
    proc = subprocess.Popen([binary, "mcp", design], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    def send(msg):
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()
    def recv(want_id):
        for line in proc.stdout:
            msg = json.loads(line)
            if msg.get("id") == want_id:
                return msg
        raise RuntimeError("server closed the connection")
    send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "construkt-benchmark", "version": "1"}}})
    recv(1)
    send({"jsonrpc": "2.0", "method": "notifications/initialized"})
    send({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
          "params": {"name": tool, "arguments": arguments}})
    reply = recv(2)
    proc.stdin.close()
    proc.wait(timeout=30)
    if "error" in reply:
        return {"error": reply["error"].get("message")}
    result = reply["result"]
    if result.get("isError"):
        return {"error": " ".join(c.get("text", "") for c in result.get("content", []))}
    return result.get("structuredContent")


if __name__ == "__main__":
    binary, design, tool = sys.argv[1:4]
    arguments = json.loads(sys.argv[4]) if len(sys.argv) > 4 else {}
    print(json.dumps(call(binary, design, tool, arguments), indent=1))
