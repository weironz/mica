#!/usr/bin/env python3
"""Verify that every checked (✅) capability in docs/capabilities/*.md points to
real, existing test files and Rust test symbols in this repository.

Inspired by executable data-consistency contract matrices: prevents silent drift
where a refactor deletes or renames a regression test while the capability spec
still shows ✅.
"""

from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
CAPS_DIR = ROOT / "docs" / "capabilities"

# Rust function / module definitions across the workspace and client.
FN_RE = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<|\()")
MOD_RE = re.compile(r"\bmod\s+([A-Za-z_][A-Za-z0-9_]*)\b")
STRUCT_ENUM_RE = re.compile(r"\b(?:struct|enum|trait|const|static)\s+([A-Za-z_][A-Za-z0-9_]*)\b")
BACKTICK_RE = re.compile(r"`([^`]+)`")
FILE_EXTS = (".mjs", ".sh", ".ps1", ".py", ".rs", ".json", ".toml")


def index_repo() -> tuple[
    set[str],
    set[str],
    set[str],
    dict[str, list[pathlib.Path]],
    dict[pathlib.Path, tuple[set[str], set[str], set[str]]],
]:
    """Index all Rust symbols (global and per-file fn/mod/type) and filenames."""
    fns: set[str] = set()
    mods: set[str] = set()
    types: set[str] = set()
    files_by_name: dict[str, list[pathlib.Path]] = {}
    file_symbols: dict[pathlib.Path, tuple[set[str], set[str], set[str]]] = {}

    skip_dirs = {
        ".git",
        "target",
        "node_modules",
        "dist",
        "build",
        "__pycache__",
        ".venv",
    }

    for path in ROOT.rglob("*"):
        if any(part in skip_dirs for part in path.parts):
            continue
        if not path.is_file():
            continue
        files_by_name.setdefault(path.name, []).append(path)
        if path.suffix == ".rs":
            try:
                text = path.read_text(encoding="utf-8", errors="ignore")
            except OSError:
                continue
            f_fns = set(FN_RE.findall(text))
            f_mods = set(MOD_RE.findall(text))
            f_mods.add(path.stem)
            f_types = set(STRUCT_ENUM_RE.findall(text))
            file_symbols[path] = (f_fns, f_mods, f_types)
            fns.update(f_fns)
            mods.update(f_mods)
            types.update(f_types)

    return fns, mods, types, files_by_name, file_symbols


def match_wildcard(pattern: str, pool: set[str]) -> bool:
    regex = "^" + re.escape(pattern).replace(r"\*", ".*") + "$"
    compiled = re.compile(regex)
    return any(compiled.match(item) for item in pool)


def resolve_file_paths(
    token: str, files_by_name: dict[str, list[pathlib.Path]]
) -> list[pathlib.Path]:
    cleaned = token.strip().strip("./")
    if "*" in cleaned:
        return [p for p in ROOT.glob(cleaned) if p.is_file()]
    direct = ROOT / cleaned
    if direct.is_file():
        return [direct]
    # Bare filename or partial relative path (e.g. `windows_app_icon.rs`, `right_sidebar.rs`).
    base = pathlib.Path(cleaned).name
    candidates = files_by_name.get(base, [])
    if not candidates:
        return []
    norm = cleaned.replace("\\", "/")
    return [
        p
        for p in candidates
        if str(p.relative_to(ROOT)).replace("\\", "/").endswith(norm)
    ]


def resolve_file_ref(token: str, files_by_name: dict[str, list[pathlib.Path]]) -> bool:
    cleaned = token.strip().strip("./")
    if "*" in cleaned:
        return any(p.is_file() for p in ROOT.glob(cleaned))
    if (ROOT / cleaned).exists():
        return True
    return bool(resolve_file_paths(token, files_by_name))


def scoped_rs_files(rs_path: pathlib.Path) -> list[pathlib.Path]:
    """Return `rs_path` plus any Rust 2018+ directory submodule files under `file/*.rs`."""
    files = [rs_path]
    sub_dir = rs_path.parent if rs_path.name == "mod.rs" else rs_path.with_suffix("")
    if sub_dir.is_dir():
        for sub in sub_dir.rglob("*.rs"):
            if sub != rs_path and sub.is_file():
                files.append(sub)
    return files


def expand_brace_tokens(token: str) -> list[str]:
    """Expand Rust brace-list notation like `mod::tests::{a,b}` into individual refs."""
    m = re.match(r"^(.*::)\{([^}]+)\}$", token.strip())
    if not m:
        return [token]
    prefix, inner = m.group(1), m.group(2)
    return [f"{prefix}{item.strip()}" for item in inner.split(",") if item.strip()]


def check_symbol_ref(
    token: str,
    fns: set[str],
    mods: set[str],
    types: set[str],
    files_by_name: dict[str, list[pathlib.Path]],
    file_symbols: dict[pathlib.Path, tuple[set[str], set[str], set[str]]],
) -> tuple[bool, str]:
    """Validate a backtick-quoted verification entry."""
    # Ignore CLI flags, test scenario numbers (`[12]`, `[10/10]`), URL paths (`/s/{token}`),
    # UI test-id labels without `::` or file extension, or cargo package names alone.
    if token.startswith(("/", "[", "-", "CAP-", "http", "PATCH ", "GET ", "POST ", "DELETE ")):
        return True, "skip"

    # Strip trailing parenthetical / method call hints if any.
    cleaned = token.split("(", 1)[0].strip()
    if not cleaned:
        return True, "skip"

    # Case 1: explicit file reference with optional `::symbol` (e.g. `editor_view.rs::foo`)
    if "::" in cleaned:
        parts = [p for p in cleaned.split("::") if p]
        first, last = parts[0], parts[-1]
        if first.endswith(".rs"):
            matched_roots = resolve_file_paths(first, files_by_name)
            if not matched_roots:
                return False, f"missing file `{first}`"
            scope_paths: list[pathlib.Path] = []
            for root_file in matched_roots:
                scope_paths.extend(scoped_rs_files(root_file))
            s_fns: set[str] = set()
            s_mods: set[str] = set()
            s_types: set[str] = set()
            for sp in scope_paths:
                f_fns, f_mods, f_types = file_symbols.get(sp, (set(), set(), set()))
                s_fns.update(f_fns)
                s_mods.update(f_mods)
                s_types.update(f_types)

            if "*" in last:
                if (
                    match_wildcard(last, s_fns)
                    or match_wildcard(last, s_mods)
                    or match_wildcard(last, s_types)
                ):
                    return True, "symbol"
                return False, f"no Rust symbol matching wildcard `{last}` in `{first}`"
            if last == "tests":
                if "tests" in s_mods:
                    return True, "symbol"
                return False, f"missing `tests` module in `{first}`"
            if last in s_fns or last in s_mods or last in s_types:
                return True, "symbol"
            if len(parts) >= 2 and parts[-2] in s_types:
                for sp in scope_paths:
                    if re.search(
                        rf"\b{re.escape(last)}\b",
                        sp.read_text(encoding="utf-8", errors="ignore"),
                    ):
                        return True, "symbol"
            if "-" in last:
                for sp in scope_paths:
                    if last in sp.read_text(encoding="utf-8", errors="ignore"):
                        return True, "symbol"
            return False, f"Rust symbol `{last}` not defined in `{first}`"

        if any(first.endswith(ext) for ext in FILE_EXTS):
            if not resolve_file_ref(first, files_by_name):
                return False, f"missing file `{first}`"
        if "*" in last:
            if (
                match_wildcard(last, fns)
                or match_wildcard(last, mods)
                or match_wildcard(last, types)
            ):
                return True, "symbol"
            return False, f"no Rust symbol matching wildcard `{cleaned}`"
        if last == "tests":
            # Module-level `foo::tests` — verify parent module/file exists.
            parent = parts[-2] if len(parts) >= 2 else first
            parent_norm = parent.replace("-", "_")
            if parent_norm in mods or f"{parent_norm}.rs" in files_by_name:
                return True, "symbol"
            return False, f"missing module for `{cleaned}`"
        # Exact function, module, struct/enum, or enum variant (`Enum::Variant`).
        if last in fns or last in mods or last in types:
            return True, "symbol"
        if len(parts) >= 2 and parts[-2] in types:
            if any(first.endswith(ext) for ext in FILE_EXTS):
                for p in resolve_file_paths(first, files_by_name):
                    if re.search(rf"\b{re.escape(last)}\b", p.read_text(encoding="utf-8", errors="ignore")):
                        return True, "symbol"
        if "-" in last and any(first.endswith(ext) for ext in FILE_EXTS):
            for p in resolve_file_paths(first, files_by_name):
                if last in p.read_text(encoding="utf-8", errors="ignore"):
                    return True, "symbol"
        return False, f"missing Rust test/symbol `{cleaned}`"

    # Case 2: plain file reference (e.g. `e2e/web_e2e.mjs`, `right_sidebar.rs`, `smoke-installer.ps1`)
    if any(cleaned.endswith(ext) for ext in FILE_EXTS):
        if resolve_file_ref(cleaned, files_by_name):
            return True, "file"
        return False, f"missing file `{cleaned}`"

    return True, "skip"


def main() -> int:
    if not CAPS_DIR.is_dir():
        print(f"ERROR capabilities-matrix: {CAPS_DIR} not found", file=sys.stderr)
        return 1

    fns, mods, types, files_by_name, file_symbols = index_repo()
    cap_files = sorted(CAPS_DIR.glob("[0-9][0-9]-*.md"))
    if not cap_files:
        print("ERROR capabilities-matrix: no capability specs found", file=sys.stderr)
        return 1

    checked_rows = 0
    file_refs = 0
    symbol_refs = 0
    errors: list[str] = []

    for cap_file in cap_files:
        rel = cap_file.relative_to(ROOT).as_posix()
        in_table = False
        for lineno, raw_line in enumerate(
            cap_file.read_text(encoding="utf-8").splitlines(), start=1
        ):
            line = raw_line.strip()
            if line.startswith("## 验收清单"):
                in_table = True
                continue
            if in_table and line.startswith("## "):
                in_table = False
                continue
            if not in_table or not line.startswith("|"):
                continue
            cells = [c.strip() for c in line.strip("|").split("|")]
            if len(cells) < 5:
                continue
            if cells[0].startswith("---") or "编号" in cells[0]:
                continue
            status_cell = cells[3]
            if "✅" not in status_cell:
                continue
            checked_rows += 1
            verify_cell = cells[4]
            for raw_token in BACKTICK_RE.findall(verify_cell):
                for token in expand_brace_tokens(raw_token):
                    ok, kind = check_symbol_ref(
                        token, fns, mods, types, files_by_name, file_symbols
                    )
                    if not ok:
                        errors.append(f"{rel}:{lineno}: {cells[0]} -> {kind}")
                    elif kind == "file":
                        file_refs += 1
                    elif kind == "symbol":
                        symbol_refs += 1

    if errors:
        print(
            f"FAIL  capabilities-matrix: {len(errors)} broken verification reference(s):",
            file=sys.stderr,
        )
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"OK    capabilities-matrix: {checked_rows} ✅ CAP rows verified "
        f"({symbol_refs} Rust symbols, {file_refs} files across {len(cap_files)} specs)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
