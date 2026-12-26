//! At most one ready item per project. The worker owns no owner lease,
//! waits for no missing reservation, and yields after each small prefix.
use super::*;
use std::sync::{OnceLock, mpsc};

fn workers() -> &'static mpsc::Sender<ConnectionPool> {
    static READY: OnceLock<mpsc::Sender<ConnectionPool>> = OnceLock::new();
    READY.get_or_init(|| {
        let (send, recv) = mpsc::channel::<ConnectionPool>();
        let recv = Arc::new(Mutex::new(recv));
        for n in 0..3 {
            let inbox = recv.clone();
            std::thread::Builder::new()
                .name(format!("owner-index-{n}"))
                .spawn(move || {
                    loop {
                        let next = inbox.lock().unwrap().recv();
                        let Ok(pool) = next else { break };
                        if let Some(o) = pool.owners() {
                            o.consume(&pool);
                        }
                    }
                })
                .expect("owner publisher");
        }
        send
    })
}
impl Owners {
    pub(super) fn schedule(&self, pool: &ConnectionPool) {
        let Ok(mut s) = self.state.lock() else { return };
        if !s.scheduled
            && !s.failed
            && !s.stopping
            && matches!(s.pending.first_key_value(), Some((_, Some(_))))
        {
            s.scheduled = workers().send(pool.clone()).is_ok();
        }
    }
    fn consume(&self, pool: &ConnectionPool) {
        let Some(until) = self.state.lock().ok().and_then(|s| {
            if s.stopping || s.failed {
                return None;
            }
            let mut bytes = 0;
            let mut last = None;
            for (cursor, item) in s.pending.iter().take(8) {
                let Some(e) = item else { break };
                bytes += e.bytes;
                last = Some(*cursor);
                if bytes >= 1024 * 1024 {
                    break;
                }
            }
            last
        }) else {
            if let Ok(mut s) = self.state.lock() {
                s.scheduled = false;
            }
            self.schedule(pool);
            return;
        };
        if let Err(error) = self.flush_through(pool, until) {
            performance::record("owner.publish_retry", 0.);
            if error.code != "storage_busy" {
                eprintln!("DevDesk owner publication deferred: {}", error.code);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Ok(mut s) = self.state.lock() {
            s.scheduled = false;
        }
        self.schedule(pool);
    }
    pub(crate) fn stop(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.stopping = true;
        }
    }
}
impl Entry {
    pub(in crate::resource_commits) fn cursor(&self) -> u64 {
        self.receipt.cursor
    }
    pub(in crate::resource_commits) fn publish_events(&self, db: &Connection) -> Result<()> {
        for (id, target, kind, detail, time) in &self.delta.events {
            if *id == self.cursor() {
                continue;
            }
            db.prepare_cached("INSERT INTO events(id,target,kind,detail,time) VALUES(?,?,?,?,?)")
                .map_err(storage)?
                .execute(params![id, target, kind, detail, time])
                .map_err(sqlite_error)?;
        }
        Ok(())
    }
    pub(in crate::resource_commits) fn publish_step(
        &self,
        db: &Connection,
        key: &ResourceKey,
        expected: u64,
    ) -> Result<()> {
        let d = self
            .delta
            .step
            .as_ref()
            .ok_or_else(|| err("storage", "缺少步骤差量"))?;
        let changed=db.execute("UPDATE resource_versions SET revision=revision+1 WHERE kind='workflow_step' AND resource_id=? AND revision=?",params![key.id,expected]).map_err(storage)?;
        require(changed == 1, "发布步骤版本不连续")?;
        db.execute("UPDATE resource_versions SET revision=? WHERE kind='workflow_step_authority' AND resource_id=?",params![d.authority,key.id]).map_err(storage)?;
        if d.status_changed {
            db.execute("INSERT INTO resource_versions SELECT 'collection','workflow-capacity:'||(data->>'$.root_instance_id'),1 FROM governance_records WHERE id=? ON CONFLICT(kind,resource_id) DO UPDATE SET revision=revision+1",[&d.instance]).map_err(storage)?;
        }
        db.execute(
            "INSERT OR REPLACE INTO owner_rollup VALUES(?,?,?)",
            params![d.instance, d.revision, d.counts],
        )
        .map_err(storage)?;
        db.execute("INSERT INTO owner_step_index VALUES(?,?,?,?) ON CONFLICT(instance,ordinal) DO UPDATE SET revision=excluded.revision,body=excluded.body",params![d.instance,d.ordinal,d.revision,d.body]).map_err(storage)?;
        Ok(())
    }
}
