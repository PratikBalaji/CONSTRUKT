"""Calls one CONSTRUKT MCP tool, exactly as an AI agent's client would.

Starts `construkt mcp` with the given files and options, performs the MCP
handshake over stdio, calls the tool, and prints its structured JSON result.
With `--list-tools` instead of a tool, prints what an agent's client shows its
agent: the server's instructions and every tool with its description and
parameters.

Usage:
    python mcp_call.py <construkt binary> <file or option>... <tool> '<json arguments>'
    python mcp_call.py <construkt binary> <file or option>... --list-tools
"""

import json
import subprocess
import sys


def call(binary, files, tool, arguments):
    """Calls `tool`, or lists all tools if it is `None`."""
    proc = subprocess.Popen([binary, "mcp", *files], stdin=subprocess.PIPE,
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
    hello = recv(1)
    send({"jsonrpc": "2.0", "method": "notifications/initialized"})
    if tool is None:
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    else:
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
              "params": {"name": tool, "arguments": arguments}})
    reply = recv(2)
    proc.stdin.close()
    proc.wait(timeout=30)
    if "error" in reply:
        return {"error": reply["error"].get("message")}
    result = reply["result"]
    if tool is None:
        tools = [{"name": t["name"], "description": t.get("description"), "parameters": t["inputSchema"]}
                 for t in result["tools"]]
        return {"instructions": hello["result"].get("instructions"), "tools": tools}
    if result.get("isError"):
        return {"error": " ".join(c.get("text", "") for c in result.get("content", []))}
    return result.get("structuredContent")


if __name__ == "__main__":
    binary, *rest = sys.argv[1:]
    if rest[-1] == "--list-tools":
        files, tool, arguments = rest[:-1], None, {}
    elif rest[-1].startswith("{"):
        *files, tool, text = rest
        arguments = json.loads(text)
    else:
        *files, tool = rest
        arguments = {}
    print(json.dumps(call(binary, files, tool, arguments), indent=1))
