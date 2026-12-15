"""Offline, split-by-original reliability tables. Never change provider scores."""

import json
import re
from collections import defaultdict

from inputs import digest, require

DIMENSIONS = (
    "engine",
    "provider",
    "model",
    "revision",
    "language",
    "script",
    "field_type",
    "confidence_source",
)


def identity(item):
    return tuple(item.get(k) for k in DIMENSIONS)


def bucket(score):
    require(type(score) in (int, float) and 0 <= score <= 1, "无效的 OCR 分值")
    return min(9, int(score * 10))


def checksum(value):
    return digest(
        json.dumps(
            value,
            sort_keys=True,
            ensure_ascii=False,
            separators=(",", ":"),
            allow_nan=False,
        ).encode()
    )


def lookup(tables, key, score):
    if score is None:
        return None
    entry = tables.get(key, {}).get(str(bucket(score)))
    if not entry:
        return None
    return entry["correct"] / entry["n"]


def evaluate(request):
    """Fit on labelled train originals only. Evaluate untouched originals per stratum."""
    samples = request["samples"]
    require(
        isinstance(samples, list) and 1 <= len(samples) <= 100000, "校准样本数量无效"
    )
    minimum = request.get("min_samples", 30)
    require(type(minimum) is int and minimum >= 2, "每段至少需要两个独立原件")
    threshold = request.get("threshold", 0.9)
    bucket(threshold)
    train = defaultdict(dict)
    split = {}
    seen = set()
    held = []
    for r in samples:
        original = r["original_sha256"]
        part = r["split"]
        require(
            re.fullmatch("[a-f0-9]{64}", original)
            and part in ("train", "test")
            and split.setdefault(original, part) == part,
            "原件和派生样本不得跨校准集和盲测集",
        )
        k = identity(r)
        require(
            all(isinstance(x, str) and 0 < len(x) <= 128 for x in k)
            and type(r["correct"]) is bool
            and type(r.get("eligible", True)) is bool
            and isinstance(r["key"], str)
            and 0 < len(r["key"]) <= 128
            and isinstance(r.get("layout", ""), str)
            and len(r.get("layout", "")) <= 128,
            "评分维度或标注不完整",
        )
        score = r["confidence"]
        if score is not None:
            bucket(score)
        require((part, k, original, r["key"]) not in seen, "重复标注字段")
        seen.add((part, k, original, r["key"]))
        if part == "test":
            held.append(r)
        elif score is not None:
            b = str(bucket(score))
            slot = train[k].setdefault(b, {"n": 0, "correct": 0, "originals": set()})
            slot["n"] += 1
            slot["correct"] += int(r["correct"])
            slot["originals"].add(original)
    require(held and train and len(train) <= 128, "需要训练样本及独立盲测样本")
    tables = {}
    for k, bins in train.items():
        tables[k] = {
            b: {
                "n": row["n"],
                "correct": row["correct"],
                "originals": len(row["originals"]),
            }
            for b, row in bins.items()
            if len(row["originals"]) >= minimum
        }
    table = {
        "training_digest": checksum([r for r in samples if r["split"] == "train"]),
        "min_samples": minimum,
        "groups": [
            {**dict(zip(DIMENSIONS, k, strict=True)), "bins": bins}
            for k, bins in sorted(tables.items())
        ],
    }
    table["version"] = checksum(table)
    stats = {}
    for r in held:
        k = identity(r)
        score = r["confidence"]
        row = stats.setdefault(
            (k, r.get("layout")),
            {
                "layout": r.get("layout"),
                **dict(zip(DIMENSIONS, k, strict=True)),
                "count": 0,
                "missing": 0,
                "full_score_errors": 0,
                "full_score_examples": [],
                "bins": {},
                "raw": {"accepted": 0, "wrong": 0},
                "calibrated": {"accepted": 0, "wrong": 0},
            },
        )
        row["count"] += 1
        row["missing"] += int(score is None)
        if score is not None:
            b = row["bins"].setdefault(str(bucket(score)), {"n": 0, "correct": 0})
            b["n"] += 1
            b["correct"] += int(r["correct"])
            if score == 1 and not r["correct"]:
                row["full_score_errors"] += 1
                if len(row["full_score_examples"]) < 10:
                    row["full_score_examples"].append(
                        {"original_sha256": r["original_sha256"], "key": r["key"]}
                    )
        for name, value in [("raw", score), ("calibrated", lookup(tables, k, score))]:
            if (
                value is not None
                and value >= threshold
                and r.get("eligible", True) is True
            ):
                row[name]["accepted"] += 1
                row[name]["wrong"] += int(not r["correct"])
    for row in stats.values():
        row["missing_rate"] = row["missing"] / row["count"]
        for b in row["bins"].values():
            b["accuracy"] = b["correct"] / b["n"]
        for name in ["raw", "calibrated"]:
            counts = row[name]
            counts["coverage"] = counts["accepted"] / row["count"]
            counts["review"] = row["count"] - counts["accepted"]
            counts["false_accept_rate"] = (
                counts["wrong"] / counts["accepted"] if counts["accepted"] else None
            )
    return {"table": table, "blind": list(stats.values()), "threshold": threshold}


def prepare(table, selection, regions):
    require(
        isinstance(table, dict)
        and isinstance(selection, dict)
        and set(selection) == {"version", "fields", "language", "script"}
        and selection["version"]
        == table["version"]
        == checksum({k: v for k, v in table.items() if k != "version"}),
        "校准版本不符或未配置",
    )
    for dim in ("language", "script"):
        require(
            isinstance(selection[dim], str) and 0 < len(selection[dim]) <= 128,
            "校准维度无效",
        )
    fields = selection["fields"]
    require(
        isinstance(fields, dict)
        and set(fields) == {r["key"] for r in regions}
        and all(isinstance(t, str) and 0 < len(t) <= 128 for t in fields.values()),
        "校准字段与区域不符",
    )
    minimum = table["min_samples"]
    require(type(minimum) is int and minimum >= 2, "校准样本数无效")
    tables = {}
    for group in table["groups"]:
        key = identity(group)
        require(
            key not in tables and all(isinstance(k, str) and k for k in key),
            "校准维度不完整或重复",
        )
        for b, v in group["bins"].items():
            require(
                b in {str(n) for n in range(10)}
                and all(type(v[k]) is int for k in ("n", "originals", "correct"))
                and minimum <= v["originals"] <= v["n"]
                and 0 <= v["correct"] <= v["n"],
                "无效的校准表",
            )
        tables[key] = group["bins"]
    return tables


def apply_scores(result, selection, tables):
    for page in result["materials"]:
        for region in page["regions"]:
            answers = []
            for c in region["candidates"]:
                k = identity(
                    {
                        **c,
                        "revision": str(c["revision"])
                        if c.get("revision") is not None
                        else None,
                        "language": selection["language"],
                        "script": selection["script"],
                        "field_type": selection["fields"][region["key"]],
                    }
                )
                score = lookup(tables, k, c["confidence"])
                c["calibrated_confidence"] = score
                if c["request_id"] == region.get("request_id"):
                    answers.append(score)
            region["calibrated_confidence"] = answers[0] if answers else None
            region["calibration_status"] = (
                "calibrated"
                if region["calibrated_confidence"] is not None
                else "unavailable"
            )
    result["calibration"] = selection
    return result
