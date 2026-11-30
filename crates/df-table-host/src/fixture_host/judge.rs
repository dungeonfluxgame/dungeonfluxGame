//! The fixture judge: the text backend of the fixture host.
//!
//! It never calls a model. A call is answered by [`FixtureHost::answer`] (the script in record
//! mode, the tape in replay mode); a call neither knows is answered by [`fill`], so the host never
//! stops for want of a fixture answer, and a record keeps what was filled so its replay answers
//! alike.

use std::future::Future;
use std::sync::Arc;

use df_ai::text::{TextBackend, TextOutcome, TextReceipt, TextRequest, UnavailableReason};

use super::fill::{Leaning, fill};
use super::{Answer, FixtureHost};

/// The judge kinds a fixture answers by saying yes to everything the schema leaves open: the frame
/// judge, which a close look waits on to show its insert.
const MOST_KINDS: [&str; 1] = ["frame"];

/// The backend over one fixture host.
#[derive(Debug, Clone)]
pub struct FixtureJudge {
    host: Arc<FixtureHost>,
}

impl FixtureJudge {
    pub fn new(host: Arc<FixtureHost>) -> Self {
        Self { host }
    }
}

impl TextBackend for FixtureJudge {
    fn complete(&self, request: &TextRequest) -> impl Future<Output = TextReceipt> + Send {
        let outcome =
            match self
                .host
                .answer(&request.output_name, &request.facts, &request.output_schema)
            {
                Answer::Said(answer) => TextOutcome::Answered(answer),
                Answer::Failed => TextOutcome::Unavailable(UnavailableReason::Configuration),
                Answer::Exhausted => TextOutcome::Invalid,
                Answer::Filled(key) => {
                    let mut ids = 0;
                    let leaning = if MOST_KINDS.contains(&request.output_name.as_str()) {
                        Leaning::Most
                    } else {
                        Leaning::Least
                    };
                    let answer = fill(&request.output_schema, leaning, &mut ids);
                    self.host.keep_filled(key, &request.facts, &answer);
                    TextOutcome::Answered(answer)
                }
            };
        std::future::ready(TextReceipt::from(outcome))
    }
}
