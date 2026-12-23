"""Read freshly drawn sheets with the local engine the service will use.

The run is about the process. A sample the engine cannot read would miss the signed quality
policy for a reason no team can repair, so such a set is replaced before anything starts.
"""
import base64
import io
import json
import os
import random
import urllib.request

import scenario

URL = os.environ.get("DEVDESK_E2E_OLLAMA", "http://127.0.0.1:11434") + "/api/chat"
MODEL = os.environ.get("DEVDESK_LOCAL_OCR_MODEL", "glm-ocr:latest")
MARGINS = (0.0, 0.004)  # with and without the printed frame, as different region choices would crop


def read(image):
    packed = io.BytesIO()
    image.save(packed, "PNG")
    body = {"model": MODEL, "stream": False, "options": {"temperature": 0}, "messages": [
        {"role": "user", "content": "Text Recognition:", "images": [base64.b64encode(packed.getvalue()).decode()]}]}
    request = urllib.request.Request(URL, json.dumps(body).encode(), {"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=120) as reply:
            return json.load(reply)["message"]["content"].strip()
    except OSError as error:
        raise SystemExit(f"本机识别引擎不可用（{URL}，{MODEL}）：{error}") from error


def misread(case, seed, folder):
    """Fields the engine does not read as written, by sheet and name. Values are not returned."""
    from PIL import Image

    module, wrong = scenario.samples_module(case), []
    for name, sheet in module.sheets(random.Random(seed)).items():
        with Image.open(folder / name) as image:
            wide, high = image.size
            for _, key, (x, y, w, h) in module.FIELDS:
                for inset in MARGINS:
                    box = ((x + inset) * wide, (y + inset) * high, (x + w - inset) * wide, (y + h - inset) * high)
                    if read(image.crop(tuple(map(round, box)))).replace(" ", "") != sheet["values"][key].replace(" ", ""):
                        wrong.append(f"{name}/{key}")
                        break
    return wrong
