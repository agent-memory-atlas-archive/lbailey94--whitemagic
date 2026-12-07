"""Regression guard ensuring all Cargo.lock files meet patched RustSec advisory version floors."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
LOCKS = [ROOT / "Cargo.lock", ROOT / "fuzz" / "Cargo.lock"]
FLOORS = {
    "curve25519-dalek": (5, 1, 0),  # RUSTSEC-2026-0620
    "serde_json": (1, 0, 157),  # RUSTSEC-2026-0649/0650
}


def _parse_lock_packages(lock_text: str) -> dict[str, list[tuple[int, int, int]]]:
    found: dict[str, list[tuple[int, int, int]]] = {}
    name = None
    for line in lock_text.splitlines():
        if line.startswith("name = "):
            name = line.split("=", 1)[1].strip().strip('"')
        elif line.startswith("version = ") and name:
            raw = line.split("=", 1)[1].strip().strip('"')
            core = raw.split("+", 1)[0].split("-", 1)[0]
            parts = tuple(int(p) for p in core.split(".")[:3])
            if len(parts) == 3:
                found.setdefault(name, []).append(parts)
            name = None
    return found


class AdvisoryFloorTests(unittest.TestCase):
    def test_all_lockfiles_meet_patched_floors(self) -> None:
        for lock in LOCKS:
            self.assertTrue(lock.exists(), f"Missing expected lockfile: {lock}")
            found = _parse_lock_packages(lock.read_text(encoding="utf-8"))
            for crate, floor in FLOORS.items():
                for ver in found.get(crate, []):
                    self.assertGreaterEqual(
                        ver,
                        floor,
                        f"{lock.relative_to(ROOT)} has {crate} {ver} < {floor}",
                    )

    def test_workspace_and_fuzz_curve25519_present(self) -> None:
        for lock in LOCKS:
            found = _parse_lock_packages(lock.read_text(encoding="utf-8"))
            self.assertIn("curve25519-dalek", found, f"Missing curve25519-dalek in {lock}")
            for ver in found["curve25519-dalek"]:
                self.assertGreaterEqual(ver, (5, 1, 0))


if __name__ == "__main__":
    unittest.main()
