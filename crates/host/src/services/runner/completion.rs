//! 带业务写入的办结。请求账本和项目库是两个文件，分三步完成：
//!
//! 1. 账本核对办结的全部条件，保存步骤结果并记下提交点。此前到达的取消照常生效，什么都不写。
//! 2. 项目库在一个事务里写入全部状态，命令编号由请求和步号算出。
//! 3. 账本办结。此后到达的取消已经来不及。
//!
//! 在第 2、3 步之间中断时，请求停在提交点，恢复后先用命令编号查项目库：已经写入就办结，没有写入
//! 就重新提交。写入确定没有生效时离开提交点，期间登记的取消此时执行。
use super::*;
use devdesk_core::EntityBatch;
use kernel::completion::{self as rule, Write};

/// 一次带写入的办结，在三步之间不变的内容。
pub(super) struct Completion<'a> {
    pub next: &'a Value,
    pub step: u64,
    pub command: &'a str,
}

/// 第 2 步的结果。
pub(super) enum Outcome {
    Written(Vec<u64>),
    Conflict(Value),
}

impl<'a> Completion<'a> {
    fn effect(&self) -> &'a Value {
        &self.next["effect"]
    }

    pub fn run(&self, port: &Local<'_>, db: &mut Ledger) -> Result<()> {
        let Some(started) = self.open(port, db)? else {
            return Ok(());
        };
        match self.commit(port, &started) {
            Ok(Outcome::Conflict(receipt)) => self
                .close(port, db, &Outcome::Conflict(receipt))
                .or_else(|error| self.withdraw(port, db, error)),
            Ok(written) => self.close(port, db, &written),
            Err(error) => self.withdraw(port, db, error),
        }
    }

    /// 第 1 步。返回停在提交点的请求，请求已经停止或走到别的步骤时为 `None`。
    pub fn open(&self, port: &Local<'_>, db: &mut Ledger) -> Result<Option<Value>> {
        db.write(|tx| {
            let mut r = tx.load(&port.scope.request_id)?;
            if r["status"] != "running" || r["step"] != self.step {
                return Ok(None);
            }
            let intent = json!({"command_id":self.command,"digest":hash(self.effect()),
                "kind":"complete","step_result":self.next});
            if !r["intent"].is_null() {
                require(r["intent"] == intent, "重放操作不一致")?;
            }
            if rule::committing(&r) {
                return Ok(Some(r));
            }
            port.active(tx, &r)?;
            calls::project(tx, &mut r)?;
            // 先按办结后的样子核对一遍，写入生效之后不再有拒绝的理由。
            let mut done = r.clone();
            self.reduce(port, tx, &mut done, &Value::Null, &[])?;
            operations::check_terminal(tx, &done)?;
            operations::intent(tx, &r, self.command, self.effect())?;
            r["intent"] = intent;
            bind_ticket(&mut r, self.next);
            rule::begin(&mut r, self.command, now());
            let detail =
                json!({"attempt":self.next["progress"],"step":self.step,"kind":"complete"});
            tx.save(&mut r, "progress", detail)?;
            Ok(Some(r))
        })
    }

    /// 第 2 步。`Err` 不说明写入是否生效，由 `withdraw` 查清。
    pub fn commit(&self, port: &Local<'_>, started: &Value) -> Result<Outcome> {
        if let Some(known) = port.state_written(self.command, self.effect())? {
            return Ok(Outcome::Written(known));
        }
        if rule::cancel_waiting(started) {
            return Err(err("cancelled", "写入开始之前已登记取消"));
        }
        let writes = rule::writes(&started["contract"], self.effect())?;
        let wrote = port.commit_state(started, (self.command, self.effect()), &writes)?;
        Ok(match wrote {
            EntityBatch::Written(revisions) => Outcome::Written(revisions),
            EntityBatch::Missed(at) => {
                let missed: Vec<_> = at.into_iter().map(|n| writes[n]).collect();
                Outcome::Conflict(rule::conflicted(self.effect(), &missed)?)
            }
        })
    }

    /// 第 3 步。写入已经生效时只能办结：这里的任何错误都留在提交点重试。
    pub fn close(&self, port: &Local<'_>, db: &mut Ledger, outcome: &Outcome) -> Result<()> {
        let closed = db.write(|tx| self.settle(port, tx, outcome));
        match (outcome, closed) {
            (Outcome::Written(_), Err(error)) if !kernel::failure::class(&error).retried() => {
                let told = format!("业务状态已写入，办结未能记录：{}", error.message);
                Err(err("storage", told).with_context("completion", json!({"code":error.code})))
            }
            (_, closed) => closed,
        }
    }

    fn settle(&self, port: &Local<'_>, tx: &Tx<'_>, outcome: &Outcome) -> Result<()> {
        let mut r = tx.load(&port.scope.request_id)?;
        if r["step"] != self.step || !rule::committing(&r) {
            return Ok(());
        }
        let cancel = rule::leave(&mut r);
        let contract = r["contract"].clone();
        let writes = rule::writes(&contract, self.effect())?;
        let (receipt, revisions) = match (outcome, cancel) {
            (Outcome::Written(revisions), _) => {
                (rule::written(&writes, revisions), revisions.as_slice())
            }
            (Outcome::Conflict(_), Some(cancel)) => return stop(tx, &mut r, &cancel),
            (Outcome::Conflict(receipt), None) => (receipt.clone(), [].as_slice()),
        };
        self.reduce(port, tx, &mut r, &receipt, revisions)?;
        operations::receipt(tx, &r, self.command, &receipt)?;
        if r["status"] == "completed" {
            r["state_commit"] = json!(self.command);
            let files = json!({"files":self.effect()["files"]});
            return tx.save(&mut r, "request.completed", files);
        }
        let progress = r["progress"].clone();
        tx.save(&mut r, "progress", progress)
    }

    /// 第 2 步没有给出结果。项目库没有这个命令的回执时，写入没有发生。
    fn withdraw(&self, port: &Local<'_>, db: &mut Ledger, error: Error) -> Result<()> {
        match port.state_written(self.command, self.effect()) {
            Ok(Some(known)) => return self.close(port, db, &Outcome::Written(known)),
            Ok(None) => (),
            Err(doubt) => {
                return Err(
                    err("storage_busy", "业务写入的结果尚未核清，请求停在提交点")
                        .with_context("completion", json!({"code":error.code,"read":doubt.code})),
                );
            }
        }
        let stopped = db.write(|tx| {
            let mut r = tx.load(&port.scope.request_id)?;
            if let Some(cancel) = rule::leave(&mut r) {
                stop(tx, &mut r, &cancel)?;
                return Ok(true);
            }
            tx.replace(&r)?;
            Ok(false)
        })?;
        if stopped { Ok(()) } else { Err(error) }
    }

    /// 走完这一步。`receipt` 说有冲突时不办结，处理器凭回执重新计算。
    fn reduce(
        &self,
        port: &Local<'_>,
        tx: &Tx<'_>,
        r: &mut Value,
        receipt: &Value,
        revisions: &[u64],
    ) -> Result<()> {
        let facts = kernel::Facts::default();
        kernel::reduce(&port.scope, r, self.next, facts, now(), |r, op, effect| {
            require(op == Op::Complete, "这一步不是办结")?;
            if receipt["conflict"] != true {
                require(calls::settled(tx, r, true)?, "尚有未结束或未采纳的必要调用")?;
                finish(tx, r, effect)?;
                let contract = r["contract"].clone();
                let writes: Vec<Write<'_>> = rule::writes(&contract, effect)?;
                rule::remember(r, &writes, revisions);
            }
            r["receipt"] = receipt.clone();
            Ok(kernel::Next::Progress)
        })
        .map(|_| ())
    }
}

/// 执行提交点期间登记的取消。
fn stop(tx: &Tx<'_>, r: &mut Value, cancel: &Value) -> Result<()> {
    calls::cancel(tx, r, text(cancel, "by")?, &cancel["reason"])
}

#[cfg(test)]
#[path = "completion_tests.rs"]
mod tests;
