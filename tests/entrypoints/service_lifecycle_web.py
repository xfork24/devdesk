"""Role-isolated site visits. Only the site backend receives service grants."""

import json
import subprocess
import threading
from pathlib import Path

from domain_services import Website


def visit(person, out, **params):
    service = person.context["service"]
    site = Website({"participant": {service: person}})
    thread = threading.Thread(target=site.serve_forever, daemon=True)
    thread.start()
    try:
        config = {
            "url": site.url,
            "session": site.logins["participant"],
            "screenshot": str(out.resolve()) + ".png",
            **params,
        }
        run = subprocess.run(
            ["node", Path(__file__).with_name("service_lifecycle_site.mjs")],
            input=json.dumps(config),
            text=True,
            check=True,
            stdout=subprocess.PIPE,
            timeout=125,
        )
        return json.loads(run.stdout)
    finally:
        site.shutdown()
        thread.join(5)
        site.server_close()
