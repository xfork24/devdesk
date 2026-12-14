"""Isolated two-project managed upgrade, old selection, pilot gate and rollback."""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4

from openpyxl import load_workbook
from release_smoke import (
    APP,
    ROOT,
    Invalid,
    Reports,
    compile_fixture,
    create_host,
    digest,
    exercise,
    generator,
    publish,
    wait_job,
)


def selection(client, project, epoch):
    return client.call(
        "query.project_configuration",
        project_id=project,
        domain_epoch=epoch,
        view="selection",
    )["configuration"]


def blocked(operation):
    try:
        operation()
    except Invalid as e:
        assert "试点" in str(e), e
    else:
        raise AssertionError("Admission fence did not reject a new request")


def browser(client, token, target, project, group, name, day, revision):
    _, left, right, expected, totals = generator.CASES[group]
    expected = [list(row) for row in expected]
    if revision == 2 and group == "holdout":
        # Independently calculated examples 7/3, 10/16 and 9/7.
        for row, value in zip(expected, [2.333, 0.625, 1.286], strict=True):
            row[-1] = value
    generator.create_case(target, name, (day, left, right, expected, totals))
    output = target / name / "rendered.xlsx"
    subprocess.run(
        [
            "node",
            Path(__file__).with_name("report_browser.mjs").resolve(),
            client.origin,
            project,
            output.parent,
            day,
            "upgrade",
        ],
        env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
        check=True,
        timeout=140,
    )
    sheet = load_workbook(output)["日报"]
    assert list(sheet.values) == list(
        load_workbook(output.with_name("预期日报.xlsx"))["日报"].values
    )
    assert sheet["E3"].number_format == ("0.000" if revision == 2 else "0.00")
    return digest(output.read_bytes())


def probe(host, web, output, drift, permission_probe=False):
    with tempfile.TemporaryDirectory(dir=output, prefix="isolated-") as tmp:
        folder = Path(tmp)
        archive = compile_fixture(folder)
        with create_host(folder, host, web) as (client, token):
            scope, first, initial = exercise(client, folder, archive)
            pilot = initial["project"]
            first_receipt = browser(
                client, token, output, pilot, "pilot", "first", "2026-12-16", 1
            )
            job = wait_job(client, scope, first, "handed_over")
            assert job["first"]["sha256"] == first_receipt
            print("Initial pilot received", flush=True)
            v1 = initial["epoch"]
            pilot_scope = {"project_id": pilot, "domain_epoch": v1}
            metadata = client.call("query.workspace", **pilot_scope)["active_project"]
            client.call(
                "project.configuration.update",
                **pilot_scope,
                target=pilot,
                expected_revision=metadata["revision"],
                command_id=uuid4().hex,
                payload={
                    **job["configuration"],
                    "manager_turn_timeout_minutes": 37,
                    "harness_permission_ref": "builtin-permission-harness-read-only:2"
                    if permission_probe
                    else "builtin-permission-harness-network-workspace:1",
                },
            )
            original = selection(client, pilot, v1)
            other = client.call(
                "domain.project.create",
                domain_id=APP,
                epoch=v1,
                title="Preserved",
                command_id=uuid4().hex,
            )["id"]
            other_scope = {"project_id": other, "domain_epoch": v1}
            prior = client.call("query.workspace", **other_scope)["active_project"]

            def configure(revision, minutes, epoch):
                client.call(
                    "project.configuration.update",
                    project_id=other,
                    domain_epoch=epoch,
                    target=other,
                    expected_revision=revision,
                    payload={
                        **job["configuration"],
                        "manager_turn_timeout_minutes": minutes,
                    },
                    command_id=uuid4().hex,
                )

            configure(prior["revision"], 18, v1)
            batch = Reports()
            batch.setUp()
            batch.plan["compute"]["scale"] = 3
            batch.plan["domain"].update(revision=2, version="2.0.0")
            if permission_probe:
                unaffected = selection(client, other, v1)
                try:
                    publish(client, scope, batch)
                except AssertionError as e:
                    assert "试点项目当前权限" in str(e) and "dispatch" in str(e), e
                    assert (
                        selection(client, pilot, v1) == original
                        and selection(client, other, v1) == unaffected
                    )
                    (output / "permission-refused.json").write_text(
                        json.dumps(
                            {"selection": original, "reason": str(e)},
                            ensure_ascii=False,
                            indent=2,
                        )
                    )
                    print(
                        "PASS missing dispatch authority blocked before adoption",
                        flush=True,
                    )
                    return
                raise AssertionError("Read-only pilot cannot dispatch work")
            if drift:

                def drift_selection(candidate):
                    assert set(candidate["baseline"]["projects"]) == {pilot, other}
                    revision = client.call("query.workspace", **other_scope)[
                        "active_project"
                    ]["revision"]
                    configure(revision, 23, v1)

                _, stale_root, refused = publish(client, scope, batch, drift_selection)
                assert (
                    refused["decision"]["status"] == "waiting_confirmation"
                    and "项目范围" in refused["error"]["message"]
                )
                (output / "refused.json").write_text(
                    json.dumps(
                        {"root": stale_root, **refused}, indent=2, ensure_ascii=False
                    )
                )
                assert selection(client, pilot, v1) == original
                print("Stale signed impact rejected before installation", flush=True)
            unaffected = selection(client, other, v1)
            _, root, released = publish(client, scope, batch)
            assert released["project"] == pilot and released["epoch"] > v1
            v2 = released["epoch"]
            base = released["candidate"]["baseline"]
            assert base["pilot"] == pilot and set(base["projects"]) == {pilot, other}
            assert selection(client, other, v2) == unaffected
            assert (
                released["candidate"]["manifest"]["previous"]["archive_sha256"]
                == initial["installed_digest"]
            )
            assert (
                selection(client, pilot, v2)["data"]["workflow_ref"]
                == APP + ".generate:2"
            )
            adopted = selection(client, pilot, v2)["data"]
            for key in (
                "harness_permission_ref",
                "manager_turn_timeout_minutes",
                "role_agent_bindings",
                "orchestration",
            ):
                assert adopted[key] == original["data"][key], key
            print("New revision adopted on original pilot only", flush=True)
        # Ensure the fence survives a full Host restart, with a fresh session.
        with create_host(folder, host, web) as (client, token):
            assert wait_job(client, scope, root, "awaiting_first") == released
            blocked(
                lambda: client.call(
                    "domain.project.create",
                    domain_id=APP,
                    epoch=v2,
                    title="Unexpected",
                    command_id=uuid4().hex,
                )
            )
            blocked(
                lambda: client.call(
                    "domain.activate",
                    digest=initial["installed_digest"],
                    epoch=v2,
                    force=True,
                )
            )
            blocked(lambda: configure(1, 49, v2))
            blocked(
                lambda: client.call(
                    "domain.entity.put",
                    project_id=other,
                    entity_id=str(uuid4()),
                    epoch=v2,
                    command_id=uuid4().hex,
                    expected_revision=0,
                    type_ref=APP + ".batch:1",
                    data={"materials": [], "day": batch.day, "revision": 1},
                )
            )
            second = browser(
                client, token, output, pilot, "holdout", "upgraded", "2026-12-17", 2
            )
            accepted = wait_job(client, scope, root, "handed_over")
            assert accepted["first"]["sha256"] == second
            legacy = browser(
                client, token, output, other, "holdout", "unaffected", "2026-12-17", 1
            )
            next_day = browser(
                client, token, output, pilot, "pilot", "next", "2026-12-18", 2
            )
            assert selection(client, other, v2) == unaffected
            print(
                "Fence persisted, received upgraded pilot and both successors",
                flush=True,
            )
            record = client.call("query.workflow_release", **scope, root=root)["items"][
                0
            ]
            params = dict(
                **scope,
                command_id=uuid4().hex,
                expected_revision=record["revision"],
                release_id=accepted["release_id"],
                action="rollback",
                reason="Restore original Standard and prior activation in isolated probe",
                archive_sha256=accepted["installed_digest"],
                previous_digest=initial["installed_digest"],
            )
            client.call("workflow.release.reconcile", **params)
            restored = wait_job(client, scope, root, "rolled_back")
            assert (
                restored["restored"]["active"]["digest"] == initial["installed_digest"]
            )
            epoch = restored["restored"]["active"]["epoch"]
            assert selection(client, pilot, epoch)["data"] == original["data"]
            assert selection(client, other, epoch) == unaffected
            prior = browser(
                client, token, output, pilot, "holdout", "restored", "2026-12-19", 1
            )
            rows = client.call(
                "query.domain.entities",
                project_id=pilot,
                epoch=epoch,
                types=[APP + ".workbook:1"],
            )["records"]
            assert {first_receipt, prior} == {row["data"]["sha256"] for row in rows}
            report = {
                "fixture": "synthetic",
                "pilot": pilot,
                "other": other,
                "initial": initial["installed_digest"],
                "candidate": accepted["installed_digest"],
                "initial_release": initial["release_id"],
                "upgrade_release": accepted["release_id"],
                "initial_approvals": initial["approvals"],
                "upgrade_approvals": accepted["approvals"],
                "impact": base,
                "history": restored["history"],
                "trial": accepted["candidate"]["trial"]["trial"],
                "first": accepted["first"],
                "stale_before_install": drift,
                "epochs": [v1, v2, epoch],
                "restored": restored["restored"],
                "received": [first_receipt, second, legacy, next_day, prior],
            }
            (output / "evidence.json").write_text(
                json.dumps(report, indent=2, ensure_ascii=False)
            )
            print(
                "PASS old selection retained, approvals locked, pilot, later work and rollback verified",
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--web", required=True, type=Path)
    parser.add_argument("--drift", action="store_true")
    parser.add_argument("--permission-probe", action="store_true")
    args = parser.parse_args()
    destination = ROOT / "target/domain-onboarding/upgrade-live"
    destination.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=destination))
    print("Evidence", run, flush=True)
    probe(
        args.host.resolve(), args.web.resolve(), run, args.drift, args.permission_probe
    )
