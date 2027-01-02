//! Diagnostic joins for Mosaic history. The request and card identities are
//! held only while awaiting their exact counterpart; exported evidence uses
//! trace-local numbers and dies with its first retained timing mark.

use std::{collections::BTreeMap, num::NonZeroU64};

use kens::evidence::Evidence;
use serde::Serialize;
use wire::{AgentMessage, CanonicalUuid, MessageHistoryCursor, StreamFrame};

use super::{Metadata, TRACE, Trace};
use crate::runtime::AppRuntime;

#[derive(Default)]
pub(super) struct History {
    socket: Option<u64>,
    pages: BTreeMap<NonZeroU64, Page>,
}

struct Page {
    plane: u64,
    socket: Option<u64>,
    phase: Phase,
    demand_at: f64,
    sent_at: Option<f64>,
    response_at: Option<f64>,
    applied_at: Option<f64>,
    placed_at: Option<f64>,
}

enum Phase {
    Held,
    Refused,
    Queued(MessageHistoryCursor),
    Sent(CanonicalUuid, MessageHistoryCursor),
    Ignored,
    Applied,
    AwaitingCard(String),
    Measuring(String),
    Placed,
    Unknown,
}

impl Phase {
    fn label(&self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Refused => "refused",
            Self::Queued(_) => "send-unobserved",
            Self::Sent(..) => "in-flight",
            Self::Ignored => "ignored",
            Self::Applied => "placement-unknown",
            Self::AwaitingCard(_) => "placement-unknown",
            Self::Measuring(_) => "applied-unplaced",
            Self::Placed => "placed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Serialize)]
struct Report {
    build: &'static str,
    page: u64,
    plane: u64,
    socket: Option<u64>,
    state: &'static str,
    demand_at_ms: f64,
    sent_at_ms: Option<f64>,
    response_at_ms: Option<f64>,
    applied_at_ms: Option<f64>,
    placed_at_ms: Option<f64>,
    response_ms: Millis,
    placement_ms: Millis,
}

struct Millis(Evidence<f64>);

impl Millis {
    fn between(start: Option<f64>, end: Option<f64>) -> Self {
        Self(match start.zip(end) {
            Some((start, end)) if start <= end => Evidence::Exact(end - start),
            _ => Evidence::Unavailable,
        })
    }
}

impl Serialize for Millis {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Evidence::Exact(value) => serializer.serialize_f64(value),
            Evidence::Bounded { lower, upper } => (lower, upper).serialize(serializer),
            Evidence::Unavailable => serializer.serialize_none(),
        }
    }
}

impl History {
    pub(super) fn forget(&mut self, id: NonZeroU64) {
        self.pages.remove(&id);
    }

    fn close(&mut self, socket: u64) {
        if self.socket != Some(socket) {
            return;
        }
        self.socket = None;
        for page in self.pages.values_mut() {
            if matches!(
                page.phase,
                Phase::Queued(_) | Phase::Sent(..) | Phase::AwaitingCard(_) | Phase::Measuring(_)
            ) {
                page.phase = Phase::Unknown;
            }
        }
    }

    fn reports(&self) -> impl Iterator<Item = Report> + '_ {
        self.pages.iter().map(|(id, page)| Report {
            build: super::APP_SOURCE_IDENTITY,
            page: id.get(),
            plane: page.plane,
            socket: page.socket,
            state: page.phase.label(),
            demand_at_ms: page.demand_at,
            sent_at_ms: page.sent_at,
            response_at_ms: page.response_at,
            applied_at_ms: page.applied_at,
            placed_at_ms: page.placed_at,
            response_ms: Millis::between(page.sent_at, page.response_at),
            placement_ms: Millis::between(page.applied_at, page.placed_at),
        })
    }
}

pub(in crate::browser) struct Socket(Option<u64>);

impl Socket {
    pub(in crate::browser) fn open() -> Self {
        let socket = NonZeroU64::new(super::instance()).map(NonZeroU64::get);
        if let Some(socket) = socket {
            with_trace(|trace| trace.history.socket = Some(socket));
        }
        Self(socket)
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if let Some(socket) = self.0 {
            with_trace(|trace| {
                trace.history.close(socket);
                trace.instant(
                    "mosaic.history.disconnect",
                    Metadata {
                        history_socket: Some(socket),
                        ..Metadata::default()
                    },
                );
            });
        }
    }
}

fn with_trace<R>(read: impl FnOnce(&mut Trace) -> R) -> Option<R> {
    TRACE.with_borrow_mut(|slot| slot.as_mut().map(read))
}

pub(in crate::browser) fn demand(
    plane: u64,
    cursor: MessageHistoryCursor,
    due: bool,
    admitted: bool,
    id: NonZeroU64,
) {
    with_trace(|trace| {
        let phase = if !due {
            Phase::Held
        } else if admitted {
            Phase::Queued(cursor)
        } else {
            Phase::Refused
        };
        let page = Page {
            plane,
            socket: trace.history.socket,
            phase,
            demand_at: trace.performance.now(),
            sent_at: None,
            response_at: None,
            applied_at: None,
            placed_at: None,
        };
        if mark(trace, id, &page, Some(id)) {
            trace.history.pages.insert(id, page);
        }
    });
}

pub(in crate::browser) fn sent(
    id: NonZeroU64,
    request: CanonicalUuid,
    cursor: MessageHistoryCursor,
) {
    with_trace(|trace| {
        let socket = trace.history.socket;
        update(trace, id, |page, now| {
            if socket.is_some()
                && page.socket == socket
                && matches!(page.phase, Phase::Queued(expected) if expected == cursor)
            {
                page.phase = Phase::Sent(request, cursor);
                page.sent_at = Some(now);
                true
            } else if matches!(page.phase, Phase::Queued(_)) {
                page.phase = Phase::Unknown;
                true
            } else {
                false
            }
        });
    });
}

pub(in crate::browser) struct Response<'a> {
    id: NonZeroU64,
    received_at: f64,
    card: Option<&'a AgentMessage>,
    stale: bool,
    refused: bool,
}

impl<'a> Response<'a> {
    pub(in crate::browser) fn prepare(
        frame: &'a StreamFrame,
        runtime: &AppRuntime,
    ) -> Option<Self> {
        let StreamFrame::MessageHistory {
            id,
            requested,
            generation,
            ..
        } = frame
        else {
            return None;
        };
        let [cursor] = requested.as_slice() else {
            return None;
        };
        let (page, received_at) = with_trace(|trace| {
            trace.history.pages.iter().find_map(|(&token, page)| {
                (page.socket == trace.history.socket
                    && matches!(page.phase, Phase::Sent(request, expected) if request == *id && expected == *cursor))
                .then(|| (token, trace.performance.now()))
            })
        })??;
        let stale = runtime
            .message_history_target(cursor.lane)
            .is_none_or(|current| current.before != cursor.before);
        // One exact newly returned prose card witnesses placement, never the
        // entire page. A page with no such card has no placement boundary.
        let card = generation.messages.iter().find(|row| {
            row.lane == cursor.lane
                && row.activity == wire::AgentActivityKind::Prose
                && !has_card(runtime, row)
        });
        Some(Self {
            id: page,
            received_at,
            card,
            stale,
            refused: generation
                .faults
                .iter()
                .any(|fault| fault.lane == cursor.lane),
        })
    }

    pub(in crate::browser) fn finish(self, changed: bool, runtime: &AppRuntime) {
        with_trace(|trace| {
            update(trace, self.id, |page, now| {
                page.response_at = Some(self.received_at);
                page.phase = if changed && self.refused {
                    Phase::Refused
                } else if changed {
                    page.applied_at = Some(now);
                    self.card
                        .filter(|card| has_card(runtime, card))
                        .map(crate::browser::watchband::agent_message_source_id)
                        .map_or(Phase::Applied, Phase::AwaitingCard)
                } else if self.stale {
                    Phase::Ignored
                } else {
                    Phase::Unknown
                };
                true
            });
        });
    }
}

fn has_card(runtime: &AppRuntime, card: &AgentMessage) -> bool {
    runtime.messages().iter().any(|row| {
        row.lane == card.lane && row.locus == card.locus && row.activity == card.activity
    })
}

pub(in crate::browser) fn retire_plane(plane: u64) {
    if plane == 0 {
        return;
    }
    with_trace(|trace| {
        for page in trace
            .history
            .pages
            .values_mut()
            .filter(|page| page.plane == plane)
        {
            if matches!(page.phase, Phase::AwaitingCard(_) | Phase::Measuring(_)) {
                page.phase = Phase::Applied;
            }
        }
    });
}

pub(in crate::browser) fn placed(plane: u64, host: &web_sys::HtmlElement) {
    if plane == 0 {
        return;
    }
    with_trace(|trace| {
        let Some(document) = host.owner_document() else {
            return;
        };
        let mut events = Vec::new();
        for (&id, page) in &trace.history.pages {
            if page.plane != plane {
                continue;
            }
            let (Phase::AwaitingCard(key) | Phase::Measuring(key)) = &page.phase else {
                continue;
            };
            let phase = document
                .get_element_by_id(key)
                .filter(|node| host.contains(Some(node)))
                .and_then(|node| node.get_attribute("data-layout-phase"));
            match phase.as_deref() {
                Some("committed") => events.push((id, Placement::Committed)),
                Some("measuring") if matches!(page.phase, Phase::AwaitingCard(_)) => {
                    events.push((id, Placement::Measuring));
                }
                None if matches!(page.phase, Phase::Measuring(_)) => {
                    events.push((id, Placement::NoLongerPresent));
                }
                _ => {}
            }
        }
        for (id, event) in events {
            update(trace, id, |page, now| {
                match event {
                    Placement::Committed => {
                        page.phase = Phase::Placed;
                        page.placed_at = Some(now);
                    }
                    Placement::Measuring => {
                        if let Phase::AwaitingCard(key) =
                            std::mem::replace(&mut page.phase, Phase::Unknown)
                        {
                            page.phase = Phase::Measuring(key);
                        }
                    }
                    Placement::NoLongerPresent => page.phase = Phase::Applied,
                }
                true
            });
        }
    });
}

enum Placement {
    Committed,
    Measuring,
    NoLongerPresent,
}

fn update(trace: &mut Trace, id: NonZeroU64, change: impl FnOnce(&mut Page, f64) -> bool) {
    let Some(mut page) = trace.history.pages.remove(&id) else {
        return;
    };
    let changed = change(&mut page, trace.performance.now());
    if changed && !mark(trace, id, &page, None) {
        return;
    }
    // Emitting may retire the first mark for this page.
    if trace
        .retained
        .iter()
        .any(|record| record.history_anchor == Some(id))
    {
        trace.history.pages.insert(id, page);
    }
}

fn mark(trace: &mut Trace, id: NonZeroU64, page: &Page, anchor: Option<NonZeroU64>) -> bool {
    trace.mark(
        "mosaic.history",
        Metadata {
            instance: Some(page.plane),
            history_page: Some(id),
            history_socket: page.socket,
            event: Some(page.phase.label()),
            ..Metadata::default()
        },
        anchor,
    )
}

pub(super) fn report() -> wasm_bindgen::JsValue {
    with_trace(|trace| {
        let snapshot = trace.history.reports().collect::<Vec<_>>();
        serde_json::to_string(&snapshot)
            .ok()
            .and_then(|json| js_sys::JSON::parse(&json).ok())
    })
    .flatten()
    .unwrap_or(wasm_bindgen::JsValue::NULL)
}
