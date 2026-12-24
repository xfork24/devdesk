"""Judge hold-out cases by the quality policy the business signed.

Only the cells a service is uncertain about are measured: the cells of its
result table that carry a confidence entry. Every other cell and every other
result field must still equal the signed value."""

import json
from collections import Counter

from inputs import require
from page_layout import cell_address, first_row, page_layout, pending_cells, row_values


def same(left, right):
    """Equal values of the same kind: 5 equals 5.0, but "5" and true do not."""
    if type(left) in (int, float) and type(right) in (int, float):
        return left == right
    return json.dumps(left, sort_keys=True) == json.dumps(right, sort_keys=True)


def _position(field, value, other):
    """A row's own number moves when a row before it is missing."""
    return field == "row" and type(value) is int and type(other) is int


def _names(value):
    return isinstance(value, list) and all(isinstance(item, str) for item in value)


class Reading:
    """A delivered table, the confidence of its cells and what was pointed out
    to a person, addressed by position (from 0) and field."""

    def __init__(self, result, described, interactions):
        layout = page_layout(described, result)
        rows = result.get(layout["table"])
        self.rows = rows if isinstance(rows, list) else []
        base = first_row(self.rows)
        ui = (described or {}).get("ui") or {}
        threshold = (ui.get("result") or {}).get("threshold")
        self.confidence = {}
        self.flagged = set()
        for entry in result.get(layout["confidence"]) or []:
            address = cell_address(entry)
            if address:
                cell = (address[0] - base, address[1])
                score = entry.get("confidence")
                self.confidence[cell] = score
                if score is None or (threshold is not None and score <= threshold):
                    self.flagged.add(cell)
        lists = [result.get("pending")]
        lists.extend(pending_cells(data, layout) for data in interactions)
        for entries in lists:
            for entry in entries if isinstance(entries, list) else []:
                address = cell_address(entry)
                if address:
                    self.flagged.add((address[0] - base, address[1]))
        for index, row in enumerate(self.rows):
            for part in (row, row_values(row)):
                for value in part.values() if isinstance(part, dict) else []:
                    if _names(value):
                        self.flagged.update((index, field) for field in value)
        self.fields = {field for _, field in self.confidence}

    def measured(self, index, signed):
        """The signed fields of this row that carry a confidence entry."""
        return [f for f in signed if (index, f) in self.confidence]


def _aligned(signed, reading):
    """Pairs of signed and delivered rows, in order, with the fewest errors.
    None on either side is a missing or an extra row."""

    def lost(row):
        return sum(field in reading.fields for field in row_values(row)) or 1

    def differ(want, index):
        have = row_values(reading.rows[index])
        return sum(
            not same(value, have.get(field))
            for field, value in row_values(want).items()
            if field in reading.fields
        )

    rows, count = len(signed), len(reading.rows)
    # Rows without an error at the start need no search.
    head = 0
    while head < min(rows, count) and not differ(signed[head], head):
        head += 1
    best = {(rows, count): (0, None)}
    for i in range(rows, head - 1, -1):
        for j in range(count, head - 1, -1):
            if (i, j) == (rows, count):
                continue
            options = []
            if i < rows and j < count:
                cost = best[i + 1, j + 1][0] + differ(signed[i], j)
                options.append((cost, (i + 1, j + 1)))
            if i < rows:
                options.append((best[i + 1, j][0] + lost(signed[i]), (i + 1, j)))
            if j < count:
                options.append((best[i, j + 1][0] + lost(reading.rows[j]), (i, j + 1)))
            best[i, j] = min(options, key=lambda option: option[0])
    pairs, at = [(i, i) for i in range(head)], (head, head)
    while best[at][1]:
        after = best[at][1]
        pairs.append(
            (at[0] if after[0] > at[0] else None, at[1] if after[1] > at[1] else None)
        )
        at = after
    return pairs


def annotations(described, result):
    """Result fields that only describe the table's uncertain cells."""
    layout = page_layout(described, result)
    return {layout["table"], layout["confidence"], "pending"}


def differing_cells(signed, delivered):
    """How a list of records differs, by column and count, without a value."""
    records = lambda rows: isinstance(rows, list) and all(isinstance(r, dict) for r in rows)
    if not (records(signed) and records(delivered)):
        return ""
    if len(signed) != len(delivered):
        return "行数不同"
    found = Counter()
    for want, have in zip(signed, delivered, strict=True):
        want, have = row_values(want), row_values(have)
        found.update(
            field for field in {**want, **have} if not same(want.get(field), have.get(field))
        )
    return "、".join(f"{field} {count} 格" for field, count in sorted(found.items()))


def refuse_differing(differing):
    """Refuse a hold-out by every field that differs and how much, never by a
    value: whoever repairs it needs the whole list, and may not learn answers."""
    listed = "、".join(
        f"{field}（{detail}）" if detail else field for field, detail in differing.items()
    )
    require(
        not differing,
        f"留验结果有 {len(differing)} 个字段与独立预期不同：{listed}",
        next(iter(differing), ""),
    )


def evaluate(expected, result, described, interactions, differing=None):
    """Count the measured cells of one case. A case whose certain cells differ is
    refused, because no signed policy tolerates those. The caller refuses when it
    passes `differing`, which then names them."""
    table = page_layout(described, result)["table"]
    certain = Counter()
    reading = Reading(result, described, interactions)
    signed = expected.get(table) or []
    require(isinstance(signed, list), "留验预期的结果表须为数组", table)
    fields = matched = unflagged = 0
    for want, have in _aligned(signed, reading):
        if want is None or have is None:
            row = row_values(signed[want] if have is None else reading.rows[have])
            missing = sum(field in reading.fields for field in row) or len(row)
            fields += missing
            unflagged += missing
            continue
        delivered = row_values(reading.rows[have])
        values = row_values(signed[want])
        measured = set(reading.measured(have, values))
        for field, value in values.items():
            equal = same(value, delivered.get(field))
            if field in measured:
                fields += 1
                matched += equal
                unflagged += not equal and (have, field) not in reading.flagged
            else:
                # A list of field names marks cells; it is not a business value.
                certain[field] += not (
                    equal or _names(value) or _position(field, value, delivered.get(field))
                )
    refused = {
        field: f"{count} 格没有置信度而不同" for field, count in sorted(certain.items()) if count
    }
    if differing is None:
        refuse_differing(refused)
    else:
        differing.update(refused)
    return {"fields": fields, "matched": matched, "unflagged_errors": unflagged}


def summary(policy, measured):
    """Aggregate the hold-out cases of one trial against the signed policy."""
    fields = sum(m["fields"] for m in measured)
    matched = sum(m["matched"] for m in measured)
    unflagged = sum(m["unflagged_errors"] for m in measured)
    return {
        "policy": policy,
        "samples": len(measured),
        "fields": fields,
        "matched": matched,
        "accuracy": round(matched / fields, 6) if fields else None,
        "unflagged_errors": unflagged,
        "passed": len(measured) >= policy["min_samples"]
        and fields > 0
        and matched / fields >= policy["min_field_accuracy"]
        and unflagged <= policy["max_unflagged_errors"],
    }
