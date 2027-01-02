use std::fmt::Write as _;

use super::super::term::{CandidateAcceptance, DesignDraft};

const SHOWN_PER_STATUS: usize = 2;

#[derive(Default)]
struct DraftList<'a> {
    first: [Option<&'a wire::TaskHead>; SHOWN_PER_STATUS],
    total: usize,
}

impl<'a> DraftList<'a> {
    fn push(&mut self, draft: &'a wire::TaskHead) {
        if let Some(slot) = self.first.get_mut(self.total) {
            *slot = Some(draft);
        }
        self.total += 1;
    }

    fn write(&self, text: &mut String) {
        for (index, draft) in self.first.iter().flatten().enumerate() {
            if index != 0 {
                text.push_str(", ");
            }
            write!(text, "{}", draft.handle(wire::Phase::Draft)).expect("writing to a String");
        }
        if self.total > self.first.len() {
            write!(text, " +{} more", self.total - self.first.len()).expect("writing to a String");
        }
    }
}

/// Identity samples and exact counts from current direct Draft heads, not a submission.
#[derive(Default)]
pub(in crate::board_command) struct OfferPreview<'a> {
    eligible: DraftList<'a>,
    saved: DraftList<'a>,
    repair: DraftList<'a>,
}

impl<'a> OfferPreview<'a> {
    pub(in crate::board_command) fn record(
        &mut self,
        head: &'a wire::TaskHead,
        draft: DesignDraft,
    ) {
        match draft {
            DesignDraft::Saved => self.saved.push(head),
            DesignDraft::Filed(
                CandidateAcceptance::Substantive | CandidateAcceptance::RetainedOffer,
            ) => {
                self.eligible.push(head);
            }
            DesignDraft::InvalidKind | DesignDraft::Filed(CandidateAcceptance::Incomplete) => {
                self.repair.push(head);
            }
            DesignDraft::Filed(CandidateAcceptance::Omitted) => {}
        }
    }

    pub(super) fn render(&self, settled: Option<&wire::TaskStamp>) -> String {
        let mut text = if self.repair.total == 0 {
            "Design offer: ".to_owned()
        } else {
            "Design offer blocked; eligible: ".to_owned()
        };
        if self.eligible.total == 0 {
            text.push_str("none");
        } else {
            self.eligible.write(&mut text);
        }
        for (label, list) in [
            ("; saved: ", &self.saved),
            ("; needs repair: ", &self.repair),
        ] {
            if list.total != 0 {
                text.push_str(label);
                list.write(&mut text);
            }
        }
        if let Some(settled) = settled {
            let handle = wire::TaskHandle::for_topic(None, settled);
            write!(text, "; last settled: {handle}").expect("writing to a String");
        }
        text.push('.');
        text
    }
}
