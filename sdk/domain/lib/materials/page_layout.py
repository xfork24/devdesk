"""How a service's own contract addresses the cells of its records."""


_CELL = {"row", "field", "confidence"}


def _object_arrays(schema):
    """(name, item fields) of every list of objects a result declares."""
    for name, declared in (schema.get("properties") or {}).items():
        items = declared.get("items") if isinstance(declared, dict) else None
        if isinstance(items, dict) and declared.get("type") == "array" and items.get("type") == "object":
            yield name, items.get("properties") or {}


def page_layout(described):
    """Names the service's own contract gives the parts the standard page reads
    (services[].ui). Without a name both lists are found in the output schema by
    their shape, as the page does (service-view-data.ts, resultLayout)."""
    ui = (described or {}).get("ui") or {}
    result, interaction = ui.get("result") or {}, ui.get("interaction") or {}
    found, tables = None, []
    schema = (described or {}).get("output_schema") or {}
    for name, items in _object_arrays(schema):
        if found is None and _CELL <= set(items):
            found = name
        else:
            tables.append(name)
    confidence = result.get("confidence") or found or "confidence"
    only = len(tables) == 1 and tables[0] != confidence
    return {
        "table": result.get("table") or (tables[0] if only else "rows"),
        "confidence": confidence,
        "rows": interaction.get("rows", "rows"),
        "keys": interaction.get("cells", "keys"),
    }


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
