#!/usr/bin/env python3
"""Recover the cancelled/archived domain-onboarding flow (cbe1805e / 157c67fe / 3f07cfd2).

Run this script ONLY while devdesk-host is STOPPED, then start devdesk-host.
"""
import json
import os
import shutil
import sqlite3
import tempfile
import time
import zipfile
from pathlib import Path

BASE = Path("/Users/hengliu/workspace/devdesk/data")
OB_DIR = BASE / "domain-onboarding/projects/f8baf958-14d8-49db-b633-63f3dacb7fa0"
SD_DB = BASE / "software-development/projects/cba0f582-fac1-4a52-a837-624c9c542f2d/project.sqlite3"
PKG_DB = BASE / "core/domain-packages.sqlite3"
SVC_DB = BASE / "core/domain-services.sqlite3"

PARENT_ID = "cbe1805e-2c0f-4538-b090-703c0486c2cc"
CHILD_ID = "fc9c70ff-3c97-4a67-8a00-ba5046174c3c"
WORKFLOW_ID = "157c67fe-71f6-e509-63dc-83697429f017"
CONTROLLER_ID = "37006306-8fae-9e6a-9591-8f3b8fa8ecd7"
DEL_ID = "3f07cfd2cd5f84507af60b01d7ebe10e7a768da199f48ffa787ab12b483f7993"
SD_PROJECT_ID = "cba0f582-fac1-4a52-a837-624c9c542f2d"
NOW_MS = int(time.time() * 1000)


def get_active_sd_digest() -> str:
    conn = sqlite3.connect(str(PKG_DB))
    try:
        row = conn.execute(
            "SELECT digest, epoch FROM enabled_domains WHERE domain_id='software-development'"
        ).fetchone()
        if not row:
            raise RuntimeError("enabled_domains has no software-development entry")
        digest, epoch = row
        conn.execute(
            "UPDATE domain_projects SET digest=? WHERE project=?",
            (digest, SD_PROJECT_ID),
        )
        conn.commit()
        print(f"[1/4] Active software-development digest={digest[:12]}... epoch={epoch} (synced domain_projects)")
        return digest
    finally:
        conn.close()


def restore_domain_onboarding() -> None:
    pack_bak = OB_DIR / f"workflows/{PARENT_ID}.pack.bak.20261218"
    pack_live = OB_DIR / f"workflows/{PARENT_ID}.pack"
    src_pack = pack_bak if pack_bak.exists() else pack_live

    conn = sqlite3.connect(str(OB_DIR / "project.sqlite3"))
    try:
        cur = conn.cursor()
        all_trigs = cur.execute("SELECT name, sql FROM sqlite_master WHERE type='trigger'").fetchall()

        with tempfile.TemporaryDirectory() as td:
            pack_db_path = None
            if src_pack.exists():
                with zipfile.ZipFile(src_pack) as z:
                    z.extract("feature.sqlite3", td)
                    for name in z.namelist():
                        if name in ("feature.sqlite3", "feature.json") or name.endswith("/"):
                            continue
                        if name.startswith("objects/"):
                            sha = name.split("/", 1)[1]
                            if len(sha) != 64:
                                continue
                            dest = OB_DIR / "payloads" / "objects" / sha[:2] / sha[2:4] / sha
                        else:
                            dest = OB_DIR / name
                        if not dest.exists():
                            dest.parent.mkdir(parents=True, exist_ok=True)
                            with z.open(name) as src, open(dest, "wb") as dst:
                                shutil.copyfileobj(src, dst)
                pack_db_path = os.path.join(td, "feature.sqlite3")
                cur.execute("ATTACH DATABASE ? AS packdb", (pack_db_path,))

            cur.execute("BEGIN IMMEDIATE")
            for name, _ in all_trigs:
                cur.execute(f"DROP TRIGGER {name}")

            if pack_db_path:
                tables = [
                    "history_blocks", "payload_pack_objects", "governance_records",
                    "sessions", "turns", "interactions", "proposals", "resource_versions",
                    "executions", "conversation_events", "workflow_display_headers",
                    "workflow_display_steps", "snapshots", "extension_operations",
                    "extension_resources", "extension_state", "source_definitions",
                    "artifacts", "operations", "events",
                ]
                for t in tables:
                    p_cols = [r[1] for r in cur.execute(f"PRAGMA packdb.table_info({t})").fetchall()]
                    m_cols = [r[1] for r in cur.execute(f"PRAGMA main.table_info({t})").fetchall()]
                    common = [c for c in p_cols if c in m_cols]
                    if common:
                        cols_sql = ",".join(common)
                        cur.execute(
                            f"INSERT OR IGNORE INTO main.{t} ({cols_sql}) SELECT {cols_sql} FROM packdb.{t}"
                        )

            for tbl in (
                "feature_pack_history",
                "feature_pack_objects",
                "feature_pack_members",
                "feature_cuts",
                "feature_archives",
            ):
                cur.execute(f"DELETE FROM {tbl} WHERE feature_id=?", (PARENT_ID,))

            # Restore workflow_instance 157c67fe -> running
            wi_row = cur.execute(
                "SELECT revision, data FROM governance_records WHERE id=? ORDER BY revision DESC LIMIT 1",
                (WORKFLOW_ID,),
            ).fetchone()
            wi_rev, wi_data = wi_row[0], json.loads(wi_row[1])
            wi_data["status"] = "running"
            wi_data["cancel_requested"] = False
            for s in wi_data.get("steps", []):
                if s.get("status") in ("cancelled", "pending") and s.get("started") is None:
                    s["status"] = "queued"
                    s["finished"] = None
                    s["reason"] = ""
            cur.execute(
                "UPDATE governance_records SET data=? WHERE id=? AND revision=?",
                (json.dumps(wi_data, ensure_ascii=False, separators=(",", ":")), WORKFLOW_ID, wi_rev),
            )

            # Restore workflow_display_headers & steps
            for iid, rec in cur.execute(
                "SELECT instance_id, record FROM workflow_display_headers WHERE instance_id=?",
                (WORKFLOW_ID,),
            ).fetchall():
                hd = json.loads(rec)
                target = hd["data"] if isinstance(hd.get("data"), dict) else hd
                target["status"] = "running"
                target["cancel_requested"] = False
                cur.execute(
                    "UPDATE workflow_display_headers SET record=? WHERE instance_id=?",
                    (json.dumps(hd, ensure_ascii=False, separators=(",", ":")), iid),
                )
            for eid, sdata in cur.execute(
                "SELECT execution_id, data FROM workflow_display_steps WHERE instance_id=?",
                (WORKFLOW_ID,),
            ).fetchall():
                sd = json.loads(sdata)
                if sd.get("status") in ("cancelled", "pending") and sd.get("started") is None:
                    sd["status"] = "queued"
                    sd["finished"] = None
                    sd["reason"] = ""
                    cur.execute(
                        "UPDATE workflow_display_steps SET data=? WHERE instance_id=? AND execution_id=?",
                        (json.dumps(sd, ensure_ascii=False, separators=(",", ":")), WORKFLOW_ID, eid),
                    )

            # Re-activate controller 37006306
            wc_row = cur.execute(
                "SELECT revision, data FROM governance_records WHERE id=? ORDER BY revision DESC LIMIT 1",
                (CONTROLLER_ID,),
            ).fetchone()
            wc_rev, wc_data = wc_row[0], json.loads(wc_row[1])
            wc_data["status"] = "active"
            wc_data["run_state"] = "waiting"
            wc_data["wait_deadline"] = NOW_MS + 3000
            cur.execute(
                "UPDATE governance_records SET data=? WHERE id=? AND revision=?",
                (json.dumps(wc_data, ensure_ascii=False, separators=(",", ":")), CONTROLLER_ID, wc_rev),
            )

            # Reset out:3f07 -> offered & restore job:3f07
            out_rev, proj_id, owner_id, out_val = cur.execute(
                "SELECT revision, project_id, owner_id, value FROM extension_state WHERE extension_id='devdesk.workflow.delegation.v1' AND key=?",
                (f"out:{DEL_ID}",),
            ).fetchone()
            out_obj = json.loads(out_val)
            out_obj["status"] = "offered"
            for k in ("service_stop", "delivery", "reason", "diagnostic", "diagnostic_message", "start_command"):
                out_obj.pop(k, None)
            cur.execute(
                "UPDATE extension_state SET revision=?, updated_at=?, value=? WHERE extension_id='devdesk.workflow.delegation.v1' AND key=?",
                (out_rev + 1, NOW_MS, json.dumps(out_obj, ensure_ascii=False, separators=(",", ":")), f"out:{DEL_ID}"),
            )
            cur.execute(
                """INSERT OR REPLACE INTO extension_state (extension_id, key, value, revision, updated_at, project_id, owner_id)
                   VALUES ('devdesk.workflow.delegation.v1', ?, ?, 1, ?, ?, ?)""",
                (f"job:{DEL_ID}", json.dumps(DEL_ID), NOW_MS, proj_id, owner_id),
            )

            for _, sql in all_trigs:
                cur.execute(sql)

            conn.commit()
            if pack_db_path:
                cur.execute("DETACH DATABASE packdb")
        if pack_live.exists():
            pack_live.unlink()
        print("[2/4] Restored domain-onboarding workflow 157c67fe=running, controller=active, out:3f07=offered")
    finally:
        conn.close()


def restore_chec_integration() -> None:
    conn = sqlite3.connect(str(SD_DB))
    try:
        cur = conn.cursor()
        cur.execute("BEGIN IMMEDIATE")
        in_rev, in_val = cur.execute(
            "SELECT revision, value FROM extension_state WHERE extension_id='devdesk.workflow.delegation.v1' AND key=?",
            (f"in:{DEL_ID}",),
        ).fetchone()
        in_obj = json.loads(in_val)
        in_obj["status"] = "ready"
        for k in ("delivery", "target_epoch", "target_domain", "selection", "owner_revision", "start_digest", "start_command", "target_root"):
            in_obj.pop(k, None)
        cur.execute(
            "UPDATE extension_state SET revision=?, updated_at=?, value=? WHERE extension_id='devdesk.workflow.delegation.v1' AND key=?",
            (in_rev + 1, NOW_MS, json.dumps(in_obj, ensure_ascii=False, separators=(",", ":")), f"in:{DEL_ID}"),
        )
        conn.commit()
        print(f"[3/4] Reset chec-integration in:3f07=ready (rev {in_rev + 1})")
    finally:
        conn.close()


def restore_domain_services(sd_digest: str) -> None:
    conn = sqlite3.connect(str(SVC_DB))
    try:
        cur = conn.cursor()
        cur.execute("BEGIN IMMEDIATE")

        b_updated = 0
        for k, v in cur.execute("SELECT k, v FROM entries WHERE kind='binding'").fetchall():
            obj = json.loads(v)
            svc_name = obj.get("service") or (obj.get("target") or {}).get("service", "")
            if svc_name.startswith("software-development.") and obj.get("digest") != sd_digest:
                obj["digest"] = sd_digest
                cur.execute(
                    "UPDATE entries SET v=? WHERE kind='binding' AND k=?",
                    (json.dumps(obj, ensure_ascii=False, separators=(",", ":")), k),
                )
                b_updated += 1

        c_body = json.loads(cur.execute("SELECT body FROM requests WHERE id=?", (CHILD_ID,)).fetchone()[0])
        c_rev = c_body["revision"] + 1
        c_body["status"] = "running"
        c_body["digest"] = sd_digest
        c_body["cancelled_by"] = None
        c_body["error"] = None
        c_body["pending"] = None
        c_body["intent"] = None
        c_body["wake_at"] = None
        c_body["revision"] = c_rev
        if isinstance(c_body.get("state"), dict):
            c_body["state"]["status"] = "waiting"
        cur.execute(
            "UPDATE requests SET status='running', updated=?, body=? WHERE id=?",
            (NOW_MS, json.dumps(c_body, ensure_ascii=False, separators=(",", ":")), CHILD_ID),
        )
        c_ev = {
            "detail": {"reason": "offline_full_recovery"},
            "request_id": CHILD_ID,
            "revision": c_rev,
            "seq": c_rev,
            "status": "running",
            "time_ms": NOW_MS,
            "type": "request.resumed",
        }
        cur.execute(
            "INSERT INTO events (request, seq, body) VALUES (?, ?, ?)",
            (CHILD_ID, c_rev, json.dumps(c_ev, ensure_ascii=False, separators=(",", ":"))),
        )

        p_body = json.loads(cur.execute("SELECT body FROM requests WHERE id=?", (PARENT_ID,)).fetchone()[0])
        p_rev = p_body["revision"] + 1
        p_body["status"] = "running"
        p_body["cancelled_by"] = None
        p_body["error"] = None
        p_body["pending"] = None
        p_body["intent"] = None
        p_body["wake_at"] = None
        p_body["revision"] = p_rev
        for b_val in (p_body.get("branches") or {}).values():
            b_val["status"] = "running"
            b_val["cursor"] = c_rev
        for call in (p_body.get("calls") or []):
            if call.get("child") == CHILD_ID:
                call["status"] = "running"
                call["cursor"] = c_rev
        if isinstance(p_body.get("state"), dict):
            p_body["state"]["phase"] = "poll"
            p_body["state"]["status"] = "running"
            p_body["state"]["ticket"] = {
                "call_key": "delivery",
                "call_revision": 1,
                "definition": "fa82cd21-6397-f4c5-a0d2-532b1f25d88e",
                "delegation_id": DEL_ID,
                "entry": "sdk.domain-package.v2",
                "request_key": "pile-driving",
                "request_revision": 1,
                "service": "software-development.package-delivery",
                "status": "offered",
            }
        cur.execute(
            "UPDATE requests SET status='running', updated=?, body=? WHERE id=?",
            (NOW_MS, json.dumps(p_body, ensure_ascii=False, separators=(",", ":")), PARENT_ID),
        )
        p_ev = {
            "detail": {"reason": "offline_full_recovery"},
            "request_id": PARENT_ID,
            "revision": p_rev,
            "seq": p_rev,
            "status": "running",
            "time_ms": NOW_MS,
            "type": "request.resumed",
        }
        cur.execute(
            "INSERT INTO events (request, seq, body) VALUES (?, ?, ?)",
            (PARENT_ID, p_rev, json.dumps(p_ev, ensure_ascii=False, separators=(",", ":"))),
        )
        conn.commit()
        print(f"[4/4] Synced {b_updated} bindings, resumed fc9c70ff (rev {c_rev}) & cbe1805e (rev {p_rev})")
    finally:
        conn.close()


if __name__ == "__main__":
    sd_digest = get_active_sd_digest()
    restore_domain_onboarding()
    restore_chec_integration()
    restore_domain_services(sd_digest)
    print("DONE. Now start devdesk-host.")
