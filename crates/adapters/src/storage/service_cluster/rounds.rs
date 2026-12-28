//! The rounds that wait for an agent, reduced to what tells whether one can be claimed. Looking for
//! work happens at every wake-up of every executor and at every health report, so nothing here
//! hands out an input, a specification, a context or a delivery, however many rounds are waiting.
use super::{Outcome, Tx, Value, error};

/// The large parts of a request, taken off in one go: every other expression would unpack the
/// whole record again.
const LARGE: [&str; 7] = [
    "contract",
    "input",
    "files",
    "state",
    "result",
    "manifest",
    "worker_context",
];

/// Whose rounds an executor asks for, and the bindings that are in force by role. A round that was
/// made for another binding cannot be claimed.
pub struct Caller<'a> {
    pub principal: &'a str,
    pub bindings: &'a Value,
}

impl Tx<'_> {
    /// The waiting rounds, the oldest request first: `{id, progress_at, round}`. Without a caller
    /// these are the rounds of everybody, for the operator.
    pub fn rounds(&mut self, caller: Option<Caller>) -> Outcome<Vec<Value>> {
        self.round_window(caller, None, None)
    }

    /// Bound both the large JSON projection and the transfer. The cursor
    /// contains no grant and cannot change the authority or the binding.
    pub fn round_page(
        &mut self,
        caller: Caller,
        after: Option<(i64, &str)>,
        limit: usize,
    ) -> Outcome<Vec<Value>> {
        self.round_window(Some(caller), after, Some(limit.clamp(1, 200) as i64))
    }

    fn round_window(
        &mut self,
        caller: Option<Caller>,
        after: Option<(i64, &str)>,
        limit: Option<i64>,
    ) -> Outcome<Vec<Value>> {
        let (at, key) = after.unzip();
        let large: &[&str] = &LARGE;
        let principal = caller.as_ref().map(|c| c.principal);
        let bindings = caller.as_ref().map(|c| c.bindings);
        let rows = self
            .db
            .query(
                "WITH page AS MATERIALIZED (
                   SELECT key,(body->>'created_at')::bigint accepted,body
                   FROM runtime_record WHERE scope=$1 AND kind='request'
                   AND body->>'status' NOT IN ('cancelled','completed','failed')
                   AND body->>'status'='waiting_agent'
                   AND ($3::text IS NULL OR (body#>>'{round,binding,principal}'=$3
                    AND body#>'{round,binding}'=$4::jsonb->(body#>>'{round,role}')))
                   AND ($5::bigint IS NULL OR ((body->>'created_at')::bigint,key)>($5,$6::text))
                   ORDER BY (body->>'created_at')::bigint,key LIMIT $7::bigint),
                 wanted AS MATERIALIZED (
                  SELECT key,accepted,r->'progress_at' progress,r->'round' w
                  FROM (SELECT key,accepted,(body-$2::text[])#-'{round,input}'#-'{round,spec}'#-'{round,skill}'
                    #-'{round,discussion}'#-'{round,checkpoint}'#-'{round,progress,context}' r
                   FROM page OFFSET 0) slim)
                 SELECT jsonb_build_object('id',key,'created_at',accepted,'progress_at',progress,'round',
                  jsonb_strip_nulls(jsonb_build_object('id',w->'id','role',w->'role','turn',w->'turn',
                   'chosen',w->'chosen','grant',w->'grant','until',w->'until','recorded',w->'recorded',
                   'exempt',w->'exempt','setback',w->'setback',
                   'binding',jsonb_build_object('principal',w#>'{binding,principal}',
                    'model',w#>'{binding,model}','max_turns',w#>'{binding,max_turns}'),
                   'progress',jsonb_build_object('turn',w#>'{progress,turn}',
                    'calls',w#>'{progress,calls}'),
                   'calls',(SELECT jsonb_object_agg(e.key,jsonb_build_object('state',e.value->'state'))
                    FROM jsonb_each(CASE jsonb_typeof(w->'calls') WHEN 'object' THEN w->'calls' END) e),
                   'model_calls',(SELECT jsonb_object_agg(e.key,jsonb_build_object('state',e.value->'state'))
                    FROM jsonb_each(CASE jsonb_typeof(w->'model_calls') WHEN 'object'
                     THEN w->'model_calls' END) e))))
                 FROM wanted ORDER BY accepted,key",
                &[&self.scope, &large, &principal, &bindings, &at, &key, &limit],
            )
            .map_err(error)?;
        rows.iter()
            .map(|row| row.try_get(0).map_err(error))
            .collect()
    }
}
