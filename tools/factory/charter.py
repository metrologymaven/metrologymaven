"""Strict loader and schema validator for `factory.toml`."""

from __future__ import annotations

import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any


class CharterError(ValueError):
    """Raised when `factory.toml` is missing or fails strict validation."""


@dataclass(frozen=True)
class PriorityItem:
    id: str
    tier: str
    title: str
    target_grade: str
    exit_signal: str


@dataclass(frozen=True)
class Charter:
    schema_version: int
    product_id: str
    active_wedge: str
    summary: str
    human_code_review: bool
    human_manual_qa: bool
    require_execution_receipt_for_l4_plus: bool
    require_independent_reviewer_model: bool
    require_visual_proof_for_ui_releases: bool
    require_clean_env_consumer_smoke: bool
    auto_rollback_on_canary_failure: bool
    release_stages: tuple[str, ...]
    shipping_binaries: tuple[str, ...]
    primary_desktop_bin: str
    primary_cli_bin: str
    active_domains: tuple[str, ...]
    frozen_domains: tuple[str, ...]
    max_tool_layer_prod_loc: int
    max_todo_macros: int
    legacy_orphan_quarantine: tuple[str, ...]
    protected_paths: tuple[str, ...]
    human_decision_categories: tuple[str, ...]
    priorities: tuple[PriorityItem, ...]


_TOP_KEYS = frozenset(
    {
        "schema_version",
        "product",
        "direct_to_consumer",
        "shipping",
        "scope",
        "budgets",
        "immutability",
        "priorities",
    }
)


def _req_str(tbl: dict[str, Any], key: str, ctx: str) -> str:
    v = tbl.get(key)
    if not isinstance(v, str) or not v.strip():
        raise CharterError(f"{ctx}.{key} must be a non-empty string")
    return v.strip()


def _req_bool(tbl: dict[str, Any], key: str, ctx: str) -> bool:
    v = tbl.get(key)
    if not isinstance(v, bool):
        raise CharterError(f"{ctx}.{key} must be a bool")
    return v


def _req_int(tbl: dict[str, Any], key: str, ctx: str) -> int:
    v = tbl.get(key)
    if isinstance(v, bool) or not isinstance(v, int) or v < 0:
        raise CharterError(f"{ctx}.{key} must be a non-negative int")
    return v


def _req_str_list(tbl: dict[str, Any], key: str, ctx: str) -> tuple[str, ...]:
    v = tbl.get(key)
    if not isinstance(v, list) or not all(isinstance(x, str) and x.strip() for x in v):
        raise CharterError(f"{ctx}.{key} must be a list of non-empty strings")
    items = [x.strip() for x in v]
    if len(items) != len(set(items)):
        raise CharterError(f"{ctx}.{key} contains duplicate entries")
    return tuple(items)


def load_charter(path: Path) -> Charter:
    """Parse and strictly validate `factory.toml`."""
    if not path.is_file():
        raise CharterError(f"missing charter file: {path}")
    try:
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise CharterError(f"invalid TOML in {path}: {exc}") from exc

    unknown_top = sorted(set(raw.keys()) - _TOP_KEYS)
    if unknown_top:
        raise CharterError(f"unknown top-level keys in factory.toml: {unknown_top}")

    sv = raw.get("schema_version")
    if isinstance(sv, bool) or sv != 1:
        raise CharterError("schema_version must be 1")

    prod = raw.get("product")
    dtc = raw.get("direct_to_consumer")
    ship = raw.get("shipping")
    scope = raw.get("scope")
    budgets = raw.get("budgets")
    immut = raw.get("immutability")
    prios_raw = raw.get("priorities")
    for name, sec in (
        ("product", prod),
        ("direct_to_consumer", dtc),
        ("shipping", ship),
        ("scope", scope),
        ("budgets", budgets),
        ("immutability", immut),
    ):
        if not isinstance(sec, dict):
            raise CharterError(f"missing table [{name}]")

    active_domains = _req_str_list(scope, "active_domains", "scope")
    frozen_domains = _req_str_list(scope, "frozen_domains", "scope")
    overlap = sorted(set(active_domains) & set(frozen_domains))
    if overlap:
        raise CharterError(f"domains cannot be both active and frozen: {overlap}")

    if not isinstance(prios_raw, list) or not prios_raw:
        raise CharterError("[[priorities]] must contain at least one item")
    priorities: list[PriorityItem] = []
    seen_pids: set[str] = set()
    for idx, item in enumerate(prios_raw):
        if not isinstance(item, dict):
            raise CharterError(f"priorities[{idx}] must be a table")
        pid = _req_str(item, "id", f"priorities[{idx}]")
        if pid in seen_pids:
            raise CharterError(f"duplicate priority id: {pid}")
        seen_pids.add(pid)
        priorities.append(
            PriorityItem(
                id=pid,
                tier=_req_str(item, "tier", f"priorities[{idx}]"),
                title=_req_str(item, "title", f"priorities[{idx}]"),
                target_grade=_req_str(item, "target_grade", f"priorities[{idx}]"),
                exit_signal=_req_str(item, "exit_signal", f"priorities[{idx}]"),
            )
        )

    return Charter(
        schema_version=1,
        product_id=_req_str(prod, "id", "product"),
        active_wedge=_req_str(prod, "active_wedge", "product"),
        summary=_req_str(prod, "summary", "product"),
        human_code_review=_req_bool(dtc, "human_code_review", "direct_to_consumer"),
        human_manual_qa=_req_bool(dtc, "human_manual_qa", "direct_to_consumer"),
        require_execution_receipt_for_l4_plus=_req_bool(
            dtc, "require_execution_receipt_for_l4_plus", "direct_to_consumer"
        ),
        require_independent_reviewer_model=_req_bool(
            dtc, "require_independent_reviewer_model", "direct_to_consumer"
        ),
        require_visual_proof_for_ui_releases=_req_bool(
            dtc, "require_visual_proof_for_ui_releases", "direct_to_consumer"
        ),
        require_clean_env_consumer_smoke=_req_bool(
            dtc, "require_clean_env_consumer_smoke", "direct_to_consumer"
        ),
        auto_rollback_on_canary_failure=_req_bool(
            dtc, "auto_rollback_on_canary_failure", "direct_to_consumer"
        ),
        release_stages=_req_str_list(dtc, "release_stages", "direct_to_consumer"),
        shipping_binaries=_req_str_list(ship, "binaries", "shipping"),
        primary_desktop_bin=_req_str(ship, "primary_desktop_bin", "shipping"),
        primary_cli_bin=_req_str(ship, "primary_cli_bin", "shipping"),
        active_domains=active_domains,
        frozen_domains=frozen_domains,
        max_tool_layer_prod_loc=_req_int(budgets, "max_tool_layer_prod_loc", "budgets"),
        max_todo_macros=_req_int(budgets, "max_todo_macros", "budgets"),
        legacy_orphan_quarantine=tuple(
            sorted(_req_str_list(budgets, "legacy_orphan_quarantine", "budgets"))
        ),
        protected_paths=_req_str_list(immut, "protected_paths", "immutability"),
        human_decision_categories=_req_str_list(
            immut, "human_decision_categories", "immutability"
        ),
        priorities=tuple(priorities),
    )
