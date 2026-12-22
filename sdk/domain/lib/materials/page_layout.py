"""How a service's own contract addresses the cells of its records."""


def page_layout(described):
    """Names the service's own contract gives the parts the standard page reads
    (services[].ui). The defaults are the ones the page falls back to."""
    ui = (described or {}).get("ui") or {}
    result, interaction = ui.get("result") or {}, ui.get("interaction") or {}
    return {
        "table": result.get("table", "rows"),
        "confidence": result.get("confidence", "confidence"),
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
