"""Exercise the packaged GUI-subsystem executable through a client's stdio pipes."""
import json
from pathlib import Path
import subprocess
import sys


def request(i, method, params):
    return {"jsonrpc": "2.0", "id": i, "method": method, "params": params}


def exchange(exe, messages):
    wire = "".join(json.dumps(message, ensure_ascii=False) + "\n" for message in messages)
    process = subprocess.run([str(exe), "mcp"], input=wire.encode("utf-8"),
                             capture_output=True, check=True, timeout=25)
    return [json.loads(line) for line in process.stdout.decode("utf-8").splitlines()]


def main(exe):
    init = {"protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "kunkun-ci", "version": "1"}}
    responses = exchange(exe, [
        request(1, "initialize", init),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        request(2, "tools/list", {}),
        request(3, "tools/call", {"name": "settings_list", "arguments": {"query": "邮箱"}}),
    ])
    assert [r["id"] for r in responses] == [1, 2, 3]
    assert responses[0]["result"]["protocolVersion"] == init["protocolVersion"]
    names = {t["name"] for t in responses[1]["result"]["tools"]}
    assert {"settings_get", "settings_set", "dictionary_import", "dictionary_remove", "phrase_create"} <= names
    create = next(t for t in responses[1]["result"]["tools"] if t["name"] == "phrase_create")
    assert create["annotations"]["idempotentHint"] and not create["annotations"]["destructiveHint"]
    assert create["inputSchema"]["properties"]["code"]["pattern"] == "^[a-z]+$"
    result = responses[2]["result"]
    assert not result.get("isError") and "input.email.enabled" in result["content"][0]["text"]

    metadata = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}}
    discover, listed = exchange(exe, [request(4, "server/discover", {"_meta": metadata}),
                                      request(5, "tools/list", {"_meta": metadata})])
    for response in (discover, listed):
        result = response["result"]
        assert result["resultType"] == "complete"
        assert result["ttlMs"] == 0 and result["cacheScope"] == "private"
    assert "2026-07-28" in discover["result"]["supportedVersions"]
    assert {t["name"] for t in listed["result"]["tools"]} == names

    # The packaged GUI executable receives an actual tools/call. Invalid
    # arguments are rejected by the adapter before it touches any user profile.
    bad, = exchange(exe, [request(6, "tools/call", {"_meta": metadata, "name": "phrase_create",
                          "arguments": {"code": "not a trigger", "text": "示例"}})])
    assert bad["result"]["isError"] and "触发码" in bad["result"]["content"][0]["text"]

    hybrid = {**init, "protocolVersion": "2026-07-28", "_meta": metadata}
    initialized, listed = exchange(exe, [
        request(6, "initialize", hybrid),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        request(7, "tools/list", {}),
    ])
    assert initialized["result"]["protocolVersion"] == "2025-11-25"
    assert initialized["result"]["serverInfo"]["name"] == "kunkun-ime"
    assert initialized["result"]["capabilities"]["tools"] == {}
    assert {t["name"] for t in listed["result"]["tools"]} == names
    assert "resultType" not in listed["result"] and "ttlMs" not in listed["result"]
    print(f"MCP stdio verified with {len(names)} tools on both protocol paths")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
