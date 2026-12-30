"""How a service's own contract addresses the cells of its records."""


_CELL = {"row", "field", "confidence"}


def _object_arrays(schema):
    """(name, item fields) of every list of objects a result declares."""
    for name, declared in (schema.get("properties") or {}).items():
        items = declared.get("items") if isinstance(declared, dict) else None
        if isinstance(items, dict) and declared.get("type") == "array" and items.get("type") == "object":
            yield name, items.get("properties") or {}


def _main_table(lists, confidence, result):
    """The list the page shows as the table when the contract names none. The
    page follows the same rule (service-view-data.ts, resultLayout); both are
    tested with schemas/result-layout-cases.json."""
    tables = [name for name in lists if name != confidence]
    result = result if isinstance(result, dict) else {}
    filled = [name for name in tables if isinstance(result.get(name), list) and result[name]]
    candidates = filled or tables
    if not candidates:
        return "rows"
    cells = result.get(confidence)
    marked = {
        cell["field"]
        for cell in (cells if isinstance(cells, list) else [])
        if isinstance(cell, dict) and isinstance(cell.get("field"), str)
    }
    table, best = "rows" if "rows" in candidates else candidates[0], 0
    for name in candidates:
        matches = len(marked & set(lists[name]))
        if matches > best:
            table, best = name, matches
    return table


def page_layout(described, result=None):
    """Names the service's own contract gives the parts the standard page reads
    (services[].ui). Without a name both lists are found in the output schema by
    their shape and, where there are several, by the delivered `result`. So is a
    confidence list whose name the output schema does not declare."""
    ui = (described or {}).get("ui") or {}
    named, interaction = ui.get("result") or {}, ui.get("interaction") or {}
    schema = (described or {}).get("output_schema") or {}
    lists = dict(_object_arrays(schema))
    confidence = named.get("confidence")
    if confidence not in (schema.get("properties") or {}):
        confidence = next(
            (name for name, items in lists.items() if _CELL <= set(items)), confidence
        )
    return {
        "table": named.get("table") or _main_table(lists, confidence, result),
        "confidence": confidence or "confidence",
        "rows": interaction.get("rows", "rows"),
        "keys": interaction.get("cells", "keys"),
    }


def pending_cells(data, layout):
    """The cells to confirm in the data of an interaction, as the page finds them. A
    contract may name the list `cells`, which is also where all cells go. When none of
    them carries a key and `keys` is there, `keys` holds the cells to confirm."""
    named, keys = data.get(layout["keys"]), data.get("keys")
    named = named if isinstance(named, list) else []
    keyed = any(isinstance(c, dict) and isinstance(c.get("key"), str) for c in named)
    return keys if isinstance(keys, list) and not keyed else named


def first_row(rows):
    """Rows count from 1 unless they number themselves from 0, as on the page."""
    zero = bool(rows) and all(
        isinstance(row, dict) and row.get("row") == i and type(row.get("row")) is int
        for i, row in enumerate(rows)
    )
    return 0 if zero else 1


def cell_address(entry):
    """(row, field) of an entry in a confidence, pending or review list."""
    if not isinstance(entry, dict):
        return None
    if isinstance(entry.get("key"), str):
        row, separator, field = entry["key"].partition(":")
        if separator and row.isascii() and row.isdigit() and field:
            return int(row), field
    elif type(entry.get("row")) is int and isinstance(entry.get("field"), str):
        return entry["row"], entry["field"]
    return None


def row_values(row):
    """The business fields of a row, whether flat or under `values`."""
    if not isinstance(row, dict):
        return {}
    return row["values"] if isinstance(row.get("values"), dict) else row
