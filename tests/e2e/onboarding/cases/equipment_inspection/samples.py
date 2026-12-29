"""Draw synthetic equipment inspection sheets. The layout is fixed, the values are new in every run."""
from pathlib import Path

FONTS = Path("/System/Library/Fonts/Supplemental")
PRINT, BOLD, HAND = "Arial.ttf", "Arial Bold.ttf", "Bradley Hand Bold.ttf"
WIDTH, HEIGHT = 1200, 1600
INK, GREY, PAPER = (20, 20, 20), (110, 110, 110), (250, 249, 245)
# label, field name in the service result, value box as fractions of the sheet (x, y, w, h)
FIELDS = (
    ("Plant Area", "plant_area", (.30, .130, .24, .042)), ("Equipment No", "equipment_no", (.70, .130, .24, .042)),
    ("Motor Serial", "motor_serial", (.70, .260, .24, .042)), ("Pump Serial", "pump_serial", (.70, .330, .24, .042)),
    ("Outlet Pressure", "outlet_pressure", (.40, .560, .24, .042)), ("Bearing Temp", "bearing_temp", (.40, .630, .24, .042)),
    ("Vibration", "vibration", (.40, .700, .24, .042)), ("Run Hours", "run_hours", (.40, .770, .24, .042)),
)
# sheet file, its prefix in request.md, scale. H1 and H2 are sealed for the hold-out.
SHEETS = (("inspection-sheet-A.png", "a", 1.0), ("inspection-sheet-H1.png", "h1", 1.0), ("inspection-sheet-H2.png", "h2", 0.8))


def values(rng):
    # Written so that the local engine has one reading: no "C" (read as the degree sign) and no "EQ-" (read as "EQ=").
    return {
        "plant_area": f"{rng.choice(('NORTH', 'SOUTH', 'WEST'))} {rng.randint(2, 9)}",
        "equipment_no": f"EQ {rng.randint(1000, 9999)}", "motor_serial": f"MT-{rng.randint(10000, 99999)}",
        "pump_serial": f"PM-{rng.randint(10000, 99999)}", "outlet_pressure": f"{rng.randint(12, 48) / 10} MPa",
        "bearing_temp": f"{rng.randint(315, 352)} K", "vibration": f"{rng.randint(11, 48) / 10} mm/s",
        "run_hours": f"{rng.randint(300, 9800):04d} h",
    }


def sheets(rng, values=values, fields=FIELDS, names=SHEETS):
    """The cases that change or extend this service pass their own fields, values and file names."""
    return {name: {"prefix": prefix, "scale": scale, "values": values(rng), "jitter": [(rng.randint(0, 10), rng.randint(-3, 3)) for _ in fields]}
            for name, prefix, scale in names}


def expectations(drawn):
    """What the request must state: the values as written, without their spaces."""
    return {f"{sheet['prefix']}.{key}": value.replace(" ", "") for sheet in drawn.values() for key, value in sheet["values"].items()}


def font(name, size):
    from PIL import ImageFont

    path = FONTS / name
    if not path.exists():
        raise SystemExit(f"画样例需要字体 {path}，目前只支持在 macOS 上准备")
    return ImageFont.truetype(str(path), size)


def boxes(pen, sheet, fields):
    for (title, key, (x, y, w, h)), (dx, dy) in zip(fields, sheet["jitter"], strict=True):
        left, top, right, bottom = x * WIDTH, y * HEIGHT, (x + w) * WIDTH, (y + h) * HEIGHT
        pen.rectangle((left, top, right, bottom), outline=GREY, width=2)
        pen.text((left - 14, (top + bottom) / 2), title, font=font(PRINT, 26), fill=INK, anchor="rm")
        pen.text((left + 16 + dx, (top + bottom) / 2 + dy), sheet["values"][key], font=font(HAND, 46), fill=(25, 40, 120), anchor="lm")


def finish(image, sheet, path):
    if sheet["scale"] != 1.0:
        from PIL import Image

        image = image.resize((round(WIDTH * sheet["scale"]), round(HEIGHT * sheet["scale"])), Image.LANCZOS)
    image.save(path)


def draw(path, sheet, fields=FIELDS, remarks=.87):
    from PIL import Image, ImageDraw

    image = Image.new("RGB", (WIDTH, HEIGHT), PAPER)
    pen = ImageDraw.Draw(image)
    label, bold = font(PRINT, 26), font(BOLD, 28)
    pen.rectangle((40, 40, WIDTH - 40, HEIGHT - 40), outline=INK, width=3)
    pen.text((WIDTH / 2, 95), "EQUIPMENT INSPECTION SHEET", font=font(BOLD, 44), fill=INK, anchor="mm")
    pen.text((WIDTH / 2, 150), "SAMPLE FORM  -  SYNTHETIC DATA", font=label, fill=GREY, anchor="mm")
    pen.text((80, .225 * HEIGHT), "Nameplate", font=bold, fill=INK)
    pen.text((80, .510 * HEIGHT), "Readings", font=bold, fill=INK)
    pen.rectangle((80, .262 * HEIGHT, .5 * WIDTH, .46 * HEIGHT), outline=GREY, width=2)
    pen.ellipse((.17 * WIDTH, .30 * HEIGHT, .33 * WIDTH, .42 * HEIGHT), outline=GREY, width=3)
    boxes(pen, sheet, fields)
    pen.text((80, remarks * HEIGHT), "Remarks: no abnormal noise, no leakage found", font=label, fill=GREY)
    finish(image, sheet, path)
