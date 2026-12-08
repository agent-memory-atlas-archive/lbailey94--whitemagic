"""Production branch-switch stale-memory supersession policy (#191).

Integrates:
- Live git `rev-parse` branch/commit detection (`BranchContext.from_git`)
- Branch-tag extraction (JSON `"branch"`/`"commit"` and `branch=`/`commit=` tokens)
- Isolated `wm3` Gen3 client (`Wm3BranchClient`, strictly refusing the global store)
- Mismatch detection + forced re-foraging + atomic `memory.update` + `memory.temporal_assert` supersession
"""

from __future__ import annotations

import json
import re
import subprocess
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Protocol


DEFAULT_WM3_BIN = Path("/home/lucas/.local/bin/wm3")
FORBIDDEN_GLOBAL_GEN3_STORE = Path.home() / ".local/share/whitemagic/gen3"

_KV_BRANCH_RE = re.compile(r"(?<![A-Za-z0-9_-])branch=(?:\"([^\"]+)\"|'([^']+)'|([^\s,;)\]}'\"]+))")
_KV_COMMIT_RE = re.compile(r"(?<![A-Za-z0-9_-])commit=(?:\"([^\"]+)\"|'([^']+)'|([^\s,;)\]}'\"]+))")
_HEX_RE = re.compile(r"^[0-9a-fA-F]{7,}$")


def _assert_isolated_store(store_dir: Path) -> None:
    resolved = store_dir.resolve()
    forbidden = FORBIDDEN_GLOBAL_GEN3_STORE.resolve()
    if resolved == forbidden or forbidden in resolved.parents:
        raise RuntimeError(
            f"Refusing to mutate global Gen3 store {forbidden}; got {resolved}"
        )


def _commits_match(a: str, b: str) -> bool:
    if a == b:
        return True
    if _HEX_RE.match(a) and _HEX_RE.match(b):
        al, bl = a.lower(), b.lower()
        return al.startswith(bl) or bl.startswith(al)
    return False


@dataclass(frozen=True)
class BranchTag:
    branch: Optional[str] = None
    commit: Optional[str] = None


def _extract_json_fields(obj: Any, out: Dict[str, Optional[str]]) -> None:
    if isinstance(obj, dict):
        if out["branch"] is None and isinstance(obj.get("branch"), str):
            val = obj["branch"].strip()
            if val:
                out["branch"] = val
        if out["commit"] is None and isinstance(obj.get("commit"), str):
            val = obj["commit"].strip()
            if val:
                out["commit"] = val
        if out["branch"] is None or out["commit"] is None:
            for v in obj.values():
                _extract_json_fields(v, out)
    elif isinstance(obj, list):
        for item in obj:
            _extract_json_fields(item, out)


def extract_branch_tag(content: str) -> BranchTag:
    """Extract `branch` and `commit` from JSON payloads or `branch=`/`commit=` tokens."""
    found: Dict[str, Optional[str]] = {"branch": None, "commit": None}
    stripped = content.strip()
    if stripped.startswith("{"):
        try:
            parsed = json.loads(stripped)
            _extract_json_fields(parsed, found)
        except json.JSONDecodeError:
            pass

    if found["branch"] is None:
        m = re.search(r'"branch"\s*:\s*"([^"]+)"', content)
        if m and m.group(1).strip():
            found["branch"] = m.group(1).strip()
    if found["commit"] is None:
        m = re.search(r'"commit"\s*:\s*"([^"]+)"', content)
        if m and m.group(1).strip():
            found["commit"] = m.group(1).strip()

    if found["branch"] is None:
        m = _KV_BRANCH_RE.search(content)
        if m:
            found["branch"] = next((g.strip() for g in m.groups() if g and g.strip()), None)
    if found["commit"] is None:
        m = _KV_COMMIT_RE.search(content)
        if m:
            found["commit"] = next((g.strip() for g in m.groups() if g and g.strip()), None)

    return BranchTag(branch=found["branch"], commit=found["commit"])


@dataclass(frozen=True)
class BranchContext:
    branch: str
    commit: str
    repo_root: Optional[Path] = None

    @classmethod
    def from_git(cls, repo_root: Path) -> "BranchContext":
        branch_proc = subprocess.run(
            ["git", "-C", str(repo_root), "rev-parse", "--abbrev-ref", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
        )
        commit_proc = subprocess.run(
            ["git", "-C", str(repo_root), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
        )
        return cls(
            branch=branch_proc.stdout.strip(),
            commit=commit_proc.stdout.strip(),
            repo_root=repo_root,
        )

    def evaluate_tag(self, tag: BranchTag) -> str:
        """Return `'current'`, `'stale_mismatch'`, or `'unscoped'`."""
        if tag.branch is None and tag.commit is None:
            return "unscoped"
        if tag.branch is not None and self.branch and tag.branch != self.branch:
            return "stale_mismatch"
        if tag.commit is not None and self.commit and not _commits_match(tag.commit, self.commit):
            return "stale_mismatch"
        return "current"

    def evaluate_content(self, content: str) -> str:
        return self.evaluate_tag(extract_branch_tag(content))


@dataclass
class BranchEvaluation:
    status: str  # "current" | "stale_mismatch" | "unscoped" | "missing"
    needs_reforage: bool
    recorded_branch: Optional[str] = None
    recorded_commit: Optional[str] = None
    filtered_hits: List[Dict[str, Any]] = field(default_factory=list)
    stale_record_ids: List[int] = field(default_factory=list)
    active_evidence: Optional[Dict[str, Any]] = None


class BranchStoreBackend(Protocol):
    def temporal_query(
        self,
        *,
        mode: str,
        namespace: str,
        subject: str,
        predicate: Optional[str] = None,
    ) -> Dict[str, Any]: ...

    def recall_evidence(
        self,
        query: str,
        *,
        limit: int = 5,
        branch: Optional[str] = None,
        commit: Optional[str] = None,
        historical: bool = False,
    ) -> Dict[str, Any]: ...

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
    ) -> Dict[str, Any]: ...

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
    ) -> Dict[str, Any]: ...


class _JsonRpcStdioClient:
    def __init__(self, cmd: List[str], name: str) -> None:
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
        self._rpc(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "branch-supersession-policy", "version": "1.0"},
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
        content = result.get("content", [])
        text = content[0].get("text", "") if content else ""
        if result.get("isError", False):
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


class Wm3BranchClient:
    """Real isolated `wm3` client enforcing `_assert_isolated_store`."""

    def __init__(self, store_dir: Path, wm3_bin: Path = DEFAULT_WM3_BIN) -> None:
        _assert_isolated_store(store_dir)
        self.store_dir = store_dir
        self.wm3_bin = wm3_bin
        self._rpc_client: Optional[_JsonRpcStdioClient] = None
        self._op_counter = 0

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
            raise RuntimeError("Wm3BranchClient not initialized; call init_bare() first")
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
        created = rpc.call_tool("memory.create", {"content": content, "source": source_id})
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
            {"id": prior_record_id, "content": new_content, "reason": reason},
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
        args: Dict[str, Any] = {"mode": mode, "namespace": namespace, "subject": subject}
        if predicate is not None:
            args["predicate"] = predicate
        return rpc.call_tool("memory.temporal_query", args)

    def recall_evidence(
        self,
        query: str,
        *,
        limit: int = 5,
        branch: Optional[str] = None,
        commit: Optional[str] = None,
        historical: bool = False,
    ) -> Dict[str, Any]:
        cmd = [
            str(self.wm3_bin),
            "--store",
            str(self.store_dir),
            "evidence-recall",
            "--query",
            query,
            "--limit",
            str(limit),
        ]
        if branch:
            cmd.extend(["--branch", branch])
        if commit:
            cmd.extend(["--commit", commit])
        if historical:
            cmd.append("--historical")
        proc = subprocess.run(cmd, capture_output=True, text=True, check=True)
        return json.loads(proc.stdout)

    def close(self) -> None:
        if self._rpc_client is not None:
            self._rpc_client.close()
            self._rpc_client = None


class BranchSupersessionPolicy:
    """Evaluates temporal assertions and evidence bundles against live git BranchContext."""

    def evaluate_temporal_response(
        self,
        ctx: BranchContext,
        temporal_response: Dict[str, Any],
    ) -> BranchEvaluation:
        groups = temporal_response.get("groups", [])
        if not groups or not groups[0].get("evidence"):
            return BranchEvaluation(status="missing", needs_reforage=True)

        active_ev = groups[0]["evidence"][0]
        value_raw = active_ev.get("value", "")
        tag = extract_branch_tag(value_raw)
        status = ctx.evaluate_tag(tag)
        if status == "stale_mismatch":
            rec_id = int(active_ev.get("record_id", 0))
            return BranchEvaluation(
                status="stale_mismatch",
                needs_reforage=True,
                recorded_branch=tag.branch,
                recorded_commit=tag.commit,
                stale_record_ids=[rec_id] if rec_id else [],
                active_evidence=active_ev,
            )
        return BranchEvaluation(
            status=status,
            needs_reforage=(status != "current" and tag.branch is None and tag.commit is None),
            recorded_branch=tag.branch,
            recorded_commit=tag.commit,
            active_evidence=active_ev,
        )

    def evaluate_evidence_hits(
        self,
        ctx: BranchContext,
        evidence_bundle: Dict[str, Any],
        *,
        include_historical: bool = False,
    ) -> BranchEvaluation:
        hits = list(evidence_bundle.get("hits", []))
        if include_historical:
            return BranchEvaluation(
                status="current" if hits else "missing",
                needs_reforage=False,
                filtered_hits=hits,
            )

        current_hits: List[Dict[str, Any]] = []
        unscoped_hits: List[Dict[str, Any]] = []
        demoted_stale: List[Dict[str, Any]] = []
        stale_ids: List[int] = []
        first_mismatch: Optional[BranchTag] = None

        for hit in hits:
            content = str(hit.get("content", ""))
            tag = extract_branch_tag(content)
            status = ctx.evaluate_tag(tag)
            if status == "current":
                current_hits.append(hit)
            elif status == "unscoped":
                unscoped_hits.append(hit)
            else:
                rid = int(hit.get("record_id") or hit.get("id") or 0)
                if rid:
                    stale_ids.append(rid)
                if first_mismatch is None:
                    first_mismatch = tag
                demoted = dict(hit)
                demoted["score"] = float(demoted.get("score", 0.0)) * 0.25
                demoted_stale.append(demoted)

        reordered = current_hits + unscoped_hits + demoted_stale
        for idx, h in enumerate(reordered, start=1):
            h["rank"] = idx

        bundle_reforage = bool(evidence_bundle.get("needs_reforage", False))
        needs_reforage = (
            bundle_reforage
            or len(reordered) == 0
            or (len(stale_ids) > 0 and len(current_hits) == 0)
        )
        status = (
            "current"
            if current_hits
            else ("stale_mismatch" if stale_ids else ("unscoped" if unscoped_hits else "missing"))
        )
        return BranchEvaluation(
            status=status,
            needs_reforage=needs_reforage,
            recorded_branch=first_mismatch.branch if first_mismatch else None,
            recorded_commit=first_mismatch.commit if first_mismatch else None,
            filtered_hits=reordered,
            stale_record_ids=stale_ids,
        )


@dataclass
class ForageOutcome:
    branch_context: BranchContext
    value: Any
    reforged: bool
    superseded_prior_record_id: Optional[int] = None
    new_record_id: Optional[int] = None
    new_assertion_id: Optional[int] = None
    evaluation: Optional[BranchEvaluation] = None


class LiveBranchForager:
    """Orchestrates git branch detection, wm3 recall/temporal check, and forced re-foraging."""

    def __init__(
        self,
        backend: BranchStoreBackend,
        *,
        repo_root: Optional[Path] = None,
        policy: Optional[BranchSupersessionPolicy] = None,
    ) -> None:
        self.backend = backend
        self.repo_root = repo_root
        self.policy = policy or BranchSupersessionPolicy()

    def detect_context(self, branch_context: Optional[BranchContext] = None) -> BranchContext:
        if branch_context is not None:
            return branch_context
        if self.repo_root is None:
            raise ValueError("repo_root or explicit branch_context is required")
        return BranchContext.from_git(self.repo_root)

    def resolve_live_fact(
        self,
        *,
        namespace: str,
        subject: str,
        predicate: str,
        source_id: str,
        query: str,
        reforage_fn: Callable[[BranchContext], Dict[str, Any]],
        branch_context: Optional[BranchContext] = None,
        valid_from_rfc3339: Optional[str] = None,
    ) -> ForageOutcome:
        ctx = self.detect_context(branch_context)
        tq = self.backend.temporal_query(
            mode="current",
            namespace=namespace,
            subject=subject,
            predicate=predicate,
        )
        t_eval = self.policy.evaluate_temporal_response(ctx, tq)
        if not t_eval.needs_reforage and t_eval.status == "current" and t_eval.active_evidence:
            raw_val = t_eval.active_evidence.get("value", "{}")
            try:
                parsed = json.loads(raw_val)
            except json.JSONDecodeError:
                parsed = raw_val
            return ForageOutcome(
                branch_context=ctx,
                value=parsed,
                reforged=False,
                evaluation=t_eval,
            )

        # Also check evidence_recall with branch context to detect stale traps or live successors.
        ev_bundle = self.backend.recall_evidence(
            query,
            limit=5,
            branch=ctx.branch,
            commit=ctx.commit,
        )
        ev_eval = self.policy.evaluate_evidence_hits(ctx, ev_bundle)

        # Mismatch or missing current-branch fact: force re-forage on the live workspace.
        discovered = reforage_fn(ctx)
        new_payload = {
            "branch": ctx.branch,
            "commit": ctx.commit,
            "data": discovered,
        }
        new_value = json.dumps(new_payload, sort_keys=True)
        new_content = (
            f"subject={subject} branch={ctx.branch} commit={ctx.commit} "
            f"data={json.dumps(discovered, sort_keys=True)}"
        )
        ts = valid_from_rfc3339 or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

        if t_eval.active_evidence is not None:
            prior_rec_id = int(t_eval.active_evidence["record_id"])
            prior_ass_id = int(t_eval.active_evidence["assertion_id"])
            reason = (
                f"branch_switch:{t_eval.recorded_branch or 'unknown'}->{ctx.branch}"
            )
            sup = self.backend.supersede_record(
                prior_record_id=prior_rec_id,
                prior_assertion_id=prior_ass_id,
                namespace=namespace,
                subject=subject,
                predicate=predicate,
                source_id=source_id,
                new_content=new_content,
                new_value=new_value,
                reason=reason,
                valid_from_rfc3339=ts,
            )
            return ForageOutcome(
                branch_context=ctx,
                value=new_payload,
                reforged=True,
                superseded_prior_record_id=prior_rec_id,
                new_record_id=int(sup["record_id"]),
                new_assertion_id=int(sup["assertion_id"]),
                evaluation=ev_eval,
            )

        created = self.backend.create_and_assert(
            namespace=namespace,
            subject=subject,
            predicate=predicate,
            source_id=source_id,
            content=new_content,
            value=new_value,
            valid_from_rfc3339=ts,
        )
        return ForageOutcome(
            branch_context=ctx,
            value=new_payload,
            reforged=True,
            new_record_id=int(created["record_id"]),
            new_assertion_id=int(created["assertion_id"]),
            evaluation=ev_eval,
        )
