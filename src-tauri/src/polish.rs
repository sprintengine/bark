//! The outcome of a polish model pass, shared by the host's polish passes
//! (`local_models`, `host::polish`, `host::text`) and the debug trace.

use bark_core::polish::GateRefusal;

#[derive(Clone, Debug, PartialEq)]
pub struct PolishOutcome {
    pub text: String,
    pub model: String,
    pub duration_ms: u64,
}

/// What the polish stage decided, so the pipeline can log honestly without
/// ever failing the dictation.
#[derive(Clone, Debug)]
pub enum PolishDecision {
    /// Polish is off — behavior must stay byte-identical to before the
    /// feature existed, including no extra events.
    Disabled,
    /// Pre-call condition — no request was made. The reason is event copy.
    Skipped(&'static str),
    /// The call succeeded and changed the text.
    Polished(PolishOutcome),
    /// The call succeeded but the text is unchanged (includes Worker
    /// guardrail trips, which return the raw text with changed=false).
    Unchanged,
    /// The model answered, but the answer did not parse or failed the output
    /// checks, so the unpolished text is used. The reason is recorded; the
    /// user is not told, because nothing went wrong that they could act on.
    Rejected(String),
    /// The call failed: a timeout, the network, a non-2xx status, a bad body,
    /// or a local model that is missing or would not run. The unpolished text
    /// is used and the user is told that polish failed.
    Failed(String),
}

impl From<GateRefusal> for PolishDecision {
    fn from(refusal: GateRefusal) -> Self {
        match refusal {
            GateRefusal::Disabled => PolishDecision::Disabled,
            GateRefusal::Skipped(reason) => PolishDecision::Skipped(reason),
        }
    }
}
