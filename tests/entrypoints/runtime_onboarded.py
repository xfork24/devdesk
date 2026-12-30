"""Put the package an onboarding run delivered into the cluster and place the Host's order again.

    runtime_onboarded.py --host HOST --out DIR --package ZIP --order ORDER.json --files A.png [B.png] --input JSON

ORDER.json is what `tests/live/onboarded_order.py --outside --out` wrote for the same files, by a service token of the
development Host. The Runtime and Control are stopped while the request waits for its review. Needs the local OCR model.
"""

import argparse
import base64
import json
import sys
import tempfile
from pathlib import Path

from domain_runtime import ROOT, infrastructure
from domain_services import uid, wait
from runtime_inspection_cluster import Cluster
from runtime_pool import Pool, shipped, stop

sys.path.insert(0, str(ROOT / "tests/live"))
from onboarded_order import digest, workbook  # noqa: E402


def upload(client, path):
    data = path.read_bytes()
    return client.rpc("upload", name=path.name, media_type="image/png",
                      content_base64=base64.b64encode(data).decode())["file_id"]


def collected(client, snapshot):
    books = {}
    for item in snapshot["files"]:
        if item["kind"] == "final":
            with client.stream("file", request_id=snapshot["request_id"], file_id=item["file_id"],
                               revision=item["revision"]) as reply:
                data = reply.read()
            assert digest(data) == item["sha256"], item["name"]
            books[item["name"]] = workbook(data)
    return books


def read(result):
    """What the caller reads from the pictures, without the file identities of either side."""
    return {"rows": [row["values"] for row in result["rows"]],
            "confidence": {(cell["file"], cell["row"], cell["field"]): cell["confidence"] or 0 for cell in result["confidence"]}}


def gap(one, other):
    """The widest difference of one cell's confidence. The local model itself varies a little between two readings."""
    assert one.keys() == other.keys()
    return max(abs(one[cell] - other[cell]) for cell in one)


def exercise(args):
    order = json.loads(args.order.read_text())
    service = order["service"]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with infrastructure(root) as (_, cfg), Pool(root, cfg, args, service) as pool:
            assert pool.scope["version"] == shipped(args.package, service)
            control, first = pool.start("control"), pool.start("runtime")
            client = Cluster(pool.url, pool.tokens["requester"], pool.scope)
            files = [upload(client, path) for path in args.files]
            asked = {"request_key": uid(), "input": args.input, "files": files, "interaction_mode": "interactive"}
            rid = client.rpc("submit", **asked)["request_id"]
            assert client.rpc("submit", **asked)["request_id"] == rid
            review = wait(client, rid, ["waiting_interaction"], timeout=240)["interaction"]
            stop(first)
            stop(control)
            pool.start("runtime")
            pool.start("control")
            client.url = pool.url
            assert client.rpc("get", request_id=rid)["interaction"] == review
            reply = {"command_id": uid(), "request_id": rid, "interaction_id": review["interaction_id"],
                     "revision": review["revision"], "action": "confirm", "answer": {"values": {}}}
            client.rpc("respond", **reply)
            client.rpc("respond", **reply)
            done = wait(client, rid, ["completed"], timeout=120)
            result, books = done["result"], collected(client, done)
            quiet = client.rpc("submit", **{**asked, "request_key": uid(), "interaction_mode": "none"})["request_id"]
            draft = wait(client, quiet, ["completed"], timeout=240)
            assert (result["sequence"], result["status"]) == (1, "formal")
            assert (draft["result"]["sequence"], draft["result"]["status"]) == (2, "draft")
            here, there, again = read(result), read(order["result"]), read(draft["result"])
            report = {"service": service, "version": pool.scope["version"], "package": pool.cfg["digest"],
                      "rows": here["rows"], "books": books, "silent": collected(client, draft),
                      "same_rows": here["rows"] == there["rows"], "confidence_gap": gap(here["confidence"], there["confidence"]),
                      "confidence_gap_between_two_cluster_orders": gap(here["confidence"], again["confidence"]),
                      "same_sheets": list(books.values()) == [file["sheets"] for file in order["files"]]}
            (pool.out / "onboarded.json").write_text(json.dumps(report, ensure_ascii=False, indent=1))
            print(json.dumps({k: v for k, v in report.items() if k not in ("rows", "books", "silent")}, ensure_ascii=False))
            assert report["same_rows"] and report["same_sheets"], here
            assert again["rows"] == here["rows"]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--order", type=Path, required=True)
    parser.add_argument("--files", type=Path, nargs="+", required=True)
    parser.add_argument("--input", type=json.loads, required=True)
    args = parser.parse_args()
    args.report, args.topology = args.package, "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    exercise(args)


if __name__ == "__main__":
    main()
