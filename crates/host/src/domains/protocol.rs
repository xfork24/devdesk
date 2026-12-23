//! Delivery protocols: the rules one kind of cross-domain delegation adds on
//! top of the generic ledger (offer, admission, start, report, service calls).
//!
//! Generic delegation code asks [`of`] for the protocol of an entry and calls
//! its hooks; it never names an entry, a service kind or a contract field. An
//! entry no registered protocol serves is a plain delegation: schema-checked,
//! forwarded and reported as is.
use super::*;
use devdesk_core::{Engine, ExtensionRecord, PlatformToolRequest, workflow_delegation::OfferBasis};
use devdesk_domain::Result;

/// The error code a protocol returns when the delegating side must recover
/// before the delegation may advance. The scheduler retries it later.
pub(super) const SOURCE_RECOVERY: &str = "delegation_source_recovery";

/// How far the receiving side trusts evidence the other side produced.
/// `internal`: packages of the same operator; evidence is referenced as is.
/// `external`: another organization; only Host-issued evidence bound to the
/// exact platform it ran on is accepted. Declared by the operator per entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trust {
    Internal,
    External,
}

impl Trust {
    /// Anything other than an explicit `internal` is external.
    pub(super) fn of(value: &Value) -> Self {
        if value == "internal" {
            Self::Internal
        } else {
            Self::External
        }
    }
}

pub(super) trait DeliveryProtocol: Sync {
    /// Whether this protocol governs the entry with this name.
    fn serves(&self, entry: &str) -> bool;

    // --- Root-level hooks, asked of every registered protocol. ---

    /// Additions to the source side's `query.workflow_delegation` overview.
    fn decorate_inspect(
        &self,
        _engine: &Engine,
        _request: &PlatformToolRequest,
        _result: &mut Value,
    ) -> Result<()> {
        Ok(())
    }
    /// A protocol-specific `query.workflow_delegation` view.
    fn query_view(&self, _engine: &Engine, _p: &Value) -> Option<Result<Value>> {
        None
    }
    /// An offer this protocol answers itself (for example by reusing an
    /// earlier delivery) instead of creating a new ticket.
    fn answer_offer(
        &self,
        _w: &dyn Fn() -> Result<Arc<Workspace>>,
        _engine: &Engine,
        _request: &PlatformToolRequest,
    ) -> Option<Result<Value>> {
        None
    }
    /// Completes an offer before the ledger validates it (for example, fills
    /// the reference to the delivery a repair continues).
    fn resolve_offer(
        &self,
        _engine: &Engine,
        request: &PlatformToolRequest,
    ) -> Result<PlatformToolRequest> {
        Ok(request.clone())
    }
    /// Refuses an offer through an entry no protocol serves, when the
    /// delegating root belongs to this protocol.
    fn guard_plain_offer(&self, _engine: &Engine, _request: &PlatformToolRequest) -> Result<()> {
        Ok(())
    }

    // --- Ticket-level hooks, asked of the entry's own protocol. ---

    /// The signed basis an offer through this entry carries, checked before
    /// the generic admission checks run.
    fn offer_basis(
        &self,
        _w: &Workspace,
        _engine: &Engine,
        _request: &PlatformToolRequest,
        _ticket: &Value,
    ) -> Result<Option<OfferBasis>> {
        Ok(None)
    }
    /// The protocol's own contract on a ticket, checked at offer, binding,
    /// admission and start.
    fn validate(&self, _source: &Engine, _ticket: &Value, _entry: &Value) -> Result<()> {
        Ok(())
    }
    /// Destination-side admission checks beyond the entry's grant.
    fn admit(
        &self,
        _w: &Workspace,
        _target: &Engine,
        _ticket: &Value,
        _entry: &Value,
    ) -> Result<()> {
        Ok(())
    }
    /// The ticket as it will be when bound, for schema checks at offer time.
    fn preview(&self, _source: &Engine, ticket: &Value) -> Result<Value> {
        Ok(ticket.clone())
    }
    /// Turns the request data into the recipient's work item data.
    fn shape_request(&self, _ticket: &Value, _entry: &Value, _data: &mut Value) -> Result<()> {
        Ok(())
    }
    /// Checks right before the recipient's work item is created.
    fn before_start(
        &self,
        _w: &Workspace,
        _source: &Engine,
        _ticket: &Value,
        _entry: &Value,
    ) -> Result<()> {
        Ok(())
    }
    /// Gets the recipient ready for the work before it is created. `false` while that is
    /// still under way; the delegation is driven again later.
    fn prepare_receiver(
        &self,
        _source: &Engine,
        _target: &Engine,
        _ticket: &Value,
    ) -> Result<bool> {
        Ok(true)
    }
    /// Checks the recipient's selected configuration before it starts.
    fn preflight(&self, _entry: &Value, _config: &Value) -> Result<()> {
        Ok(())
    }
    /// Whether the recipient may receive the ticket now. `Ok(false)` waits.
    fn before_receive(
        &self,
        _source: &Engine,
        _ticket: &Value,
        _entry: &ExtensionRecord,
    ) -> Result<bool> {
        Ok(true)
    }
    /// Adds the protocol's evidence to a completed report.
    fn attach(
        &self,
        _w: &Workspace,
        _source: &Engine,
        _target: &Engine,
        _ticket: &Value,
        _report: &mut Value,
    ) -> Result<()> {
        Ok(())
    }
    /// What an Agent may see of the ticket a repair continues.
    fn link(&self, _ticket: &Value) -> Option<Value> {
        None
    }
    /// The question a service caller may see, or `None` to keep it internal.
    fn public_question(&self, ticket: &Value) -> Option<Value> {
        plain_question(ticket)
    }
    /// Refuses an answer to the recipient's question that tells it something the
    /// delegating side keeps to itself. Asked before the answer is stored.
    fn check_answer(&self, _source: &Engine, _ticket: &Value, _answer: &Value) -> Result<()> {
        Ok(())
    }
    /// Checks a service call against the ticket it controls.
    fn check_service_call(&self, _request: &Value, _service: &str, _input: &Value) -> Result<()> {
        Ok(())
    }
    /// Binds a service call to the offered ticket the first time it arrives.
    fn bind_service_call(
        &self,
        _source: &Engine,
        _row: &ExtensionRecord,
        _published: &ExtensionRecord,
        _key: String,
    ) -> Result<()> {
        Ok(())
    }
    /// Whether a reported ticket still needs its service caller to settle it.
    fn keeps_reported_open(&self) -> bool {
        false
    }
    /// Whether the delegating side may revise the signed requirement in place.
    fn allows_requirement_change(&self) -> bool {
        false
    }
}

/// Every protocol this Host knows.
pub(super) fn registered() -> &'static [&'static dyn DeliveryProtocol] {
    super::handoff::PROTOCOLS
}

/// The protocol that governs the named entry, if any.
pub(super) fn of(entry: &Value) -> Option<&'static dyn DeliveryProtocol> {
    let name = entry.as_str()?;
    registered().iter().copied().find(|p| p.serves(name))
}

/// The protocol of a ticket's entry, if any.
pub(super) fn of_ticket(ticket: &Value) -> Option<&'static dyn DeliveryProtocol> {
    of(&ticket["request"]["entry"])
}

/// A question exactly as asked, for entries without a stricter protocol.
pub(super) fn plain_question(ticket: &Value) -> Option<Value> {
    let q = &ticket["question"];
    Some(json!({"id":q["id"],"text":q["text"].as_str()?}))
}
