//! A scope-wide event feed: one global cursor across every request the caller may see, so an
//! external platform can follow all of its requests without one SSE stream per request.
use super::*;

/// Events returned per page. The caller pages by `next_cursor`.
pub(super) const PAGE: i64 = 128;
/// Longest a request may wait for news.
pub(super) const MAX_WAIT_SECONDS: u64 = 30;

pub(super) struct Page {
    pub(super) items: Vec<Value>,
    pub(super) item_cursors: Vec<u64>,
    /// Resume from here. It advances past events the caller may not see, so a page of
    /// invisible events never stalls the feed.
    pub(super) next_cursor: u64,
}

/// One page of events after `cursor` that `access` may see.
pub(super) fn page(tx: &Tx<'_>, access: &Access, cursor: u64) -> Result<Page> {
    let (entries, next_cursor) = entries(tx, access, cursor)?;
    let (item_cursors, items) = entries.into_iter().unzip();
    Ok(Page {
        items,
        item_cursors,
        next_cursor,
    })
}

/// Like [`page`], with each visible event's own global cursor, so a stream can name every
/// event (`id:`) and a client can resume right after it with `Last-Event-ID`.
pub(super) fn entries(
    tx: &Tx<'_>,
    access: &Access,
    cursor: u64,
) -> Result<(Vec<(u64, Value)>, u64)> {
    if cursor > tx.feed_head()? {
        return Err(err("invalid_params", "游标无效，请重新读取"));
    }
    let rows = tx.feed(&access.scope, cursor, PAGE)?;
    let mut next_cursor = cursor;
    let mut items = Vec::new();
    for (row, event, request) in rows {
        next_cursor = row;
        if access.check(&request).is_ok() {
            items.push((row, event));
        }
    }
    Ok((items, next_cursor))
}

pub(super) fn wait_seconds(q: &std::collections::HashMap<String, String>) -> Result<u64> {
    match q.get("wait") {
        None => Ok(0),
        Some(v) => Ok(v
            .parse::<u64>()
            .map_err(|_| invalid())?
            .min(MAX_WAIT_SECONDS)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, scope: &str, owner: &str) -> Value {
        json!({"id":id,"source":"demo","scope":scope,"organization":null,"status":"running","revision":0,
            "subject":"user","owner":owner,"decisions":[],"files":[],"calls":[],"workflows":[]})
    }
    fn caller(scope: &str, owner: &str, local: bool) -> Access {
        Access {
            organization: None,
            subject: "user".into(),
            owner: owner.into(),
            role: if local { "operator" } else { "requester" }.into(),
            scope: scope.into(),
            source: "demo".into(),
            local,
        }
    }
    fn record(db: &mut Ledger, r: &mut Value, kind: &str) {
        db.write(|tx| tx.save(r, kind, json!({}))).unwrap();
    }

    #[test]
    fn the_cursor_is_global_monotonic_and_pages_resume_without_repeats() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let (mut a, mut b) = (request("a", "s", "o"), request("b", "s", "o"));
        record(&mut db, &mut a, "request.started");
        record(&mut db, &mut b, "request.started");
        record(&mut db, &mut a, "request.progress");
        let me = caller("s", "o", false);
        let first = page(&db.read(), &me, 0)?;
        assert_eq!(first.items.len(), 3);
        assert_eq!(first.item_cursors.len(), 3);
        for (i, &cursor) in first.item_cursors.iter().enumerate() {
            assert_eq!(page(&db.read(), &me, cursor)?.items, first.items[i + 1..]);
        }
        let order: Vec<_> = first
            .items
            .iter()
            .map(|e| e["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            order,
            ["a", "b", "a"],
            "events of different requests interleave in write order"
        );
        assert!(page(&db.read(), &me, first.next_cursor)?.items.is_empty());
        record(&mut db, &mut b, "request.completed");
        let next = page(&db.read(), &me, first.next_cursor)?;
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0]["type"], "request.completed");
        assert!(next.next_cursor > first.next_cursor);
        Ok(())
    }

    #[test]
    fn the_feed_is_isolated_by_scope_and_by_owner() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let mut mine = request("mine", "s", "me");
        let mut theirs = request("theirs", "s", "them");
        let mut other_scope = request("elsewhere", "t", "me");
        record(&mut db, &mut mine, "request.started");
        record(&mut db, &mut theirs, "request.started");
        record(&mut db, &mut other_scope, "request.started");
        let out = page(&db.read(), &caller("s", "me", false), 0)?;
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0]["request_id"], "mine");
        assert_eq!(
            out.next_cursor, 2,
            "the cursor still passes the other owner's event"
        );
        assert_eq!(
            page(&db.read(), &caller("s", "me", true), 0)?.items.len(),
            2,
            "the Host operator sees the whole scope"
        );
        Ok(())
    }

    #[test]
    fn a_cursor_from_the_future_is_rejected_and_wait_is_capped() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let db = Ledger::open(&w)?;
        let refused = page(&db.read(), &caller("s", "o", false), 5)
            .err()
            .expect("future cursor");
        assert_eq!(refused.code, "invalid_params");
        let q = |v: &str| std::collections::HashMap::from([("wait".to_owned(), v.to_owned())]);
        assert_eq!(wait_seconds(&q("5"))?, 5);
        assert_eq!(wait_seconds(&q("9999"))?, MAX_WAIT_SECONDS);
        assert!(wait_seconds(&q("soon")).is_err());
        assert_eq!(wait_seconds(&Default::default())?, 0);
        Ok(())
    }
}
