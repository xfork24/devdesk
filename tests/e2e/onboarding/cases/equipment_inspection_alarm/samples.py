"""The same sheet again, with new values and file names. The last column is worked out, not drawn."""
import scenario

FORM = scenario.samples_module("equipment_inspection_field")
FIELDS, draw = FORM.FIELDS, FORM.draw
SHEETS = (("inspection-sheet-D.png", "d", 1.0), ("inspection-sheet-H7.png", "h7", 1.0), ("inspection-sheet-H8.png", "h8", 0.8))
LIMIT = 2.8


def alarm(vibration):
    return "是" if float(vibration.split()[0]) > LIMIT else "否"


def sheets(rng):
    """Draws until the withheld sheets have both answers: a service that always says no must fail."""
    while True:
        drawn = FORM.sheets(rng, SHEETS)
        if {alarm(sheet["values"]["vibration"]) for sheet in drawn.values() if sheet["prefix"] != "d"} == {"是", "否"}:
            return drawn


def expectations(drawn):
    computed = {f"{sheet['prefix']}.vibration_alarm": alarm(sheet["values"]["vibration"]) for sheet in drawn.values()}
    return {**FORM.expectations(drawn), **computed}
