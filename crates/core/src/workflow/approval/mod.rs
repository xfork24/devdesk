//! Silent approval: a person grants it once for a whole run, and the manager of that
//! run then takes each decision on their behalf, from an accepting opinion bound to the
//! exact output. Without a live grant every rule about human decisions stays as it is.
pub(crate) mod decision;
mod grant;
mod outlook;

pub(crate) use outlook::SilentOutlook;
