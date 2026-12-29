"""The same sheet as after the earlier change, with new values and file names."""
import scenario

FORM = scenario.samples_module("equipment_inspection_field")
FIELDS, expectations, draw = FORM.FIELDS, FORM.expectations, FORM.draw
SHEETS = (("inspection-sheet-C.png", "c", 1.0), ("inspection-sheet-H5.png", "h5", 1.0), ("inspection-sheet-H6.png", "h6", 0.8))


def sheets(rng):
    return FORM.sheets(rng, SHEETS)
