"""Orders with targets made by `devdesk-domain target init`, over HTTPS and with the default
questions. The targets refuse every call the published protocol schema does not describe, so
these orders also show that the Adapter sends nothing else.
"""

import json
import shutil
import subprocess

import runtime_saga
import runtime_saga_contract as contract
from domain_runtime import ROOT, until
from runtime_saga import Order, Target, adapter
from runtime_saga_scenes import cancel, main
from runtime_saga_targets import adopt

CLI = ROOT / "sdk/domain/cli/devdesk-domain.mjs"


def package(directory, manifest):
    """The contract holds the stock for two minutes, which a busy machine meets as well."""
    contract.package(directory, manifest)
    manifest["services"][0]["transactions"] = declared()


def declared():
    rules = contract.contract()
    # The two refunds of the order below.
    rules["charge"]["saga"]["undo_parts"] = [4000, 6000]
    return rules


class KitTarget(Target):
    """A target from the template. Only its configuration is changed."""

    def __init__(self, pool, directory, name, number, endpoint):
        self.home = directory / "kit"
        self.binding = directory / "binding.json"
        subprocess.run(
            ["node", CLI, "target", "init", self.home, "--name", name], check=True
        )
        path = self.home / "target.config.json"
        config = json.loads(path.read_text())
        config.update(
            merchant="acme",
            url=endpoint.replace("http:", "https:"),
            listen={"host": "127.0.0.1", "port": number},
            tls=pool.target_options["tls"],
        )
        config["capabilities"]["probe"] = None
        path.write_text(json.dumps(config))
        # The deployment has made the credential already. `setup` keeps what it finds.
        (self.home / "data").mkdir(mode=0o700)
        credential = json.loads((directory / "secret.json").read_text())
        (self.home / "data/credential").write_text(credential + "\n")
        self.run("setup")
        self.command = ["node", "target.mjs", "start"]
        self.pool, self.directory = pool, self.home
        self.log = (pool.out / f"{name}-target.log").open("w")
        self.start()
        self.publish()

    def run(self, *command):
        return subprocess.run(
            ["node", "target.mjs", *command],
            cwd=self.home,
            check=True,
            capture_output=True,
            text=True,
        ).stdout

    def start(self):
        self.process = subprocess.Popen(
            self.command, cwd=self.directory, stdout=self.log, stderr=self.log
        )
        self.pool.callback(runtime_saga.stop, self.process)
        until(lambda: "已在" in self.said())

    def said(self):
        return (self.pool.out / f"{self.name()}-target.log").read_text()

    def name(self):
        return self.home.parent.name

    def publish(self):
        shutil.copyfile(self.home / "data/route.json", self.binding)
        return json.loads(self.binding.read_text())


def books(pool, *names):
    """What the targets themselves have booked: (action, units, original, receipt)."""
    return [
        (entry["action"], entry["units"], entry["original"], entry["receipt"])
        for name in names
        for entry in json.loads(pool.targets[name].run("ledger"))
    ]


def sums(entries, before):
    """Units per action of what is new since `before`."""
    totals = {}
    for action, units, *_ in [e for e in entries if e not in before]:
        totals[action] = totals.get(action, 0) + units
    return totals


def understood(pool):
    """No call of the Adapter was turned away as another protocol or another content."""
    for target in pool.targets.values():
        turned_away = [
            line
            for line in target.said().splitlines()
            if " 400 " in line or " 409 " in line
        ]
        assert not turned_away, turned_away


def preflight(pool):
    """What the guide tells the operator to run with the files the target has written."""
    [package] = pool.cfg["packages"].values()
    config = pool.root / "adapter.json"
    config.write_text(
        json.dumps(
            dict(
                pool.cfg,
                adapter_identity={"principal": "dispatcher", "role": "adapter"},
                adapter_keys=pool.secrets,
            )
        )
    )
    done = subprocess.run(
        ["node", CLI, "preflight", package, "--target", config, "--host", pool.host],
        check=True,
        capture_output=True,
        text=True,
    )
    assert json.loads(done.stdout)["checked"] is True, done.stdout
    config.unlink()


def completed(pool):
    """Charged once, although the bank is killed right after the approval."""
    preflight(pool)
    before = books(pool, "bank", "stock", "sales")
    order = Order(pool)
    order.approve("reserve")
    order.approve("charge")
    pool.targets["bank"].crash()
    pool.targets["bank"].start()
    order.approve("record")
    order.approve("confirm")
    assert order.wait()["op"] == "completed", order.events
    booked = sums(books(pool, "bank", "stock", "sales"), before)
    assert booked == {"reserve": 1, "charge": 10000, "record": 1, "confirm": 10000}, (
        booked
    )
    understood(pool)
    return {"booked": booked, "events": order.events}


def renewed_and_refunded(pool):
    """The bank changes its key between the charge and the refund. The refunds go out under the
    new certificate and return the entry of the old one, first with receipts of the old key and
    then with receipts of the new one."""
    before = books(pool, "bank", "stock", "sales")
    bank = pool.targets["bank"]
    order = Order(pool)
    order.approve("reserve")
    order.approve("charge")
    order.wait()
    old = pool.cfg["saga_targets"]["bank"]
    bank.run("renew", "--rotate")
    route = bank.publish()
    assert route["public_key"] != old["public_key"]
    assert route["lineage"][-1]["public_key"] == old["public_key"]
    adopt(pool, "bank", route)
    pool.adapters = [adapter(pool), adapter(pool)]
    order.actor.url = pool.url
    cancel(order)
    order.approve("refund")
    order.wait()
    bank.run("adopt-key")
    order.approve("refund")
    order.approve("release")
    assert order.wait()["op"] == "cancelled", order.events
    entries = [e for e in books(pool, "bank", "stock", "sales") if e not in before]
    [charge] = [e for e in entries if e[0] == "charge"]
    refunds = [
        (units, original)
        for action, units, original, _ in entries
        if action == "refund"
    ]
    assert sorted(refunds) == [(4000, charge[3]), (6000, charge[3])], refunds
    understood(pool)
    return {"booked": sums(entries, []), "events": order.events}


CASES = {"completed": completed, "renewed_and_refunded": renewed_and_refunded}

if __name__ == "__main__":
    runtime_saga.Target = KitTarget
    Order.patience = 150
    main(__doc__, "kit", CASES, change=package, declared=declared(), tls=True)
