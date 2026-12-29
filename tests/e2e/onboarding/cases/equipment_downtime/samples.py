"""Draw synthetic downtime slips. The minutes are not on the slip; the service has to compute them."""
import scenario

BASE = scenario.samples_module("equipment_inspection")
FIELDS = (
    ("Slip No", "slip_no", (.40, .180, .30, .050)), ("Equipment No", "equipment_no", (.40, .280, .30, .050)),
    ("Stop Time", "stop_time", (.40, .420, .30, .050)), ("Restart Time", "restart_time", (.40, .520, .30, .050)),
    ("Cause", "cause", (.40, .660, .30, .050)),
)
SHEETS = (("downtime-slip-A.png", "a", 1.0), ("downtime-slip-H1.png", "h1", 1.0), ("downtime-slip-H2.png", "h2", 0.8))


def clock(minutes):
    return f"{minutes // 60:02d}:{minutes % 60:02d}"


def slip(rng):
    stop, minutes = rng.randint(6 * 60, 17 * 60), rng.randint(12, 290)
    return minutes, {
        "slip_no": f"DT-{rng.randint(10000, 99999)}", "equipment_no": f"EQ {rng.randint(1000, 9999)}",
        "stop_time": clock(stop), "restart_time": clock(stop + minutes), "cause": rng.choice(("BELT", "MOTOR", "POWER", "SEAL")),
    }


def sheets(rng):
    drawn = {}
    for name, prefix, scale in SHEETS:
        minutes, values = slip(rng)
        drawn[name] = {"prefix": prefix, "scale": scale, "values": values, "minutes": minutes,
                       "jitter": [(rng.randint(0, 10), rng.randint(-3, 3)) for _ in FIELDS]}
    return drawn


def expectations(drawn):
    return {**BASE.expectations(drawn), **{f"{sheet['prefix']}.minutes": str(sheet["minutes"]) for sheet in drawn.values()}}


def draw(path, sheet):
    from PIL import Image, ImageDraw

    image = Image.new("RGB", (BASE.WIDTH, BASE.HEIGHT), BASE.PAPER)
    pen = ImageDraw.Draw(image)
    label = BASE.font(BASE.PRINT, 26)
    pen.rectangle((40, 40, BASE.WIDTH - 40, BASE.HEIGHT - 40), outline=BASE.INK, width=3)
    pen.text((BASE.WIDTH / 2, 95), "EQUIPMENT DOWNTIME SLIP", font=BASE.font(BASE.BOLD, 44), fill=BASE.INK, anchor="mm")
    pen.text((BASE.WIDTH / 2, 150), "SAMPLE FORM  -  SYNTHETIC DATA", font=label, fill=BASE.GREY, anchor="mm")
    BASE.boxes(pen, sheet, FIELDS)
    pen.text((80, .85 * BASE.HEIGHT), "Stop and restart are on the same day, 24-hour clock", font=label, fill=BASE.GREY)
    BASE.finish(image, sheet, path)
