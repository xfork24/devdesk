"""The one definition of what a single recognition engine call takes.

The Host compiles in the same `limits.json` to split a request into calls, so a
service may submit any number of images and regions."""

import json
from pathlib import Path

RECOGNIZE = json.loads(
    Path(__file__).with_name("limits.json").read_text(encoding="utf-8")
)["recognize"]


def call_seconds(images, regions):
    """Working time of one engine call: starting the engines, then every region."""
    return RECOGNIZE["startup_seconds"] + images * regions * RECOGNIZE["region_seconds"]
