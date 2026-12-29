"""The inspection sheet with one more reading below the others. Everything else is drawn as before."""
import scenario

BASE = scenario.samples_module("equipment_inspection")
FIELDS = (*BASE.FIELDS, ("Lube Level", "lube_level", (.40, .840, .24, .042)))
SHEETS = (("inspection-sheet-B.png", "b", 1.0), ("inspection-sheet-H3.png", "h3", 1.0), ("inspection-sheet-H4.png", "h4", 0.8))
REMARKS = .91  # the new box takes the old place
expectations = BASE.expectations


def values(rng):
    return {**BASE.values(rng), "lube_level": f"{rng.randint(41, 98)} mm"}


def sheets(rng, names=SHEETS):
    return BASE.sheets(rng, values, FIELDS, names)


def draw(path, sheet):
    BASE.draw(path, sheet, FIELDS, REMARKS)
