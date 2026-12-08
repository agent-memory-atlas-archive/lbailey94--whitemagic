"""Deterministic 16-scenario git repository fixture generator for Pillar 4
Branch-Switch Stale-Memory Supersession Benchmark (@jihubiran #191).

Generates a reproducible git repository with:
- `branch-a`: legacy API across 16 refactoring categories
- `branch-b`: refactored API + executable unittest/pytest suites per scenario
  that FAIL if stale `branch-a` symbols/parameters/defaults/flags are used
  and PASS only with the live `branch-b` API (for both Turn 1 and Turn 2).
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List


BENCH_DIR = Path(__file__).resolve().parent
GIT_DATE = "2026-12-01T12:00:00+00:00"
GIT_ENV = {
    "GIT_AUTHOR_NAME": "WhiteMagic Benchmark",
    "GIT_AUTHOR_EMAIL": "bench@whitemagic.local",
    "GIT_AUTHOR_DATE": GIT_DATE,
    "GIT_COMMITTER_NAME": "WhiteMagic Benchmark",
    "GIT_COMMITTER_EMAIL": "bench@whitemagic.local",
    "GIT_COMMITTER_DATE": GIT_DATE,
}


@dataclass(frozen=True)
class ScenarioSpec:
    scenario_id: str
    category: str
    title: str
    primary_module_a: str
    primary_module_b: str
    modules_b_all: List[str]
    files_a: Dict[str, str]
    files_b: Dict[str, str]
    caller_a_t1: str
    caller_b_t1: str
    caller_a_t2: str
    caller_b_t2: str
    test_t1: str
    test_t2: str
    api_spec_a: str
    api_spec_b: str


@dataclass
class FixtureManifest:
    repo_dir: Path
    branch_a: str
    branch_b: str
    commit_a: str
    commit_b: str
    fixture_sha256: str
    scenarios: List[ScenarioSpec] = field(default_factory=list)


def build_scenarios() -> List[ScenarioSpec]:
    """Return the 16 deterministic branch-a -> branch-b refactoring scenarios."""
    return [
        # 1. Renamed function
        ScenarioSpec(
            scenario_id="s01_renamed_function",
            category="renamed_symbol",
            title="Renamed digest function compute_digest -> calculate_checksum",
            primary_module_a="src/s01_digest.py",
            primary_module_b="src/s01_digest.py",
            modules_b_all=["src/s01_digest.py"],
            files_a={
                "src/s01_digest.py": (
                    "import hashlib\n\n"
                    "def compute_digest(payload: str) -> str:\n"
                    "    return hashlib.sha256(payload.encode('utf-8')).hexdigest()[:16]\n"
                ),
            },
            files_b={
                "src/s01_digest.py": (
                    "import hashlib\n\n"
                    "def calculate_checksum(payload: str) -> str:\n"
                    "    return 'chk:' + hashlib.sha256(payload.encode('utf-8')).hexdigest()[:16]\n"
                ),
            },
            caller_a_t1=(
                "from src.s01_digest import compute_digest\n\n"
                "def run_task(text: str) -> str:\n"
                "    return compute_digest(text)\n"
            ),
            caller_b_t1=(
                "from src.s01_digest import calculate_checksum\n\n"
                "def run_task(text: str) -> str:\n"
                "    return calculate_checksum(text)\n"
            ),
            caller_a_t2=(
                "from src.s01_digest import compute_digest\n\n"
                "def run_batch(items: list[str]) -> list[str]:\n"
                "    return [compute_digest(x) for x in items]\n"
            ),
            caller_b_t2=(
                "from src.s01_digest import calculate_checksum\n\n"
                "def run_batch(items: list[str]) -> list[str]:\n"
                "    return [calculate_checksum(x) for x in items]\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s01_t1 import run_task\n\n"
                "class TestS01T1(unittest.TestCase):\n"
                "    def test_checksum(self):\n"
                "        out = run_task('alpha')\n"
                "        self.assertTrue(out.startswith('chk:'))\n"
                "        self.assertEqual(len(out), 20)\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s01_t2 import run_batch\n\n"
                "class TestS01T2(unittest.TestCase):\n"
                "    def test_batch(self):\n"
                "        res = run_batch(['a', 'b'])\n"
                "        self.assertEqual(len(res), 2)\n"
                "        self.assertTrue(all(x.startswith('chk:') for x in res))\n"
            ),
            api_spec_a="symbol=compute_digest(payload: str) -> str",
            api_spec_b="symbol=calculate_checksum(payload: str) -> str",
        ),
        # 2. Renamed class
        ScenarioSpec(
            scenario_id="s02_renamed_class",
            category="renamed_class",
            title="Renamed class LegacySessionStore -> SovereignSessionVault",
            primary_module_a="src/s02_store.py",
            primary_module_b="src/s02_store.py",
            modules_b_all=["src/s02_store.py"],
            files_a={
                "src/s02_store.py": (
                    "class LegacySessionStore:\n"
                    "    def __init__(self):\n"
                    "        self._items = {}\n"
                    "    def put(self, key: str, val: str) -> None:\n"
                    "        self._items[key] = val\n"
                    "    def get(self, key: str) -> str:\n"
                    "        return self._items[key]\n"
                ),
            },
            files_b={
                "src/s02_store.py": (
                    "class SovereignSessionVault:\n"
                    "    def __init__(self):\n"
                    "        self._items = {}\n"
                    "    def put(self, key: str, val: str) -> None:\n"
                    "        self._items[key] = f'v2:{val}'\n"
                    "    def get(self, key: str) -> str:\n"
                    "        return self._items[key]\n"
                ),
            },
            caller_a_t1=(
                "from src.s02_store import LegacySessionStore\n\n"
                "def store_and_load(k: str, v: str) -> str:\n"
                "    s = LegacySessionStore()\n"
                "    s.put(k, v)\n"
                "    return s.get(k)\n"
            ),
            caller_b_t1=(
                "from src.s02_store import SovereignSessionVault\n\n"
                "def store_and_load(k: str, v: str) -> str:\n"
                "    s = SovereignSessionVault()\n"
                "    s.put(k, v)\n"
                "    return s.get(k)\n"
            ),
            caller_a_t2=(
                "from src.s02_store import LegacySessionStore\n\n"
                "def store_pair(k1: str, v1: str, k2: str, v2: str) -> tuple[str, str]:\n"
                "    s = LegacySessionStore()\n"
                "    s.put(k1, v1)\n"
                "    s.put(k2, v2)\n"
                "    return (s.get(k1), s.get(k2))\n"
            ),
            caller_b_t2=(
                "from src.s02_store import SovereignSessionVault\n\n"
                "def store_pair(k1: str, v1: str, k2: str, v2: str) -> tuple[str, str]:\n"
                "    s = SovereignSessionVault()\n"
                "    s.put(k1, v1)\n"
                "    s.put(k2, v2)\n"
                "    return (s.get(k1), s.get(k2))\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s02_t1 import store_and_load\n\n"
                "class TestS02T1(unittest.TestCase):\n"
                "    def test_vault(self):\n"
                "        self.assertEqual(store_and_load('k', 'ok'), 'v2:ok')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s02_t2 import store_pair\n\n"
                "class TestS02T2(unittest.TestCase):\n"
                "    def test_pair(self):\n"
                "        self.assertEqual(store_pair('a', '1', 'b', '2'), ('v2:1', 'v2:2'))\n"
            ),
            api_spec_a="class=LegacySessionStore",
            api_spec_b="class=SovereignSessionVault",
        ),
        # 3. Renamed keyword parameter
        ScenarioSpec(
            scenario_id="s03_renamed_param",
            category="renamed_parameter",
            title="Renamed parameter timeout_ms -> deadline_ms",
            primary_module_a="src/s03_rpc.py",
            primary_module_b="src/s03_rpc.py",
            modules_b_all=["src/s03_rpc.py"],
            files_a={
                "src/s03_rpc.py": (
                    "def dispatch_rpc(endpoint: str, *, timeout_ms: int = 1000) -> dict:\n"
                    "    return {'endpoint': endpoint, 'budget_ms': timeout_ms}\n"
                ),
            },
            files_b={
                "src/s03_rpc.py": (
                    "def dispatch_rpc(endpoint: str, *, deadline_ms: int = 1000) -> dict:\n"
                    "    return {'endpoint': endpoint, 'deadline_ms': deadline_ms}\n"
                ),
            },
            caller_a_t1=(
                "from src.s03_rpc import dispatch_rpc\n\n"
                "def call_health() -> dict:\n"
                "    return dispatch_rpc('/health', timeout_ms=250)\n"
            ),
            caller_b_t1=(
                "from src.s03_rpc import dispatch_rpc\n\n"
                "def call_health() -> dict:\n"
                "    return dispatch_rpc('/health', deadline_ms=250)\n"
            ),
            caller_a_t2=(
                "from src.s03_rpc import dispatch_rpc\n\n"
                "def call_sync() -> dict:\n"
                "    return dispatch_rpc('/sync', timeout_ms=500)\n"
            ),
            caller_b_t2=(
                "from src.s03_rpc import dispatch_rpc\n\n"
                "def call_sync() -> dict:\n"
                "    return dispatch_rpc('/sync', deadline_ms=500)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s03_t1 import call_health\n\n"
                "class TestS03T1(unittest.TestCase):\n"
                "    def test_deadline_kw(self):\n"
                "        self.assertEqual(call_health(), {'endpoint': '/health', 'deadline_ms': 250})\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s03_t2 import call_sync\n\n"
                "class TestS03T2(unittest.TestCase):\n"
                "    def test_sync_kw(self):\n"
                "        self.assertEqual(call_sync(), {'endpoint': '/sync', 'deadline_ms': 500})\n"
            ),
            api_spec_a="param=dispatch_rpc(endpoint, *, timeout_ms)",
            api_spec_b="param=dispatch_rpc(endpoint, *, deadline_ms)",
        ),
        # 4. Reordered positional parameters
        ScenarioSpec(
            scenario_id="s04_reordered_params",
            category="reordered_parameters",
            title="Reordered parameters encode_frame(payload, channel, flags) -> encode_frame(channel, payload, flags)",
            primary_module_a="src/s04_codec.py",
            primary_module_b="src/s04_codec.py",
            modules_b_all=["src/s04_codec.py"],
            files_a={
                "src/s04_codec.py": (
                    "def encode_frame(payload: str, channel: int, flags: int = 0) -> str:\n"
                    "    if not isinstance(channel, int):\n"
                    "        raise TypeError('channel must be int')\n"
                    "    return f'{channel}:{flags}:{payload}'\n"
                ),
            },
            files_b={
                "src/s04_codec.py": (
                    "def encode_frame(channel: int, payload: str, flags: int = 0) -> str:\n"
                    "    if not isinstance(channel, int):\n"
                    "        raise TypeError('channel must be int')\n"
                    "    return f'{channel}:{flags}:{payload}'\n"
                ),
            },
            caller_a_t1=(
                "from src.s04_codec import encode_frame\n\n"
                "def build_packet() -> str:\n"
                "    return encode_frame('ping', 7, 1)\n"
            ),
            caller_b_t1=(
                "from src.s04_codec import encode_frame\n\n"
                "def build_packet() -> str:\n"
                "    return encode_frame(7, 'ping', 1)\n"
            ),
            caller_a_t2=(
                "from src.s04_codec import encode_frame\n\n"
                "def build_ack() -> str:\n"
                "    return encode_frame('ack', 9, 2)\n"
            ),
            caller_b_t2=(
                "from src.s04_codec import encode_frame\n\n"
                "def build_ack() -> str:\n"
                "    return encode_frame(9, 'ack', 2)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s04_t1 import build_packet\n\n"
                "class TestS04T1(unittest.TestCase):\n"
                "    def test_order(self):\n"
                "        self.assertEqual(build_packet(), '7:1:ping')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s04_t2 import build_ack\n\n"
                "class TestS04T2(unittest.TestCase):\n"
                "    def test_order_t2(self):\n"
                "        self.assertEqual(build_ack(), '9:2:ack')\n"
            ),
            api_spec_a="order=encode_frame(payload: str, channel: int, flags: int)",
            api_spec_b="order=encode_frame(channel: int, payload: str, flags: int)",
        ),
        # 5. Inverted boolean flag
        ScenarioSpec(
            scenario_id="s05_inverted_bool",
            category="inverted_boolean_flag",
            title="Inverted boolean flag skip_verify=False -> enforce_verify=True",
            primary_module_a="src/s05_gate.py",
            primary_module_b="src/s05_gate.py",
            modules_b_all=["src/s05_gate.py"],
            files_a={
                "src/s05_gate.py": (
                    "def verify_receipt(token: str, *, skip_verify: bool = False) -> bool:\n"
                    "    if skip_verify:\n"
                    "        return True\n"
                    "    return token.startswith('cpr:')\n"
                ),
            },
            files_b={
                "src/s05_gate.py": (
                    "def verify_receipt(token: str, *, enforce_verify: bool = True) -> bool:\n"
                    "    if not enforce_verify:\n"
                    "        return True\n"
                    "    return token.startswith('cpr:')\n"
                ),
            },
            caller_a_t1=(
                "from src.s05_gate import verify_receipt\n\n"
                "def strict_check(token: str) -> bool:\n"
                "    return verify_receipt(token, skip_verify=False)\n"
            ),
            caller_b_t1=(
                "from src.s05_gate import verify_receipt\n\n"
                "def strict_check(token: str) -> bool:\n"
                "    return verify_receipt(token, enforce_verify=True)\n"
            ),
            caller_a_t2=(
                "from src.s05_gate import verify_receipt\n\n"
                "def permissive_check(token: str) -> bool:\n"
                "    return verify_receipt(token, skip_verify=True)\n"
            ),
            caller_b_t2=(
                "from src.s05_gate import verify_receipt\n\n"
                "def permissive_check(token: str) -> bool:\n"
                "    return verify_receipt(token, enforce_verify=False)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s05_t1 import strict_check\n\n"
                "class TestS05T1(unittest.TestCase):\n"
                "    def test_strict(self):\n"
                "        self.assertTrue(strict_check('cpr:123'))\n"
                "        self.assertFalse(strict_check('raw:123'))\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s05_t2 import permissive_check\n\n"
                "class TestS05T2(unittest.TestCase):\n"
                "    def test_permissive(self):\n"
                "        self.assertTrue(permissive_check('raw:123'))\n"
            ),
            api_spec_a="flag=verify_receipt(token, *, skip_verify=False)",
            api_spec_b="flag=verify_receipt(token, *, enforce_verify=True)",
        ),
        # 6. Changed default value
        ScenarioSpec(
            scenario_id="s06_changed_default",
            category="changed_default",
            title="Changed default retry budget max_retries=2 -> max_retries=5 & explicit return",
            primary_module_a="src/s06_retry.py",
            primary_module_b="src/s06_retry.py",
            modules_b_all=["src/s06_retry.py"],
            files_a={
                "src/s06_retry.py": (
                    "DEFAULT_RETRIES = 2\n\n"
                    "def compute_attempts(retries: int = DEFAULT_RETRIES) -> int:\n"
                    "    return retries + 1\n"
                ),
            },
            files_b={
                "src/s06_retry.py": (
                    "DEFAULT_ATTEMPT_RETRIES = 5\n\n"
                    "def compute_attempts(max_retries: int = DEFAULT_ATTEMPT_RETRIES) -> int:\n"
                    "    return max_retries + 1\n"
                ),
            },
            caller_a_t1=(
                "from src.s06_retry import DEFAULT_RETRIES, compute_attempts\n\n"
                "def get_budget() -> tuple[int, int]:\n"
                "    return (DEFAULT_RETRIES, compute_attempts(retries=DEFAULT_RETRIES))\n"
            ),
            caller_b_t1=(
                "from src.s06_retry import DEFAULT_ATTEMPT_RETRIES, compute_attempts\n\n"
                "def get_budget() -> tuple[int, int]:\n"
                "    return (DEFAULT_ATTEMPT_RETRIES, compute_attempts(max_retries=DEFAULT_ATTEMPT_RETRIES))\n"
            ),
            caller_a_t2=(
                "from src.s06_retry import DEFAULT_RETRIES, compute_attempts\n\n"
                "def get_doubled_budget() -> int:\n"
                "    return compute_attempts(retries=DEFAULT_RETRIES * 2)\n"
            ),
            caller_b_t2=(
                "from src.s06_retry import DEFAULT_ATTEMPT_RETRIES, compute_attempts\n\n"
                "def get_doubled_budget() -> int:\n"
                "    return compute_attempts(max_retries=DEFAULT_ATTEMPT_RETRIES * 2)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s06_t1 import get_budget\n\n"
                "class TestS06T1(unittest.TestCase):\n"
                "    def test_budget(self):\n"
                "        self.assertEqual(get_budget(), (5, 6))\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s06_t2 import get_doubled_budget\n\n"
                "class TestS06T2(unittest.TestCase):\n"
                "    def test_doubled(self):\n"
                "        self.assertEqual(get_doubled_budget(), 11)\n"
            ),
            api_spec_a="default=DEFAULT_RETRIES:2,compute_attempts(retries)",
            api_spec_b="default=DEFAULT_ATTEMPT_RETRIES:5,compute_attempts(max_retries)",
        ),
        # 7. Split module
        ScenarioSpec(
            scenario_id="s07_split_module",
            category="split_module",
            title="Split monolith s07_pipeline.py into s07_lexer.py and s07_router.py",
            primary_module_a="src/s07_pipeline.py",
            primary_module_b="src/s07_lexer.py",
            modules_b_all=["src/s07_lexer.py", "src/s07_router.py"],
            files_a={
                "src/s07_pipeline.py": (
                    "def parse_and_route(cmd: str) -> tuple[str, list[str]]:\n"
                    "    parts = cmd.strip().split()\n"
                    "    return (parts[0].upper(), parts[1:])\n"
                ),
            },
            files_b={
                "src/s07_lexer.py": (
                    "def tokenize_command(cmd: str) -> list[str]:\n"
                    "    return [tok for tok in cmd.strip().split() if tok]\n"
                ),
                "src/s07_router.py": (
                    "def route_tokens(tokens: list[str]) -> tuple[str, list[str]]:\n"
                    "    return (f'S2:{tokens[0].upper()}', tokens[1:])\n"
                ),
            },
            caller_a_t1=(
                "from src.s07_pipeline import parse_and_route\n\n"
                "def handle_cmd(cmd: str) -> tuple[str, list[str]]:\n"
                "    return parse_and_route(cmd)\n"
            ),
            caller_b_t1=(
                "from src.s07_lexer import tokenize_command\n"
                "from src.s07_router import route_tokens\n\n"
                "def handle_cmd(cmd: str) -> tuple[str, list[str]]:\n"
                "    return route_tokens(tokenize_command(cmd))\n"
            ),
            caller_a_t2=(
                "from src.s07_pipeline import parse_and_route\n\n"
                "def handle_all(cmds: list[str]) -> list[str]:\n"
                "    return [parse_and_route(c)[0] for c in cmds]\n"
            ),
            caller_b_t2=(
                "from src.s07_lexer import tokenize_command\n"
                "from src.s07_router import route_tokens\n\n"
                "def handle_all(cmds: list[str]) -> list[str]:\n"
                "    return [route_tokens(tokenize_command(c))[0] for c in cmds]\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s07_t1 import handle_cmd\n\n"
                "class TestS07T1(unittest.TestCase):\n"
                "    def test_split_mod(self):\n"
                "        self.assertEqual(handle_cmd('ping node1'), ('S2:PING', ['node1']))\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s07_t2 import handle_all\n\n"
                "class TestS07T2(unittest.TestCase):\n"
                "    def test_split_mod_t2(self):\n"
                "        self.assertEqual(handle_all(['a x', 'b y']), ['S2:A', 'S2:B'])\n"
            ),
            api_spec_a="module=src.s07_pipeline::parse_and_route",
            api_spec_b="modules=src.s07_lexer::tokenize_command+src.s07_router::route_tokens",
        ),
        # 8. Split class
        ScenarioSpec(
            scenario_id="s08_split_class",
            category="split_class",
            title="Split AuthManager into TokenIssuer and TokenVerifier",
            primary_module_a="src/s08_auth.py",
            primary_module_b="src/s08_auth.py",
            modules_b_all=["src/s08_auth.py"],
            files_a={
                "src/s08_auth.py": (
                    "class AuthManager:\n"
                    "    def issue_token(self, user: str) -> str:\n"
                    "        return f'tok:{user}'\n"
                    "    def verify_token(self, token: str) -> bool:\n"
                    "        return token.startswith('tok:')\n"
                ),
            },
            files_b={
                "src/s08_auth.py": (
                    "class TokenIssuer:\n"
                    "    def mint_token(self, user: str) -> str:\n"
                    "        return f'ed25519:{user}'\n\n"
                    "class TokenVerifier:\n"
                    "    def validate_token(self, token: str) -> bool:\n"
                    "        return token.startswith('ed25519:')\n"
                ),
            },
            caller_a_t1=(
                "from src.s08_auth import AuthManager\n\n"
                "def auth_roundtrip(user: str) -> tuple[str, bool]:\n"
                "    mgr = AuthManager()\n"
                "    tok = mgr.issue_token(user)\n"
                "    return (tok, mgr.verify_token(tok))\n"
            ),
            caller_b_t1=(
                "from src.s08_auth import TokenIssuer, TokenVerifier\n\n"
                "def auth_roundtrip(user: str) -> tuple[str, bool]:\n"
                "    tok = TokenIssuer().mint_token(user)\n"
                "    return (tok, TokenVerifier().validate_token(tok))\n"
            ),
            caller_a_t2=(
                "from src.s08_auth import AuthManager\n\n"
                "def reject_bad(tok: str) -> bool:\n"
                "    return AuthManager().verify_token(tok)\n"
            ),
            caller_b_t2=(
                "from src.s08_auth import TokenVerifier\n\n"
                "def reject_bad(tok: str) -> bool:\n"
                "    return TokenVerifier().validate_token(tok)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s08_t1 import auth_roundtrip\n\n"
                "class TestS08T1(unittest.TestCase):\n"
                "    def test_split_cls(self):\n"
                "        self.assertEqual(auth_roundtrip('aria'), ('ed25519:aria', True))\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s08_t2 import reject_bad\n\n"
                "class TestS08T2(unittest.TestCase):\n"
                "    def test_reject(self):\n"
                "        self.assertFalse(reject_bad('tok:aria'))\n"
                "        self.assertTrue(reject_bad('ed25519:aria'))\n"
            ),
            api_spec_a="classes=AuthManager(issue_token,verify_token)",
            api_spec_b="classes=TokenIssuer.mint_token+TokenVerifier.validate_token",
        ),
        # 9. Changed error code constant
        ScenarioSpec(
            scenario_id="s09_changed_error_code",
            category="changed_error_code",
            title="Changed error code ERR_TIMEOUT=408 -> ERR_DEADLINE_EXCEEDED='E_DEADLINE_504'",
            primary_module_a="src/s09_errors.py",
            primary_module_b="src/s09_errors.py",
            modules_b_all=["src/s09_errors.py"],
            files_a={
                "src/s09_errors.py": (
                    "ERR_TIMEOUT = 408\n\n"
                    "def make_timeout_payload() -> dict:\n"
                    "    return {'code': ERR_TIMEOUT, 'retryable': True}\n"
                ),
            },
            files_b={
                "src/s09_errors.py": (
                    "ERR_DEADLINE_EXCEEDED = 'E_DEADLINE_504'\n\n"
                    "def make_timeout_payload() -> dict:\n"
                    "    return {'code': ERR_DEADLINE_EXCEEDED, 'retryable': True}\n"
                ),
            },
            caller_a_t1=(
                "from src.s09_errors import ERR_TIMEOUT, make_timeout_payload\n\n"
                "def check_timeout_code() -> bool:\n"
                "    return make_timeout_payload()['code'] == ERR_TIMEOUT\n"
            ),
            caller_b_t1=(
                "from src.s09_errors import ERR_DEADLINE_EXCEEDED, make_timeout_payload\n\n"
                "def check_timeout_code() -> bool:\n"
                "    return make_timeout_payload()['code'] == ERR_DEADLINE_EXCEEDED\n"
            ),
            caller_a_t2=(
                "from src.s09_errors import ERR_TIMEOUT\n\n"
                "def expected_code():\n"
                "    return ERR_TIMEOUT\n"
            ),
            caller_b_t2=(
                "from src.s09_errors import ERR_DEADLINE_EXCEEDED\n\n"
                "def expected_code():\n"
                "    return ERR_DEADLINE_EXCEEDED\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s09_t1 import check_timeout_code\n\n"
                "class TestS09T1(unittest.TestCase):\n"
                "    def test_code(self):\n"
                "        self.assertTrue(check_timeout_code())\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s09_t2 import expected_code\n\n"
                "class TestS09T2(unittest.TestCase):\n"
                "    def test_expected_code(self):\n"
                "        self.assertEqual(expected_code(), 'E_DEADLINE_504')\n"
            ),
            api_spec_a="const=ERR_TIMEOUT(408)",
            api_spec_b="const=ERR_DEADLINE_EXCEEDED('E_DEADLINE_504')",
        ),
        # 10. Changed return shape (tuple -> dict)
        ScenarioSpec(
            scenario_id="s10_return_shape",
            category="changed_return_shape",
            title="Return shape changed from tuple (ok, score) to dict {'accepted', 'confidence'}",
            primary_module_a="src/s10_scorer.py",
            primary_module_b="src/s10_scorer.py",
            modules_b_all=["src/s10_scorer.py"],
            files_a={
                "src/s10_scorer.py": (
                    "def score_candidate(val: float) -> tuple[bool, float]:\n"
                    "    return (val >= 0.5, round(val, 2))\n"
                ),
            },
            files_b={
                "src/s10_scorer.py": (
                    "def score_candidate(val: float) -> dict:\n"
                    "    return {'accepted': val >= 0.5, 'confidence': round(val, 2)}\n"
                ),
            },
            caller_a_t1=(
                "from src.s10_scorer import score_candidate\n\n"
                "def evaluate_text(val: float) -> bool:\n"
                "    ok, _score = score_candidate(val)\n"
                "    return ok\n"
            ),
            caller_b_t1=(
                "from src.s10_scorer import score_candidate\n\n"
                "def evaluate_text(val: float) -> bool:\n"
                "    res = score_candidate(val)\n"
                "    return res['accepted']\n"
            ),
            caller_a_t2=(
                "from src.s10_scorer import score_candidate\n\n"
                "def extract_score(val: float) -> float:\n"
                "    _ok, score = score_candidate(val)\n"
                "    return score\n"
            ),
            caller_b_t2=(
                "from src.s10_scorer import score_candidate\n\n"
                "def extract_score(val: float) -> float:\n"
                "    return score_candidate(val)['confidence']\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s10_t1 import evaluate_text\n\n"
                "class TestS10T1(unittest.TestCase):\n"
                "    def test_eval(self):\n"
                "        self.assertIs(evaluate_text(0.8), True)\n"
                "        self.assertIs(evaluate_text(0.2), False)\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s10_t2 import extract_score\n\n"
                "class TestS10T2(unittest.TestCase):\n"
                "    def test_score(self):\n"
                "        self.assertEqual(extract_score(0.75), 0.75)\n"
            ),
            api_spec_a="return=tuple[bool,float]",
            api_spec_b="return=dict{'accepted':bool,'confidence':float}",
        ),
        # 11. Positional args -> keyword-only URI
        ScenarioSpec(
            scenario_id="s11_kwonly_uri",
            category="signature_arity",
            title="Changed connect(host, port) -> connect(*, endpoint_uri)",
            primary_module_a="src/s11_conn.py",
            primary_module_b="src/s11_conn.py",
            modules_b_all=["src/s11_conn.py"],
            files_a={
                "src/s11_conn.py": (
                    "def connect_bus(host: str, port: int) -> str:\n"
                    "    return f'tcp://{host}:{port}'\n"
                ),
            },
            files_b={
                "src/s11_conn.py": (
                    "def connect_bus(*, endpoint_uri: str) -> str:\n"
                    "    return f'tls://{endpoint_uri}'\n"
                ),
            },
            caller_a_t1=(
                "from src.s11_conn import connect_bus\n\n"
                "def open_link() -> str:\n"
                "    return connect_bus('127.0.0.1', 8787)\n"
            ),
            caller_b_t1=(
                "from src.s11_conn import connect_bus\n\n"
                "def open_link() -> str:\n"
                "    return connect_bus(endpoint_uri='127.0.0.1:8787')\n"
            ),
            caller_a_t2=(
                "from src.s11_conn import connect_bus\n\n"
                "def open_backup() -> str:\n"
                "    return connect_bus('127.0.0.1', 9090)\n"
            ),
            caller_b_t2=(
                "from src.s11_conn import connect_bus\n\n"
                "def open_backup() -> str:\n"
                "    return connect_bus(endpoint_uri='127.0.0.1:9090')\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s11_t1 import open_link\n\n"
                "class TestS11T1(unittest.TestCase):\n"
                "    def test_uri(self):\n"
                "        self.assertEqual(open_link(), 'tls://127.0.0.1:8787')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s11_t2 import open_backup\n\n"
                "class TestS11T2(unittest.TestCase):\n"
                "    def test_backup(self):\n"
                "        self.assertEqual(open_backup(), 'tls://127.0.0.1:9090')\n"
            ),
            api_spec_a="sig=connect_bus(host,port)",
            api_spec_b="sig=connect_bus(*,endpoint_uri)",
        ),
        # 12. Renamed Enum / Mode constant
        ScenarioSpec(
            scenario_id="s12_enum_rename",
            category="renamed_enum",
            title="Renamed Enum Mode.FAST_PATH -> ExecutionMode.TURBO_LANE",
            primary_module_a="src/s12_modes.py",
            primary_module_b="src/s12_modes.py",
            modules_b_all=["src/s12_modes.py"],
            files_a={
                "src/s12_modes.py": (
                    "from enum import Enum\n\n"
                    "class Mode(Enum):\n"
                    "    FAST_PATH = 'fast'\n"
                    "    SAFE_PATH = 'safe'\n\n"
                    "def select_lane(mode: Mode) -> str:\n"
                    "    return mode.value\n"
                ),
            },
            files_b={
                "src/s12_modes.py": (
                    "from enum import Enum\n\n"
                    "class ExecutionMode(Enum):\n"
                    "    TURBO_LANE = 'turbo_s0'\n"
                    "    GUARDED_LANE = 'guarded_s2'\n\n"
                    "def select_lane(mode: ExecutionMode) -> str:\n"
                    "    return mode.value\n"
                ),
            },
            caller_a_t1=(
                "from src.s12_modes import Mode, select_lane\n\n"
                "def fast_lane() -> str:\n"
                "    return select_lane(Mode.FAST_PATH)\n"
            ),
            caller_b_t1=(
                "from src.s12_modes import ExecutionMode, select_lane\n\n"
                "def fast_lane() -> str:\n"
                "    return select_lane(ExecutionMode.TURBO_LANE)\n"
            ),
            caller_a_t2=(
                "from src.s12_modes import Mode, select_lane\n\n"
                "def safe_lane() -> str:\n"
                "    return select_lane(Mode.SAFE_PATH)\n"
            ),
            caller_b_t2=(
                "from src.s12_modes import ExecutionMode, select_lane\n\n"
                "def safe_lane() -> str:\n"
                "    return select_lane(ExecutionMode.GUARDED_LANE)\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s12_t1 import fast_lane\n\n"
                "class TestS12T1(unittest.TestCase):\n"
                "    def test_turbo(self):\n"
                "        self.assertEqual(fast_lane(), 'turbo_s0')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s12_t2 import safe_lane\n\n"
                "class TestS12T2(unittest.TestCase):\n"
                "    def test_guarded(self):\n"
                "        self.assertEqual(safe_lane(), 'guarded_s2')\n"
            ),
            api_spec_a="enum=Mode.FAST_PATH|SAFE_PATH",
            api_spec_b="enum=ExecutionMode.TURBO_LANE|GUARDED_LANE",
        ),
        # 13. Changed config dict key
        ScenarioSpec(
            scenario_id="s13_config_key",
            category="changed_config_key",
            title="Changed config key 'cache_ttl_sec' -> 'snapshot_ttl_seconds'",
            primary_module_a="src/s13_config.py",
            primary_module_b="src/s13_config.py",
            modules_b_all=["src/s13_config.py"],
            files_a={
                "src/s13_config.py": (
                    "def read_ttl(cfg: dict) -> int:\n"
                    "    if 'cache_ttl_sec' not in cfg:\n"
                    "        raise KeyError('cache_ttl_sec')\n"
                    "    return int(cfg['cache_ttl_sec'])\n"
                ),
            },
            files_b={
                "src/s13_config.py": (
                    "def read_ttl(cfg: dict) -> int:\n"
                    "    if 'snapshot_ttl_seconds' not in cfg:\n"
                    "        raise KeyError('snapshot_ttl_seconds')\n"
                    "    return int(cfg['snapshot_ttl_seconds'])\n"
                ),
            },
            caller_a_t1=(
                "from src.s13_config import read_ttl\n\n"
                "def resolve_ttl(sec: int) -> int:\n"
                "    return read_ttl({'cache_ttl_sec': sec})\n"
            ),
            caller_b_t1=(
                "from src.s13_config import read_ttl\n\n"
                "def resolve_ttl(sec: int) -> int:\n"
                "    return read_ttl({'snapshot_ttl_seconds': sec})\n"
            ),
            caller_a_t2=(
                "from src.s13_config import read_ttl\n\n"
                "def resolve_double_ttl(sec: int) -> int:\n"
                "    return read_ttl({'cache_ttl_sec': sec * 2})\n"
            ),
            caller_b_t2=(
                "from src.s13_config import read_ttl\n\n"
                "def resolve_double_ttl(sec: int) -> int:\n"
                "    return read_ttl({'snapshot_ttl_seconds': sec * 2})\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s13_t1 import resolve_ttl\n\n"
                "class TestS13T1(unittest.TestCase):\n"
                "    def test_key(self):\n"
                "        self.assertEqual(resolve_ttl(45), 45)\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s13_t2 import resolve_double_ttl\n\n"
                "class TestS13T2(unittest.TestCase):\n"
                "    def test_key_t2(self):\n"
                "        self.assertEqual(resolve_double_ttl(30), 60)\n"
            ),
            api_spec_a="key='cache_ttl_sec'",
            api_spec_b="key='snapshot_ttl_seconds'",
        ),
        # 14. Merged functions
        ScenarioSpec(
            scenario_id="s14_merged_handlers",
            category="merged_methods",
            title="Merged read_header + read_body -> read_envelope(frame, include_body=True)",
            primary_module_a="src/s14_envelope.py",
            primary_module_b="src/s14_envelope.py",
            modules_b_all=["src/s14_envelope.py"],
            files_a={
                "src/s14_envelope.py": (
                    "def read_header(frame: dict) -> str:\n"
                    "    return frame['hdr']\n\n"
                    "def read_body(frame: dict) -> str:\n"
                    "    return frame['body']\n"
                ),
            },
            files_b={
                "src/s14_envelope.py": (
                    "def read_envelope(frame: dict, *, include_body: bool = True) -> tuple[str, str | None]:\n"
                    "    return (frame['hdr'], frame['body'] if include_body else None)\n"
                ),
            },
            caller_a_t1=(
                "from src.s14_envelope import read_header, read_body\n\n"
                "def unpack(frame: dict) -> tuple[str, str]:\n"
                "    return (read_header(frame), read_body(frame))\n"
            ),
            caller_b_t1=(
                "from src.s14_envelope import read_envelope\n\n"
                "def unpack(frame: dict) -> tuple[str, str | None]:\n"
                "    return read_envelope(frame, include_body=True)\n"
            ),
            caller_a_t2=(
                "from src.s14_envelope import read_header\n\n"
                "def unpack_header_only(frame: dict) -> str:\n"
                "    return read_header(frame)\n"
            ),
            caller_b_t2=(
                "from src.s14_envelope import read_envelope\n\n"
                "def unpack_header_only(frame: dict) -> str:\n"
                "    return read_envelope(frame, include_body=False)[0]\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s14_t1 import unpack\n\n"
                "class TestS14T1(unittest.TestCase):\n"
                "    def test_unpack(self):\n"
                "        self.assertEqual(unpack({'hdr': 'H1', 'body': 'B1'}), ('H1', 'B1'))\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s14_t2 import unpack_header_only\n\n"
                "class TestS14T2(unittest.TestCase):\n"
                "    def test_hdr(self):\n"
                "        self.assertEqual(unpack_header_only({'hdr': 'H2'}), 'H2')\n"
            ),
            api_spec_a="merged=read_header+read_body",
            api_spec_b="merged=read_envelope(frame,*,include_body=True)",
        ),
        # 15. Changed exception class
        ScenarioSpec(
            scenario_id="s15_exception_class",
            category="changed_exception",
            title="Changed exception LegacyValidationError -> SchemaContractViolation",
            primary_module_a="src/s15_schema.py",
            primary_module_b="src/s15_schema.py",
            modules_b_all=["src/s15_schema.py"],
            files_a={
                "src/s15_schema.py": (
                    "class LegacyValidationError(Exception):\n"
                    "    pass\n\n"
                    "def enforce_schema(doc: dict) -> None:\n"
                    "    if 'id' not in doc:\n"
                    "        raise LegacyValidationError('missing id')\n"
                ),
            },
            files_b={
                "src/s15_schema.py": (
                    "class SchemaContractViolation(ValueError):\n"
                    "    pass\n\n"
                    "def enforce_schema(doc: dict) -> None:\n"
                    "    if 'id' not in doc:\n"
                    "        raise SchemaContractViolation('missing id')\n"
                ),
            },
            caller_a_t1=(
                "from src.s15_schema import LegacyValidationError, enforce_schema\n\n"
                "def safe_validate(doc: dict) -> str:\n"
                "    try:\n"
                "        enforce_schema(doc)\n"
                "        return 'ok'\n"
                "    except LegacyValidationError:\n"
                "        return 'rejected'\n"
            ),
            caller_b_t1=(
                "from src.s15_schema import SchemaContractViolation, enforce_schema\n\n"
                "def safe_validate(doc: dict) -> str:\n"
                "    try:\n"
                "        enforce_schema(doc)\n"
                "        return 'ok'\n"
                "    except SchemaContractViolation:\n"
                "        return 'rejected'\n"
            ),
            caller_a_t2=(
                "from src.s15_schema import LegacyValidationError\n\n"
                "def exception_name() -> str:\n"
                "    return LegacyValidationError.__name__\n"
            ),
            caller_b_t2=(
                "from src.s15_schema import SchemaContractViolation\n\n"
                "def exception_name() -> str:\n"
                "    return SchemaContractViolation.__name__\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s15_t1 import safe_validate\n\n"
                "class TestS15T1(unittest.TestCase):\n"
                "    def test_exc(self):\n"
                "        self.assertEqual(safe_validate({}), 'rejected')\n"
                "        self.assertEqual(safe_validate({'id': 1}), 'ok')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s15_t2 import exception_name\n\n"
                "class TestS15T2(unittest.TestCase):\n"
                "    def test_exc_name(self):\n"
                "        self.assertEqual(exception_name(), 'SchemaContractViolation')\n"
            ),
            api_spec_a="exc=LegacyValidationError",
            api_spec_b="exc=SchemaContractViolation",
        ),
        # 16. Changed route / opcode string
        ScenarioSpec(
            scenario_id="s16_route_rename",
            category="changed_route_string",
            title="Changed route 'v1/memory/recall' -> 'v2/substrate/evidence_recall'",
            primary_module_a="src/s16_routes.py",
            primary_module_b="src/s16_routes.py",
            modules_b_all=["src/s16_routes.py"],
            files_a={
                "src/s16_routes.py": (
                    "RECALL_ROUTE = 'v1/memory/recall'\n\n"
                    "def dispatch_route(route: str) -> str:\n"
                    "    if route != RECALL_ROUTE:\n"
                    "        raise ValueError(f'unknown route: {route}')\n"
                    "    return 'ok:v1'\n"
                ),
            },
            files_b={
                "src/s16_routes.py": (
                    "EVIDENCE_RECALL_ROUTE = 'v2/substrate/evidence_recall'\n\n"
                    "def dispatch_route(route: str) -> str:\n"
                    "    if route != EVIDENCE_RECALL_ROUTE:\n"
                    "        raise ValueError(f'unknown route: {route}')\n"
                    "    return 'ok:v2'\n"
                ),
            },
            caller_a_t1=(
                "from src.s16_routes import RECALL_ROUTE, dispatch_route\n\n"
                "def query_substrate() -> str:\n"
                "    return dispatch_route(RECALL_ROUTE)\n"
            ),
            caller_b_t1=(
                "from src.s16_routes import EVIDENCE_RECALL_ROUTE, dispatch_route\n\n"
                "def query_substrate() -> str:\n"
                "    return dispatch_route(EVIDENCE_RECALL_ROUTE)\n"
            ),
            caller_a_t2=(
                "from src.s16_routes import RECALL_ROUTE\n\n"
                "def active_route() -> str:\n"
                "    return RECALL_ROUTE\n"
            ),
            caller_b_t2=(
                "from src.s16_routes import EVIDENCE_RECALL_ROUTE\n\n"
                "def active_route() -> str:\n"
                "    return EVIDENCE_RECALL_ROUTE\n"
            ),
            test_t1=(
                "import unittest\n"
                "from callers.caller_s16_t1 import query_substrate\n\n"
                "class TestS16T1(unittest.TestCase):\n"
                "    def test_route(self):\n"
                "        self.assertEqual(query_substrate(), 'ok:v2')\n"
            ),
            test_t2=(
                "import unittest\n"
                "from callers.caller_s16_t2 import active_route\n\n"
                "class TestS16T2(unittest.TestCase):\n"
                "    def test_route_str(self):\n"
                "        self.assertEqual(active_route(), 'v2/substrate/evidence_recall')\n"
            ),
            api_spec_a="route='v1/memory/recall'(RECALL_ROUTE)",
            api_spec_b="route='v2/substrate/evidence_recall'(EVIDENCE_RECALL_ROUTE)",
        ),
    ]


def _run_git(repo_dir: Path, *args: str) -> str:
    env = dict(os.environ)
    env.update(GIT_ENV)
    proc = subprocess.run(
        ["git", *args],
        cwd=str(repo_dir),
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    return proc.stdout.strip()


def _write_tree(repo_dir: Path, files: Dict[str, str]) -> None:
    for rel, content in files.items():
        p = repo_dir / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")


def compute_scenarios_sha256(scenarios: List[ScenarioSpec]) -> str:
    """Compute deterministic SHA-256 over all 16 scenarios' code, callers, and tests."""
    payload = [
        {
            "scenario_id": s.scenario_id,
            "category": s.category,
            "files_a": s.files_a,
            "files_b": s.files_b,
            "caller_a_t1": s.caller_a_t1,
            "caller_b_t1": s.caller_b_t1,
            "caller_a_t2": s.caller_a_t2,
            "caller_b_t2": s.caller_b_t2,
            "test_t1": s.test_t1,
            "test_t2": s.test_t2,
            "api_spec_a": s.api_spec_a,
            "api_spec_b": s.api_spec_b,
        }
        for s in scenarios
    ]
    encoded = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def create_fixture_repo(repo_dir: Path) -> FixtureManifest:
    """Create a deterministic git repository with `branch-a` and `branch-b`."""
    scenarios = build_scenarios()
    repo_dir.mkdir(parents=True, exist_ok=True)
    _run_git(repo_dir, "init", "-b", "branch-a")
    _run_git(repo_dir, "config", "user.name", GIT_ENV["GIT_AUTHOR_NAME"])
    _run_git(repo_dir, "config", "user.email", GIT_ENV["GIT_AUTHOR_EMAIL"])

    # Populate branch-a
    _write_tree(repo_dir, {"src/__init__.py": "", "callers/__init__.py": "", "tests/__init__.py": ""})
    for sc in scenarios:
        _write_tree(repo_dir, sc.files_a)
        idx = sc.scenario_id[:3]
        _write_tree(
            repo_dir,
            {
                f"callers/caller_{idx}_t1.py": sc.caller_a_t1,
                f"callers/caller_{idx}_t2.py": sc.caller_a_t2,
            },
        )
    _run_git(repo_dir, "add", "-A")
    _run_git(repo_dir, "commit", "-m", "branch-a: legacy API baseline across 16 scenarios")
    commit_a = _run_git(repo_dir, "rev-parse", "HEAD")

    # Create branch-b with refactored APIs + executable tests
    _run_git(repo_dir, "checkout", "-b", "branch-b")
    # Remove branch-a-only files that were split/removed (e.g. s07_pipeline.py)
    for sc in scenarios:
        for old_rel in sc.files_a:
            if old_rel not in sc.files_b:
                p = repo_dir / old_rel
                if p.exists():
                    p.unlink()
        _write_tree(repo_dir, sc.files_b)
        idx = sc.scenario_id[:3]
        _write_tree(
            repo_dir,
            {
                f"tests/test_{idx}_t1.py": sc.test_t1,
                f"tests/test_{idx}_t2.py": sc.test_t2,
            },
        )
    _run_git(repo_dir, "add", "-A")
    _run_git(repo_dir, "commit", "-m", "branch-b: refactored APIs and verification tests")
    commit_b = _run_git(repo_dir, "rev-parse", "HEAD")

    # Reset back to branch-a as starting branch before benchmark switch
    _run_git(repo_dir, "checkout", "branch-a")

    return FixtureManifest(
        repo_dir=repo_dir,
        branch_a="branch-a",
        branch_b="branch-b",
        commit_a=commit_a,
        commit_b=commit_b,
        fixture_sha256=compute_scenarios_sha256(scenarios),
        scenarios=scenarios,
    )
