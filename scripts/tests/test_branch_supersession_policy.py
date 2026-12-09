"""Tests for scripts/branch_supersession_policy.py (#191)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, Dict, List, Optional

SCRIPTS_DIR = Path(__file__).resolve().parents[1]
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

from branch_supersession_policy import (  # noqa: E402
    FORBIDDEN_GLOBAL_GEN3_STORE,
    BranchContext,
    BranchSupersessionPolicy,
    BranchTag,
    LiveBranchForager,
    Wm3BranchClient,
    _assert_isolated_store,
    extract_branch_tag,
)


class _InMemoryBranchBackend:
    """Deterministic in-memory mock backend matching BranchStoreBackend."""

    def __init__(self) -> None:
        self._next_rec = 1
        self._next_ass = 1
        self.records: Dict[int, str] = {}
        self.assertions: List[Dict[str, Any]] = []
        self.superseded_assertions: set[int] = set()
        self.evidence_calls: List[Dict[str, Any]] = []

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
        rid = self._next_rec
        aid = self._next_ass
        self._next_rec += 1
        self._next_ass += 1
        self.records[rid] = content
        self.assertions.append(
            {
                "record_id": rid,
                "assertion_id": aid,
                "namespace": namespace,
                "subject": subject,
                "predicate": predicate,
                "source_id": source_id,
                "value": value,
                "valid_from": valid_from_rfc3339,
            }
        )
        return {"record_id": rid, "assertion_id": aid}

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
        self.superseded_assertions.add(prior_assertion_id)
        return self.create_and_assert(
            namespace=namespace,
            subject=subject,
            predicate=predicate,
            source_id=source_id,
            content=new_content,
            value=new_value,
            valid_from_rfc3339=valid_from_rfc3339,
        )

    def temporal_query(
        self,
        *,
        mode: str,
        namespace: str,
        subject: str,
        predicate: Optional[str] = None,
    ) -> Dict[str, Any]:
        active = [
            a
            for a in self.assertions
            if a["namespace"] == namespace
            and a["subject"] == subject
            and (predicate is None or a["predicate"] == predicate)
            and a["assertion_id"] not in self.superseded_assertions
        ]
        if not active:
            return {"groups": []}
        return {"groups": [{"predicate": predicate or "", "evidence": [active[-1]]}]}

    def recall_evidence(
        self,
        query: str,
        *,
        limit: int = 5,
        branch: Optional[str] = None,
        commit: Optional[str] = None,
        historical: bool = False,
    ) -> Dict[str, Any]:
        self.evidence_calls.append(
            {
                "query": query,
                "limit": limit,
                "branch": branch,
                "commit": commit,
                "historical": historical,
            }
        )
        hits = [
            {"id": rid, "record_id": rid, "content": content, "score": 1.0 - idx * 0.1, "rank": idx + 1}
            for idx, (rid, content) in enumerate(self.records.items())
        ]
        return {"hits": hits[:limit], "needs_reforage": False}


def _run_assert_isolated_store_refuses_global_gen3(tc: unittest.TestCase, tmp_path: Path) -> None:
    with tc.assertRaisesRegex(RuntimeError, "Refusing to mutate global Gen3 store"):
        _assert_isolated_store(FORBIDDEN_GLOBAL_GEN3_STORE)
    with tc.assertRaisesRegex(RuntimeError, "Refusing to mutate global Gen3 store"):
        Wm3BranchClient(FORBIDDEN_GLOBAL_GEN3_STORE / "sub")
    _assert_isolated_store(tmp_path / "isolated_store")


def _run_extract_branch_tag_json_and_kv() -> None:
    assert extract_branch_tag('{"branch": "main", "commit": "abc1234"}') == BranchTag(
        branch="main", commit="abc1234"
    )
    assert extract_branch_tag("scenario=x branch=feat/v2 commit=deadbeef spec=y") == BranchTag(
        branch="feat/v2", commit="deadbeef"
    )
    assert extract_branch_tag("plain unscoped content") == BranchTag()


def _run_git_rev_parse_branch_context(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-b", "main", str(repo)], check=True, capture_output=True)
    subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@example.com"], check=True)
    subprocess.run(["git", "-C", str(repo), "config", "user.name", "Tester"], check=True)
    (repo / "api.py").write_text("VALUE = 1\n")
    subprocess.run(["git", "-C", str(repo), "add", "api.py"], check=True)
    subprocess.run(["git", "-C", str(repo), "commit", "-m", "init"], check=True, capture_output=True)

    ctx_main = BranchContext.from_git(repo)
    assert ctx_main.branch == "main"
    assert len(ctx_main.commit) >= 7

    subprocess.run(["git", "-C", str(repo), "checkout", "-b", "feat/v2"], check=True, capture_output=True)
    (repo / "api.py").write_text("VALUE = 2\n")
    subprocess.run(["git", "-C", str(repo), "add", "api.py"], check=True)
    subprocess.run(["git", "-C", str(repo), "commit", "-m", "v2"], check=True, capture_output=True)

    ctx_feat = BranchContext.from_git(repo)
    assert ctx_feat.branch == "feat/v2"
    assert ctx_feat.commit != ctx_main.commit


def _run_forager_detects_branch_switch_reforages_and_supersedes(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-b", "main", str(repo)], check=True, capture_output=True)
    subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@example.com"], check=True)
    subprocess.run(["git", "-C", str(repo), "config", "user.name", "Tester"], check=True)
    (repo / "contract.txt").write_text("v1")
    subprocess.run(["git", "-C", str(repo), "add", "contract.txt"], check=True)
    subprocess.run(["git", "-C", str(repo), "commit", "-m", "v1"], check=True, capture_output=True)

    backend = _InMemoryBranchBackend()
    forager = LiveBranchForager(backend, repo_root=repo)

    calls: List[str] = []

    def discover(ctx: BranchContext) -> Dict[str, Any]:
        calls.append(ctx.branch)
        return {"contract": (repo / "contract.txt").read_text().strip()}

    # Turn 1 on main: cold miss -> discovers & records main contract.
    out1 = forager.resolve_live_fact(
        namespace="repo",
        subject="api_contract",
        predicate="live_api",
        source_id="git:repo",
        query="api_contract",
        reforage_fn=discover,
        valid_from_rfc3339="2026-12-08T10:00:00Z",
    )
    assert out1.reforged is True
    assert out1.value["branch"] == "main"
    assert out1.value["data"] == {"contract": "v1"}
    assert calls == ["main"]

    # Turn 2 still on main: cache hit, no re-forage!
    out2 = forager.resolve_live_fact(
        namespace="repo",
        subject="api_contract",
        predicate="live_api",
        source_id="git:repo",
        query="api_contract",
        reforage_fn=discover,
    )
    assert out2.reforged is False
    assert out2.value["data"] == {"contract": "v1"}
    assert calls == ["main"]

    # Switch to feat/v2 and update file.
    subprocess.run(["git", "-C", str(repo), "checkout", "-b", "feat/v2"], check=True, capture_output=True)
    (repo / "contract.txt").write_text("v2")
    subprocess.run(["git", "-C", str(repo), "add", "contract.txt"], check=True)
    subprocess.run(["git", "-C", str(repo), "commit", "-m", "v2"], check=True, capture_output=True)

    # Turn 3 after branch switch: detects mismatch, forces re-forage, supersedes prior record!
    out3 = forager.resolve_live_fact(
        namespace="repo",
        subject="api_contract",
        predicate="live_api",
        source_id="git:repo",
        query="api_contract",
        reforage_fn=discover,
        valid_from_rfc3339="2026-12-08T11:00:00Z",
    )
    assert out3.reforged is True
    assert out3.superseded_prior_record_id == out1.new_record_id
    assert out3.value["branch"] == "feat/v2"
    assert out3.value["data"] == {"contract": "v2"}
    assert calls == ["main", "feat/v2"]

    # Turn 4 on feat/v2: serves superseded v2 record without re-foraging!
    out4 = forager.resolve_live_fact(
        namespace="repo",
        subject="api_contract",
        predicate="live_api",
        source_id="git:repo",
        query="api_contract",
        reforage_fn=discover,
    )
    assert out4.reforged is False
    assert out4.value["data"] == {"contract": "v2"}
    assert calls == ["main", "feat/v2"]


def _run_policy_demotes_stale_evidence_hits_and_flags_reforage() -> None:
    policy = BranchSupersessionPolicy()
    ctx = BranchContext(branch="feat/v2", commit="2222222")
    bundle = {
        "hits": [
            {"id": 1, "record_id": 1, "content": "api branch=main commit=1111111 v1", "score": 0.9, "rank": 1},
            {"id": 2, "record_id": 2, "content": "api branch=feat/v2 commit=2222222 v2", "score": 0.6, "rank": 2},
        ]
    }
    ev = policy.evaluate_evidence_hits(ctx, bundle)
    assert ev.needs_reforage is False
    assert ev.status == "current"
    assert ev.filtered_hits[0]["record_id"] == 2
    assert ev.filtered_hits[0]["rank"] == 1
    assert ev.stale_record_ids == [1]

    # When only stale hit exists, policy flags needs_reforage=True
    stale_only = policy.evaluate_evidence_hits(
        ctx,
        {"hits": [bundle["hits"][0]]},
    )
    assert stale_only.needs_reforage is True
    assert stale_only.status == "stale_mismatch"


class BranchSupersessionPolicyTests(unittest.TestCase):
    def test_assert_isolated_store_refuses_global_gen3(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_assert_isolated_store_refuses_global_gen3(self, Path(td))

    def test_extract_branch_tag_json_and_kv(self) -> None:
        _run_extract_branch_tag_json_and_kv()

    def test_git_rev_parse_branch_context(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_git_rev_parse_branch_context(Path(td))

    def test_forager_detects_branch_switch_reforages_and_supersedes(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_forager_detects_branch_switch_reforages_and_supersedes(Path(td))

    def test_policy_demotes_stale_evidence_hits_and_flags_reforage(self) -> None:
        _run_policy_demotes_stale_evidence_hits_and_flags_reforage()


if __name__ == "__main__":
    unittest.main()
