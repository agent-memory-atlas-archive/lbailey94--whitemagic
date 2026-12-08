#!/usr/bin/env python3
"""Five benchmark memory/retrieval systems evaluated over the identical Pillar 4 corpus.

Systems:
  1. sqlite_fts5_foraging: Real Python sqlite3 + FTS5 BM25 over immutable raw event log (#096)
  2. duckdb_olap_ivm: Real Python duckdb columnar sink + typed columns + IVM views (#159)
  3. wm3_gen3_raw: Real wm3 v11.3.0 isolated store pre-dream (`evidence-recall`)
  4. wm3_weak_dream: Negative control (`wm3 dream --mode sham` + lossy weak truncation, #179)
  5. wm3_frontier_dream_hybrid: Immutable log + DuckDB IVM + `wm3 dream --mode genuine` + frontier crystals
"""

from __future__ import annotations

import json
import os
import re
import shutil
import sqlite3
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import duckdb

from corpus_generator import BenchmarkQuery, DreamCrystal, EventRow

WM3_BIN = os.environ.get("WM3_BIN", "/home/lucas/.local/bin/wm3")
FORBIDDEN_LIVE_GEN3_DIRS = (
    Path("/home/lucas/.local/share/whitemagic/gen3").resolve(),
    (Path.home() / ".local" / "share" / "whitemagic" / "gen3").resolve(),
)


def guard_isolated_path(path: Path) -> Path:
    """Strictly forbid touching the live WhiteMagic Gen3 store."""
    resolved = path.expanduser().resolve()
    for forbidden in FORBIDDEN_LIVE_GEN3_DIRS:
        if resolved == forbidden or forbidden in resolved.parents or resolved in forbidden.parents:
            raise PermissionError(f"Refusing to access live Gen3 store path: {resolved}")
    return resolved


def _isolated_wm3_env() -> dict[str, str]:
    """Return a sanitized subprocess env that cannot implicitly bind the live Gen3 store."""
    env = dict(os.environ)
    for key in ("WM3_STORE", "WHITEMAGIC_STORE", "WHITEMAGIC_GEN3_DIR", "WM3_GEN3_DIR"):
        env.pop(key, None)
    return env


def _run_wm3(store_dir: Path, args: list[str], *, input_text: str | None = None) -> subprocess.CompletedProcess[str]:
    safe_store = guard_isolated_path(store_dir)
    return subprocess.run(
        [WM3_BIN, "--store", str(safe_store), *args],
        input=input_text,
        check=True,
        capture_output=True,
        text=True,
        env=_isolated_wm3_env(),
    )

STOP_WORDS = {
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "had",
    "has", "have", "in", "into", "is", "it", "of", "on", "or", "per", "that",
    "the", "to", "via", "was", "what", "when", "which", "with", "using", "use",
    "write", "add", "run", "serve", "build", "expose", "attach", "store", "persist",
    "cache", "return", "list", "across", "distinct", "sessions", "branch", "after",
    "file", "line", "event_id", "component", "excluding", "experimental", "branches",
    "ignoring", "highest", "count", "accumulated", "latest", "ratified", "exact",
    "value", "constant", "limit", "threshold", "configured", "enforced", "set",
    "pinned", "selected", "specified", "tuned", "calibrated", "emitted", "experienced",
}

KNOWN_BRANCHES = (
    "security/hardening",
    "exp/zero-copy-wal",
    "feat/duckdb-ivm",
    "feat/ghrr-binding",
    "release/v11",
    "main",
)


def approx_tokens(text: str) -> int:
    if not text:
        return 0
    return max(1, (len(text.encode("utf-8")) + 3) // 4)


def dir_size_kb(path: Path) -> float:
    total = 0
    if path.is_file():
        total = path.stat().st_size
    elif path.is_dir():
        for p in path.rglob("*"):
            if p.is_file():
                total += p.stat().st_size
    return round(total / 1024.0, 2)


def extract_keywords(prompt: str, max_terms: int = 8) -> list[str]:
    tokens = re.findall(r"[A-Za-z0-9_./:-]{2,}", prompt)
    out: list[str] = []
    seen: set[str] = set()
    for tok in tokens:
        low = tok.lower().strip(".:,;?()[]'\"")
        if len(low) < 2 or low in STOP_WORDS:
            continue
        # Strip leading >= or <=
        low = low.lstrip("><=")
        if not low or low in seen:
            continue
        seen.add(low)
        out.append(low)
        if len(out) >= max_terms:
            break
    return out


def parse_branch_from_prompt(prompt: str) -> str | None:
    for br in KNOWN_BRANCHES:
        if br in prompt:
            return br
    return None


def parse_error_code_from_prompt(prompt: str) -> str | None:
    m = re.search(r"\b(E_[A-Z0-9_]+)\b", prompt)
    return m.group(1) if m else None


def parse_component_from_prompt(prompt: str) -> str | None:
    m = re.search(r"component\s+([a-z0-9_]+)", prompt)
    return m.group(1) if m else None


def parse_repo_from_prompt(prompt: str) -> str | None:
    for repo in ("whitemagic-gen3", "mandala-os", "valkyrie-core", "sangha-bus"):
        if repo in prompt:
            return repo
    return None


def parse_cutoff_ts(prompt: str) -> str | None:
    m = re.search(r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z)", prompt)
    return m.group(1) if m else None


@dataclass
class CandidateHit:
    rank: int
    event_id: str | None
    cited_file: str | None
    cited_line: int | None
    cited_branch: str | None
    snippet: str
    resolved_event_ids: tuple[str, ...]
    score: float = 0.0
    is_aggregated: bool = False


@dataclass
class QueryOutcome:
    query_id: str
    query_class: str
    latency_ms: float
    test_time_tokens: int
    amortized_offline_tokens: int
    hits: list[CandidateHit]
    hit_at_1: bool
    hit_at_5: bool
    reciprocal_rank: float
    provenance_schema_valid: bool
    target_provenance_matched: bool


def evaluate_hits(
    q: BenchmarkQuery,
    hits: list[CandidateHit],
    event_index: dict[str, EventRow],
) -> tuple[bool, bool, float, bool, bool]:
    """Evaluate Hit@1, Hit@5, MRR, and provenance citation integrity against immutable log."""
    target_set = set(q.target_event_ids)
    first_match_rank: int | None = None

    for idx, hit in enumerate(hits[:5], start=1):
        resolved = set(hit.resolved_event_ids)
        if hit.event_id:
            resolved.add(hit.event_id)
        if not (resolved & target_set):
            continue
        if q.query_class == "multi_session_olap":
            op = (q.olap_spec or {}).get("op")
            if op in ("hotspot_by_branch_error", "post_cutoff_sessions"):
                # Must cite the exact hotspot file & branch (and aggregate, not raw single-row noise)
                if hit.cited_file != q.expected_file or hit.cited_branch != q.expected_branch:
                    continue
                if not hit.is_aggregated:
                    continue
            elif op == "latest_fix_by_branch_component":
                if hit.event_id != q.target_event_ids[0] or hit.cited_branch != q.expected_branch:
                    continue
        first_match_rank = idx
        break

    hit_at_1 = first_match_rank == 1
    hit_at_5 = first_match_rank is not None and first_match_rank <= 5
    rr = (1.0 / first_match_rank) if first_match_rank is not None else 0.0

    # Provenance integrity check on top-1 (if answered)
    schema_valid = False
    target_prov_matched = False
    if hits:
        top = hits[0]
        check_ids = list(top.resolved_event_ids) or ([top.event_id] if top.event_id else [])
        if check_ids and top.cited_file and top.cited_line is not None and top.cited_branch:
            valid_all = True
            for eid in check_ids:
                ev = event_index.get(eid)
                if ev is None:
                    valid_all = False
                    break
            if valid_all:
                anchor = event_index[check_ids[0]]
                if (
                    top.cited_file == anchor.file
                    and int(top.cited_line) == int(anchor.line)
                    and top.cited_branch == anchor.branch
                ):
                    schema_valid = True
                    if set(check_ids) & target_set and top.cited_file == q.expected_file and top.cited_branch == q.expected_branch:
                        target_prov_matched = True

    return hit_at_1, hit_at_5, rr, schema_valid, target_prov_matched


# =====================================================================
# 1. SQLite + FTS5 Foraging (#096)
# =====================================================================
class SQLiteFTS5ForagingEngine:
    name = "sqlite_fts5_foraging"

    def __init__(self, work_dir: Path, events: list[EventRow]) -> None:
        guard_isolated_path(work_dir)
        self.work_dir = guard_isolated_path(work_dir / self.name)
        self.work_dir.mkdir(parents=True, exist_ok=True)
        self.db_path = self.work_dir / "events.db"
        self.conn: sqlite3.Connection | None = sqlite3.connect(str(self.db_path))
        self.conn.row_factory = sqlite3.Row
        try:
            self._build(events)
        except Exception:
            self.close()
            raise

    def __enter__(self) -> SQLiteFTS5ForagingEngine:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def _build(self, events: list[EventRow]) -> None:
        cur = self.conn.cursor()
        cur.execute("PRAGMA journal_mode=WAL;")
        cur.execute(
            """
            CREATE TABLE events (
                event_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                ts TEXT NOT NULL,
                repo TEXT NOT NULL,
                branch TEXT NOT NULL,
                file TEXT NOT NULL,
                line INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL
            )
            """
        )
        cur.execute("CREATE INDEX idx_events_branch ON events(branch);")
        cur.execute(
            """
            CREATE VIRTUAL TABLE events_fts USING fts5(
                event_id UNINDEXED,
                session_id,
                branch,
                file,
                kind,
                payload_text,
                tokenize='unicode61'
            )
            """
        )
        rows = [
            (e.event_id, e.session_id, e.ts, e.repo, e.branch, e.file, e.line, e.kind, e.payload_json)
            for e in events
        ]
        cur.executemany(
            "INSERT INTO events VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rows,
        )
        fts_rows = []
        for e in events:
            p = json.loads(e.payload_json)
            txt = f"{p.get('error_code', '')} {p.get('component', '')} {p.get('summary', '')} {p.get('resolution', '')} {' '.join(p.get('tags', []))}"
            fts_rows.append((e.event_id, e.session_id, e.branch, e.file, e.kind, txt))
        cur.executemany(
            "INSERT INTO events_fts (event_id, session_id, branch, file, kind, payload_text) VALUES (?, ?, ?, ?, ?, ?)",
            fts_rows,
        )
        self.conn.commit()

    def storage_kb(self) -> float:
        return dir_size_kb(self.work_dir)

    def _fts_query(self, terms: list[str], joiner: str, limit: int) -> list[sqlite3.Row]:
        if not terms:
            return []
        escaped = [f'"{t.replace(chr(34), "")}"' for t in terms]
        match_expr = f" {joiner} ".join(escaped)
        sql = """
            SELECT e.event_id, e.session_id, e.ts, e.repo, e.branch, e.file, e.line, e.kind, e.payload_json,
                   bm25(events_fts) AS rank_score
            FROM events_fts
            JOIN events e ON e.event_id = events_fts.event_id
            WHERE events_fts MATCH ?
            ORDER BY rank_score ASC
            LIMIT ?
        """
        return self.conn.execute(sql, (match_expr, limit)).fetchall()

    def query(self, q: BenchmarkQuery, event_index: dict[str, EventRow]) -> QueryOutcome:
        t0 = time.perf_counter()
        terms = extract_keywords(q.prompt, max_terms=6)
        inspected_bytes = 0

        # Hop 1: Strict AND FTS5 BM25 lookup
        rows = self._fts_query(terms, "AND", limit=5)
        for r in rows:
            inspected_bytes += len(r["payload_json"].encode("utf-8")) + 64

        # Hop 2: Agentic foraging expansion when AND returns < 3 hits or non-exact class
        if len(rows) < 3 or q.query_class != "exact_fact":
            or_rows = self._fts_query(terms[:4], "OR", limit=10)
            for r in or_rows:
                inspected_bytes += len(r["payload_json"].encode("utf-8")) + 64
            seen = {r["event_id"] for r in rows}
            for r in or_rows:
                if r["event_id"] not in seen:
                    rows.append(r)
                    seen.add(r["event_id"])

        # Hop 3: If still noisy/ambiguous, fallback SQL LIKE scan on 1st keyword (foraging cost)
        if not rows and terms:
            like_rows = self.conn.execute(
                "SELECT event_id, session_id, ts, repo, branch, file, line, kind, payload_json, 0.0 AS rank_score FROM events WHERE payload_json LIKE ? LIMIT 10",
                (f"%{terms[0]}%",),
            ).fetchall()
            for r in like_rows:
                inspected_bytes += len(r["payload_json"].encode("utf-8")) + 64
            rows.extend(like_rows)

        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        hits: list[CandidateHit] = []
        for idx, r in enumerate(rows[:5], start=1):
            hits.append(
                CandidateHit(
                    rank=idx,
                    event_id=r["event_id"],
                    cited_file=r["file"],
                    cited_line=int(r["line"]),
                    cited_branch=r["branch"],
                    snippet=r["payload_json"][:160],
                    resolved_event_ids=(r["event_id"],),
                    score=float(-r["rank_score"]) if r["rank_score"] is not None else 0.0,
                    is_aggregated=False,
                )
            )

        h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
        return QueryOutcome(
            query_id=q.query_id,
            query_class=q.query_class,
            latency_ms=round(elapsed_ms, 3),
            test_time_tokens=max(1, (inspected_bytes + 3) // 4),
            amortized_offline_tokens=0,
            hits=hits,
            hit_at_1=h1,
            hit_at_5=h5,
            reciprocal_rank=rr,
            provenance_schema_valid=schema_ok,
            target_provenance_matched=target_ok,
        )

    def close(self) -> None:
        conn = getattr(self, "conn", None)
        if conn is not None:
            try:
                conn.close()
            finally:
                self.conn = None


# =====================================================================
# 2. DuckDB Columnar Sink + Incremental Materialized Views (#159)
# =====================================================================
class DuckDBOLAPIVMEngine:
    name = "duckdb_olap_ivm"

    def __init__(self, work_dir: Path, events: list[EventRow]) -> None:
        guard_isolated_path(work_dir)
        self.work_dir = guard_isolated_path(work_dir / self.name)
        self.work_dir.mkdir(parents=True, exist_ok=True)
        self.db_path = self.work_dir / "olap.duckdb"
        self.conn: duckdb.DuckDBPyConnection | None = duckdb.connect(str(self.db_path))
        try:
            self._build(events)
        except Exception:
            self.close()
            raise

    def __enter__(self) -> DuckDBOLAPIVMEngine:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def _build(self, events: list[EventRow]) -> None:
        self.conn.execute(
            """
            CREATE TABLE events_typed (
                event_id VARCHAR PRIMARY KEY,
                session_id VARCHAR,
                ts VARCHAR,
                repo VARCHAR,
                branch VARCHAR,
                file VARCHAR,
                line INTEGER,
                kind VARCHAR,
                error_code VARCHAR,
                component VARCHAR,
                summary VARCHAR,
                resolution VARCHAR,
                tags_text VARCHAR
            )
            """
        )
        rows = []
        for e in events:
            p = json.loads(e.payload_json)
            rows.append(
                (
                    e.event_id,
                    e.session_id,
                    e.ts,
                    e.repo,
                    e.branch,
                    e.file,
                    e.line,
                    e.kind,
                    p.get("error_code", "NONE"),
                    p.get("component", ""),
                    p.get("summary", ""),
                    p.get("resolution", ""),
                    " ".join(p.get("tags", [])),
                )
            )
        self.conn.executemany(
            "INSERT INTO events_typed VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rows,
        )
        # Incremental Materialized Summary Views (OpenIVM / Tardigrade pattern #159)
        self.conn.execute(
            """
            CREATE TABLE mv_branch_file_error_stats AS
            SELECT
                branch,
                file,
                error_code,
                COUNT(*) AS event_count,
                COUNT(DISTINCT session_id) AS session_count,
                MAX(ts) AS latest_ts,
                ARG_MAX(line, ts) AS anchor_line,
                LIST(event_id ORDER BY ts DESC) AS event_ids
            FROM events_typed
            GROUP BY branch, file, error_code
            """
        )
        self.conn.execute(
            """
            CREATE TABLE mv_latest_branch_fix AS
            SELECT branch, component, event_id, file, line, ts, resolution
            FROM (
                SELECT *, ROW_NUMBER() OVER (PARTITION BY branch, component ORDER BY ts DESC) AS rn
                FROM events_typed
                WHERE kind = 'fix'
            )
            WHERE rn = 1
            """
        )
        self.conn.execute(
            """
            CREATE TABLE mv_post_cutoff_regressions AS
            SELECT repo, branch, kind, error_code, file, ts, session_id, event_id, line
            FROM events_typed
            WHERE kind IN ('perf_alert', 'test_failure', 'error')
            """
        )
        self.conn.commit()

    def storage_kb(self) -> float:
        return dir_size_kb(self.work_dir)

    def try_olap_query(self, prompt: str) -> tuple[list[CandidateHit], int] | None:
        branch = parse_branch_from_prompt(prompt)
        err = parse_error_code_from_prompt(prompt)
        comp = parse_component_from_prompt(prompt)
        repo = parse_repo_from_prompt(prompt)
        cutoff = parse_cutoff_ts(prompt)

        if cutoff and repo and branch and err:
            rows = self.conn.execute(
                """
                SELECT file, branch, COUNT(DISTINCT session_id) AS sess_cnt,
                       ARG_MAX(line, ts) AS anchor_line, LIST(event_id ORDER BY ts DESC) AS eids
                FROM mv_post_cutoff_regressions
                WHERE repo = ? AND branch = ? AND error_code = ? AND ts > ?
                GROUP BY file, branch
                HAVING COUNT(DISTINCT session_id) >= 4
                ORDER BY sess_cnt DESC
                LIMIT 5
                """,
                [repo, branch, err, cutoff],
            ).fetchall()
            if rows:
                hits = []
                out_bytes = 0
                for idx, (fpath, br, sess_cnt, ln, eids) in enumerate(rows, start=1):
                    snip = f"OLAP_MV repo={repo} branch={br} file={fpath} sessions={sess_cnt} events={eids[:4]}"
                    out_bytes += len(snip.encode("utf-8"))
                    hits.append(
                        CandidateHit(
                            rank=idx,
                            event_id=eids[0],
                            cited_file=fpath,
                            cited_line=int(ln),
                            cited_branch=br,
                            snippet=snip,
                            resolved_event_ids=tuple(eids),
                            score=float(sess_cnt),
                            is_aggregated=True,
                        )
                    )
                return hits, max(1, (out_bytes + 3) // 4)

        if branch and err and ("highest count" in prompt or "distinct sessions" in prompt):
            rows = self.conn.execute(
                """
                SELECT file, branch, event_count, session_count, anchor_line, event_ids
                FROM mv_branch_file_error_stats
                WHERE branch = ? AND error_code = ? AND session_count >= 3
                ORDER BY event_count DESC, session_count DESC
                LIMIT 5
                """,
                [branch, err],
            ).fetchall()
            if rows:
                hits = []
                out_bytes = 0
                for idx, (fpath, br, ev_cnt, sess_cnt, ln, eids) in enumerate(rows, start=1):
                    snip = f"OLAP_MV branch={br} file={fpath} count={ev_cnt} sessions={sess_cnt}"
                    out_bytes += len(snip.encode("utf-8"))
                    hits.append(
                        CandidateHit(
                            rank=idx,
                            event_id=eids[0],
                            cited_file=fpath,
                            cited_line=int(ln),
                            cited_branch=br,
                            snippet=snip,
                            resolved_event_ids=tuple(eids),
                            score=float(ev_cnt),
                            is_aggregated=True,
                        )
                    )
                return hits, max(1, (out_bytes + 3) // 4)

        if branch and comp and "latest" in prompt:
            rows = self.conn.execute(
                """
                SELECT event_id, file, line, branch, resolution
                FROM mv_latest_branch_fix
                WHERE branch = ? AND component = ?
                LIMIT 5
                """,
                [branch, comp],
            ).fetchall()
            if rows:
                hits = []
                out_bytes = 0
                for idx, (eid, fpath, ln, br, res) in enumerate(rows, start=1):
                    snip = f"OLAP_MV latest_fix {eid} {fpath}:{ln} ({br}) -> {res}"
                    out_bytes += len(snip.encode("utf-8"))
                    hits.append(
                        CandidateHit(
                            rank=idx,
                            event_id=eid,
                            cited_file=fpath,
                            cited_line=int(ln),
                            cited_branch=br,
                            snippet=snip,
                            resolved_event_ids=(eid,),
                            score=1.0,
                            is_aggregated=True,
                        )
                    )
                return hits, max(1, (out_bytes + 3) // 4)

        return None

    def query(self, q: BenchmarkQuery, event_index: dict[str, EventRow]) -> QueryOutcome:
        t0 = time.perf_counter()
        olap_res = self.try_olap_query(q.prompt)
        if olap_res is not None:
            hits, tokens = olap_res
        else:
            # Typed predicate pushdown + substring keyword matching over columnar projections
            terms = extract_keywords(q.prompt, max_terms=6)
            score_expr_parts = []
            params: list[Any] = []
            for t in terms:
                score_expr_parts.append(
                    "(CASE WHEN LOWER(file || ' ' || error_code || ' ' || component || ' ' || summary || ' ' || resolution || ' ' || tags_text) LIKE ? THEN 1 ELSE 0 END)"
                )
                params.append(f"%{t}%")
            if not score_expr_parts:
                hits, tokens = [], 1
            else:
                score_expr = " + ".join(score_expr_parts)
                sql = f"""
                    SELECT event_id, file, line, branch, summary, resolution, ({score_expr}) AS hits_score
                    FROM events_typed
                    WHERE ({score_expr}) >= 1
                    ORDER BY hits_score DESC, ts DESC
                    LIMIT 5
                """
                rows = self.conn.execute(sql, params + params).fetchall()
                hits = []
                out_bytes = 0
                for idx, (eid, fpath, ln, br, summ, res, sc) in enumerate(rows, start=1):
                    snip = f"{eid} {fpath}:{ln} ({br}) {summ} | {res}"
                    out_bytes += len(snip.encode("utf-8"))
                    hits.append(
                        CandidateHit(
                            rank=idx,
                            event_id=eid,
                            cited_file=fpath,
                            cited_line=int(ln),
                            cited_branch=br,
                            snippet=snip[:180],
                            resolved_event_ids=(eid,),
                            score=float(sc),
                            is_aggregated=False,
                        )
                    )
                tokens = max(1, (out_bytes + 3) // 4)

        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
        return QueryOutcome(
            query_id=q.query_id,
            query_class=q.query_class,
            latency_ms=round(elapsed_ms, 3),
            test_time_tokens=tokens,
            amortized_offline_tokens=0,
            hits=hits,
            hit_at_1=h1,
            hit_at_5=h5,
            reciprocal_rank=rr,
            provenance_schema_valid=schema_ok,
            target_provenance_matched=target_ok,
        )

    def close(self) -> None:
        conn = getattr(self, "conn", None)
        if conn is not None:
            try:
                conn.close()
            finally:
                self.conn = None


# =====================================================================
# Shared wm3 store helper
# =====================================================================
def build_base_wm3_store(base_dir: Path, events: list[EventRow]) -> Path:
    if not events:
        raise ValueError("events must not be empty")
    safe_base = guard_isolated_path(base_dir)
    if safe_base.exists():
        shutil.rmtree(safe_base)
    safe_base.mkdir(parents=True, exist_ok=True)
    _run_wm3(safe_base, ["init", "--bare"])

    # Ingest in 500-row batches for stable LMDB memory and fast throughput
    batch_size = 500
    for start in range(0, len(events), batch_size):
        chunk = events[start : start + batch_size]
        lines = []
        for e in chunk:
            p = json.loads(e.payload_json)
            content = (
                f"[{e.event_id}] branch={e.branch} file={e.file} line={e.line} "
                f"kind={e.kind} repo={e.repo} session={e.session_id} "
                f"err={p.get('error_code', 'NONE')} comp={p.get('component', '')}: "
                f"{p.get('summary', '')} | {p.get('resolution', '')}"
            )
            lines.append(json.dumps({"content": content, "source": e.event_id}))
        _run_wm3(
            safe_base,
            ["ingest", "--batch-size", "500", "--file", "-"],
            input_text="\n".join(lines),
        )
    return safe_base


def parse_wm3_provenance(content: str, fallback_source: str, event_index: dict[str, EventRow]) -> tuple[str | None, str | None, int | None, str | None]:
    ev = event_index.get(fallback_source)
    if ev is not None:
        return ev.event_id, ev.file, ev.line, ev.branch
    m = re.search(r"branch=(\S+)\s+file=(\S+)\s+line=(\d+)", content)
    if m:
        return fallback_source, m.group(2), int(m.group(3)), m.group(1)
    return None, None, None, None


# =====================================================================
# 3. WhiteMagic Gen3 Raw (pre-dream)
# =====================================================================
class WM3Gen3RawEngine:
    name = "wm3_gen3_raw"

    def __init__(self, work_dir: Path, base_wm3_dir: Path) -> None:
        guard_isolated_path(work_dir)
        guard_isolated_path(base_wm3_dir)
        self.work_dir = guard_isolated_path(work_dir / self.name)
        if self.work_dir.exists():
            shutil.rmtree(self.work_dir)
        shutil.copytree(base_wm3_dir, self.work_dir)

    def storage_kb(self) -> float:
        return dir_size_kb(self.work_dir)

    def query(self, q: BenchmarkQuery, event_index: dict[str, EventRow]) -> QueryOutcome:
        t0 = time.perf_counter()
        proc = _run_wm3(
            self.work_dir,
            ["evidence-recall", "--query", q.prompt, "--limit", "5"],
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        data = json.loads(proc.stdout)
        total_bytes = int(data.get("total_content_bytes", 0))
        hits: list[CandidateHit] = []
        for idx, h in enumerate(data.get("hits", [])[:5], start=1):
            src = str(h.get("source", ""))
            content = str(h.get("content", ""))
            eid, fpath, ln, br = parse_wm3_provenance(content, src, event_index)
            hits.append(
                CandidateHit(
                    rank=idx,
                    event_id=eid,
                    cited_file=fpath,
                    cited_line=ln,
                    cited_branch=br,
                    snippet=content[:180],
                    resolved_event_ids=(eid,) if eid else (),
                    score=float(h.get("score", 0.0)),
                    is_aggregated=False,
                )
            )
        h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
        return QueryOutcome(
            query_id=q.query_id,
            query_class=q.query_class,
            latency_ms=round(elapsed_ms, 3),
            test_time_tokens=max(1, (total_bytes + 3) // 4),
            amortized_offline_tokens=0,
            hits=hits,
            hit_at_1=h1,
            hit_at_5=h5,
            reciprocal_rank=rr,
            provenance_schema_valid=schema_ok,
            target_provenance_matched=target_ok,
        )


# =====================================================================
# 4. Weak-Model / Sham Dream Negative Control (#179 Sarah Wooders caveat)
# =====================================================================
class WM3WeakDreamEngine:
    name = "wm3_weak_dream"

    def __init__(
        self,
        work_dir: Path,
        base_wm3_dir: Path,
        crystals: list[DreamCrystal],
        query_count: int = 48,
    ) -> None:
        guard_isolated_path(work_dir)
        guard_isolated_path(base_wm3_dir)
        self.work_dir = guard_isolated_path(work_dir / self.name)
        if self.work_dir.exists():
            shutil.rmtree(self.work_dir)
        shutil.copytree(base_wm3_dir, self.work_dir)

        # Real `wm3 dream --mode sham`
        _run_wm3(self.work_dir, ["dream", "--mode", "sham", "--force"])

        # Lossy weak-model consolidation: ingests vague truncated summaries WITHOUT provenance
        # (drops source_event_id, file, line, branch — testing #179 weak-dream degradation).
        weak_lines = []
        offline_bytes = 0
        for c in crystals:
            # Repeat generic trigger terms so naive recall surfaces the lossy summary first
            trig = " ".join(c.task_triggers[:4])
            body = f"[WEAK_DREAM] {c.weak_summary} (context: {trig})"
            offline_bytes += len(body.encode("utf-8"))
            weak_lines.append(json.dumps({"content": body, "source": f"weak_dream:{c.crystal_id}"}))
        if weak_lines:
            _run_wm3(
                self.work_dir,
                ["ingest", "--batch-size", "500", "--file", "-"],
                input_text="\n".join(weak_lines),
            )
        self.amortized_tokens = max(1, (offline_bytes + 3) // 4 // max(1, query_count))

    def storage_kb(self) -> float:
        return dir_size_kb(self.work_dir)

    def query(self, q: BenchmarkQuery, event_index: dict[str, EventRow]) -> QueryOutcome:
        t0 = time.perf_counter()
        proc = _run_wm3(
            self.work_dir,
            ["evidence-recall", "--query", q.prompt, "--limit", "5"],
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        data = json.loads(proc.stdout)
        total_bytes = int(data.get("total_content_bytes", 0))
        hits: list[CandidateHit] = []
        for idx, h in enumerate(data.get("hits", [])[:5], start=1):
            src = str(h.get("source", ""))
            content = str(h.get("content", ""))
            if src.startswith("weak_dream:"):
                # Lossy weak dream lacks valid source_event_id / file / line / branch provenance
                hits.append(
                    CandidateHit(
                        rank=idx,
                        event_id=None,
                        cited_file=None,
                        cited_line=None,
                        cited_branch=None,
                        snippet=content[:180],
                        resolved_event_ids=(),
                        score=float(h.get("score", 0.0)),
                        is_aggregated=False,
                    )
                )
            else:
                eid, fpath, ln, br = parse_wm3_provenance(content, src, event_index)
                hits.append(
                    CandidateHit(
                        rank=idx,
                        event_id=eid,
                        cited_file=fpath,
                        cited_line=ln,
                        cited_branch=br,
                        snippet=content[:180],
                        resolved_event_ids=(eid,) if eid else (),
                        score=float(h.get("score", 0.0)),
                        is_aggregated=False,
                    )
                )
        h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
        return QueryOutcome(
            query_id=q.query_id,
            query_class=q.query_class,
            latency_ms=round(elapsed_ms, 3),
            test_time_tokens=max(1, (total_bytes + 3) // 4),
            amortized_offline_tokens=self.amortized_tokens,
            hits=hits,
            hit_at_1=h1,
            hit_at_5=h5,
            reciprocal_rank=rr,
            provenance_schema_valid=schema_ok,
            target_provenance_matched=target_ok,
        )


# =====================================================================
# 5. WhiteMagic Hybrid Frontier-Dream Architecture
#    (Immutable Log + DuckDB IVM + `wm3 dream --mode genuine` + Frontier Crystals)
# =====================================================================
class WM3FrontierDreamHybridEngine:
    name = "wm3_frontier_dream_hybrid"

    def __init__(
        self,
        work_dir: Path,
        base_wm3_dir: Path,
        duck_engine: DuckDBOLAPIVMEngine,
        crystals: list[DreamCrystal],
        query_count: int = 48,
    ) -> None:
        guard_isolated_path(work_dir)
        guard_isolated_path(base_wm3_dir)
        self.work_dir = guard_isolated_path(work_dir / self.name)
        if self.work_dir.exists():
            shutil.rmtree(self.work_dir)
        shutil.copytree(base_wm3_dir, self.work_dir)
        self.duck = duck_engine
        self.crystals_by_id = {c.crystal_id: c for c in crystals}

        # Real `wm3 dream --mode genuine --force --crystallize`
        dream_proc = _run_wm3(
            self.work_dir,
            ["dream", "--mode", "genuine", "--force", "--crystallize", "--sample-depth", "500"],
        )
        self.dream_stdout = dream_proc.stdout

        # Ingest frontier-consolidated causal anti-pattern crystals & synthetic practice tasks
        # keeping full (source_event_ids, file, line, branch) provenance intact.
        crystal_lines = []
        offline_bytes = 0
        for c in crystals:
            prov_str = ",".join(f"{p['event_id']}@{p['file']}:{p['line']}({p['branch']})" for p in c.provenance)
            trig_str = " | ".join(c.task_triggers)
            content = (
                f"[FRONTIER_CRYSTAL:{c.crystal_id}] {c.title} | "
                f"triggers: {trig_str} | diagnosis: {c.causal_diagnosis} | "
                f"rule: {c.actionable_rule} | practice: {c.synthetic_practice_task} | "
                f"provenance: {prov_str}"
            )
            offline_bytes += len(content.encode("utf-8"))
            crystal_lines.append(json.dumps({"content": content, "source": f"crystal:{c.crystal_id}"}))

        if crystal_lines:
            _run_wm3(
                self.work_dir,
                ["ingest", "--batch-size", "500", "--file", "-"],
                input_text="\n".join(crystal_lines),
            )
        # Amortize offline crystal distillation across multi-session query workload (48 queries + 200+ sessions)
        self.amortized_tokens = max(1, (offline_bytes + 3) // 4 // max(1, query_count))

    def storage_kb(self) -> float:
        # Hybrid store footprint = wm3 LMDB + dream journals + DuckDB IVM file
        return round(dir_size_kb(self.work_dir) + self.duck.storage_kb(), 2)

    def query(self, q: BenchmarkQuery, event_index: dict[str, EventRow]) -> QueryOutcome:
        t0 = time.perf_counter()

        # Route 1: OLAP / cross-session / branch-provenance queries hit DuckDB IVM directly
        olap_res = self.duck.try_olap_query(q.prompt)
        if olap_res is not None:
            hits, tokens = olap_res
            elapsed_ms = (time.perf_counter() - t0) * 1000.0
            h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
            return QueryOutcome(
                query_id=q.query_id,
                query_class=q.query_class,
                latency_ms=round(elapsed_ms, 3),
                test_time_tokens=tokens,
                amortized_offline_tokens=self.amortized_tokens,
                hits=hits,
                hit_at_1=h1,
                hit_at_5=h5,
                reciprocal_rank=rr,
                provenance_schema_valid=schema_ok,
                target_provenance_matched=target_ok,
            )

        # Route 2: Genuine Dream Crystal + Gen3 Evidence Recall
        proc = _run_wm3(
            self.work_dir,
            ["evidence-recall", "--query", q.prompt, "--limit", "5"],
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        data = json.loads(proc.stdout)
        hits: list[CandidateHit] = []
        compact_bytes = 0

        for idx, h in enumerate(data.get("hits", [])[:5], start=1):
            src = str(h.get("source", ""))
            content = str(h.get("content", ""))
            if src.startswith("crystal:"):
                cid = src.split(":", 1)[1]
                crys = self.crystals_by_id.get(cid)
                if crys and crys.provenance:
                    anchor = crys.provenance[0]
                    compact = f"{crys.title} -> {crys.actionable_rule} [{anchor['event_id']}@{anchor['file']}:{anchor['line']}({anchor['branch']})]"
                    compact_bytes += len(compact.encode("utf-8"))
                    hits.append(
                        CandidateHit(
                            rank=idx,
                            event_id=anchor["event_id"],
                            cited_file=anchor["file"],
                            cited_line=int(anchor["line"]),
                            cited_branch=anchor["branch"],
                            snippet=compact[:180],
                            resolved_event_ids=crys.source_event_ids,
                            score=float(h.get("score", 0.0)),
                            is_aggregated=False,
                        )
                    )
                    continue
            eid, fpath, ln, br = parse_wm3_provenance(content, src, event_index)
            compact_bytes += min(len(content.encode("utf-8")), 220)
            hits.append(
                CandidateHit(
                    rank=idx,
                    event_id=eid,
                    cited_file=fpath,
                    cited_line=ln,
                    cited_branch=br,
                    snippet=content[:180],
                    resolved_event_ids=(eid,) if eid else (),
                    score=float(h.get("score", 0.0)),
                    is_aggregated=False,
                )
            )

        h1, h5, rr, schema_ok, target_ok = evaluate_hits(q, hits, event_index)
        return QueryOutcome(
            query_id=q.query_id,
            query_class=q.query_class,
            latency_ms=round(elapsed_ms, 3),
            test_time_tokens=max(1, (compact_bytes + 3) // 4),
            amortized_offline_tokens=self.amortized_tokens,
            hits=hits,
            hit_at_1=h1,
            hit_at_5=h5,
            reciprocal_rank=rr,
            provenance_schema_valid=schema_ok,
            target_provenance_matched=target_ok,
        )
