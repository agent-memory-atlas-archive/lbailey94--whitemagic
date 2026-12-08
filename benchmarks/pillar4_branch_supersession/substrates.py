"""Real substrate clients for Pillar 4 Branch-Switch Stale-Memory Supersession Benchmark.

- StaticMemoryStore: unversioned static memory baseline (no branch/SHA tracking, no supersession)
- Wm3Client: isolated real `wm3` v11.3.0 subprocess + JSON-RPC 2.0 stdio client
  (NEVER touches `/home/lucas/.local/share/whitemagic/gen3`)
- Wm4McpClient: real `wm4-mcp --mcp` JSON-RPC 2.0 stdio client (`whitemagic-gen4-mcp`)
"""

from __future__ import annotations

import json
import sqlite3
import subprocess
from pathlib import Path
from typing import Any, Dict, List, Optional


WM3_BIN = Path("/home/lucas/.local/bin/wm3")
WM4_MCP_BIN = Path("/home/lucas/.local/bin/wm4-mcp")
FORBIDDEN_GLOBAL_GEN3_STORE = Path.home() / ".local/share/whitemagic/gen3"


def _assert_isolated_store(store_dir: Path) -> None:
    resolved = store_dir.resolve()
    forbidden = FORBIDDEN_GLOBAL_GEN3_STORE.resolve()
    if resolved == forbidden or forbidden in resolved.parents:
        raise RuntimeError(
            f"Refusing to mutate global Gen3 store {forbidden}; got {resolved}"
        )


class StaticMemoryStore:
    """Unversioned static key-value memory simulating naive static memory.

    Stores raw symbol/API strings indexed only by scenario_id without branch/commit
    context, valid-time bounds, or revision/supersession links.
    """

    def __init__(self, db_path: Optional[Path] = None) -> None:
        self._conn = sqlite3.connect(str(db_path) if db_path else ":memory:")
        self._conn.execute(
            "CREATE TABLE IF NOT EXISTS static_mem (scenario_id TEXT PRIMARY KEY, content TEXT NOT NULL)"
        )
        self._conn.commit()

    def put(self, scenario_id: str, content: str) -> None:
        self._conn.execute(
            "INSERT OR REPLACE INTO static_mem(scenario_id, content) VALUES (?, ?)",
            (scenario_id, content),
        )
        self._conn.commit()

    def recall(self, scenario_id: str) -> Optional[str]:
        row = self._conn.execute(
            "SELECT content FROM static_mem WHERE scenario_id = ?",
            (scenario_id,),
        ).fetchone()
        return row[0] if row else None

    def close(self) -> None:
        self._conn.close()


class _JsonRpcStdioClient:
    """Line-delimited JSON-RPC 2.0 stdio client for MCP servers."""

    def __init__(self, cmd: List[str], name: str) -> None:
        self._cmd = cmd
        self._name = name
        self._next_id = 1
        self._proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.server_info = self._rpc(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "pillar4-branch-supersession", "version": "1.0"},
            },
        )

    def _rpc(self, method: str, params: Dict[str, Any]) -> Dict[str, Any]:
        assert self._proc.stdin is not None and self._proc.stdout is not None
        req_id = self._next_id
        self._next_id += 1
        payload = json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        self._proc.stdin.write(payload + "\n")
        self._proc.stdin.flush()
        while True:
            line = self._proc.stdout.readline()
            if not line:
                err = self._proc.stderr.read() if self._proc.stderr else ""
                raise RuntimeError(f"{self._name} closed stdout unexpectedly: {err}")
            line = line.strip()
            if not line:
                continue
            resp = json.loads(line)
            if resp.get("id") == req_id:
                if "error" in resp:
                    raise RuntimeError(f"{self._name} RPC error: {resp['error']}")
                return resp.get("result", {})

    def call_tool(self, tool_name: str, arguments: Dict[str, Any]) -> Dict[str, Any]:
        result = self._rpc("tools/call", {"name": tool_name, "arguments": arguments})
        is_error = bool(result.get("isError", False))
        content = result.get("content", [])
        text = content[0].get("text", "") if content else ""
        if is_error:
            raise RuntimeError(f"{self._name} tool '{tool_name}' failed: {text}")
        try:
            return json.loads(text)
        except json.JSONDecodeError:
            return {"raw_text": text}

    def close(self) -> None:
        if self._proc.poll() is None:
            if self._proc.stdin:
                try:
                    self._proc.stdin.close()
                except OSError:
                    pass
            try:
                self._proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self._proc.terminate()
                self._proc.wait(timeout=2)


class Wm3Client:
    """Real WhiteMagic Gen3 (`wm3` v11.3.0) client operating strictly on an isolated temp store."""

    def __init__(self, store_dir: Path, wm3_bin: Path = WM3_BIN) -> None:
        _assert_isolated_store(store_dir)
        self.store_dir = store_dir
        self.wm3_bin = wm3_bin
        self._rpc_client: Optional[_JsonRpcStdioClient] = None
        self._op_counter = 0

    @classmethod
    def build_info(cls, wm3_bin: Path = WM3_BIN) -> Dict[str, Any]:
        proc = subprocess.run(
            [str(wm3_bin), "build-info", "--json"],
            capture_output=True,
            text=True,
            check=True,
        )
        return json.loads(proc.stdout)

    def init_bare(self) -> None:
        _assert_isolated_store(self.store_dir)
        self.store_dir.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            [str(self.wm3_bin), "--store", str(self.store_dir), "init", "--bare"],
            capture_output=True,
            text=True,
            check=True,
        )
        self._rpc_client = _JsonRpcStdioClient(
            [
                str(self.wm3_bin),
                "--store",
                str(self.store_dir),
                "serve",
                "--profile",
                "full",
                "--no-sweep",
            ],
            name="wm3-serve",
        )

    def _ensure_rpc(self) -> _JsonRpcStdioClient:
        if self._rpc_client is None:
            raise RuntimeError("Wm3Client not initialized; call init_bare() first")
        return self._rpc_client

    def _next_op_id(self, prefix: str) -> str:
        self._op_counter += 1
        return f"{prefix}-{self._op_counter}"

    def create_and_assert(
        self,
        *,
        namespace: str,
        subject: str,
        predicate: str,
        source_id: str,
        content: str,
        value: str,
        valid_from_rfc3339: str,
    ) -> Dict[str, Any]:
        rpc = self._ensure_rpc()
        created = rpc.call_tool(
            "memory.create",
            {"content": content, "source": source_id},
        )
        record_id = int(created["record_id"])
        asserted = rpc.call_tool(
            "memory.temporal_assert",
            {
                "operation_id": self._next_op_id("assert"),
                "record_id": record_id,
                "namespace": namespace,
                "subject": subject,
                "predicate": predicate,
                "source_id": source_id,
                "value": value,
                "valid_from": {"kind": "instant", "at": valid_from_rfc3339},
                "valid_until": {"kind": "unbounded"},
            },
        )
        return {
            "record_id": record_id,
            "assertion_id": int(asserted["assertion_id"]),
            "created": created,
            "asserted": asserted,
        }

    def supersede_record(
        self,
        *,
        prior_record_id: int,
        prior_assertion_id: int,
        namespace: str,
        subject: str,
        predicate: str,
        source_id: str,
        new_content: str,
        new_value: str,
        reason: str,
        valid_from_rfc3339: str,
    ) -> Dict[str, Any]:
        rpc = self._ensure_rpc()
        updated = rpc.call_tool(
            "memory.update",
            {
                "id": prior_record_id,
                "content": new_content,
                "reason": reason,
            },
        )
        new_record_id = int(updated["record_id"])
        asserted = rpc.call_tool(
            "memory.temporal_assert",
            {
                "operation_id": self._next_op_id("supersede"),
                "record_id": new_record_id,
                "namespace": namespace,
                "subject": subject,
                "predicate": predicate,
                "source_id": source_id,
                "value": new_value,
                "valid_from": {"kind": "instant", "at": valid_from_rfc3339},
                "valid_until": {"kind": "unbounded"},
                "supersedes": prior_assertion_id,
            },
        )
        return {
            "record_id": new_record_id,
            "assertion_id": int(asserted["assertion_id"]),
            "updated": updated,
            "asserted": asserted,
        }

    def temporal_query(
        self,
        *,
        mode: str,
        namespace: str,
        subject: str,
        predicate: Optional[str] = None,
    ) -> Dict[str, Any]:
        rpc = self._ensure_rpc()
        args: Dict[str, Any] = {
            "mode": mode,
            "namespace": namespace,
            "subject": subject,
        }
        if predicate is not None:
            args["predicate"] = predicate
        return rpc.call_tool("memory.temporal_query", args)

    def evidence_recall(self, query: str, limit: int = 5) -> Dict[str, Any]:
        proc = subprocess.run(
            [
                str(self.wm3_bin),
                "--store",
                str(self.store_dir),
                "evidence-recall",
                "--query",
                query,
                "--limit",
                str(limit),
            ],
            capture_output=True,
            text=True,
            check=True,
        )
        return json.loads(proc.stdout)

    def close(self) -> None:
        if self._rpc_client is not None:
            self._rpc_client.close()
            self._rpc_client = None


class Wm4McpClient:
    """Real WhiteMagic Gen4 (`wm4-mcp --mcp`) client over stdio JSON-RPC 2.0."""

    def __init__(self, wm4_bin: Path = WM4_MCP_BIN) -> None:
        self.wm4_bin = wm4_bin
        self._rpc = _JsonRpcStdioClient([str(wm4_bin), "--mcp"], name="wm4-mcp")

    def status(self) -> Dict[str, Any]:
        return self._rpc.call_tool("gen4_status", {})

    def ghrr_bind(
        self,
        *,
        trace_id: str,
        subject: str,
        relation: str,
        obj: str,
        content: str,
    ) -> Dict[str, Any]:
        return self._rpc.call_tool(
            "gen4_ghrr_recall",
            {
                "action": "bind",
                "id": trace_id,
                "subject": subject,
                "relation": relation,
                "object": obj,
                "content": content,
            },
        )

    def ghrr_recall(
        self,
        *,
        subject: str,
        relation: str,
        obj: str,
        content: str,
        top_k: int = 5,
    ) -> Dict[str, Any]:
        return self._rpc.call_tool(
            "gen4_ghrr_recall",
            {
                "action": "recall",
                "subject": subject,
                "relation": relation,
                "object": obj,
                "content": content,
                "top_k": top_k,
            },
        )

    def algebra_gate(self, *, key: str, text: str, update_bcm: bool = True) -> Dict[str, Any]:
        return self._rpc.call_tool(
            "gen4_algebra_gate",
            {"key": key, "text": text, "update_bcm": update_bcm},
        )

    def grounded_synthesis(
        self,
        *,
        query: str,
        evidence: List[Dict[str, Any]],
        sanctuary_sealed: bool = False,
    ) -> Dict[str, Any]:
        return self._rpc.call_tool(
            "gen4_grounded_synthesis",
            {
                "query": query,
                "evidence": evidence,
                "sanctuary_sealed": sanctuary_sealed,
            },
        )

    def close(self) -> None:
        self._rpc.close()
