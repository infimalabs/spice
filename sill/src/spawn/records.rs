use crate::observe::{Observation, ObservedRecord, RecordBoundary};
use std::sync::mpsc::{self, SyncSender};

pub(super) enum Frame {
    Record {
        bytes: Vec<u8>,
        boundary: RecordBoundary,
    },
    End,
}

pub(super) trait Sink {
    /// Whether to continue framing. Only a required sink can stop capture.
    fn submit(&self, frame: Frame) -> bool;
}

pub(super) enum CaptureFrames<S> {
    None,
    Required(Framer<S>),
    Tap(Framer<Tap>),
}

impl<S: Sink> CaptureFrames<S> {
    pub(super) fn start(
        observation: Option<Observation>,
        required: impl FnOnce(Observation, std::time::Duration) -> Framer<S>,
    ) -> Self {
        let Some(observation) = observation else {
            return Self::None;
        };
        match observation.required_deadline() {
            Some(deadline) => Self::Required(required(observation, deadline)),
            None => Tap::start(observation).map_or(Self::None, Self::Tap),
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> bool {
        match self {
            Self::None => true,
            Self::Required(framer) => framer.push(bytes),
            Self::Tap(framer) => framer.push(bytes),
        }
    }

    pub(super) fn finish(&mut self) {
        match self {
            Self::None => {}
            Self::Required(framer) => framer.finish(),
            Self::Tap(framer) => framer.finish(),
        }
    }
}

pub(super) struct Framer<S> {
    sink: S,
    limit: usize,
    record: Vec<u8>,
    discarding: bool,
}

impl<S: Sink> Framer<S> {
    pub(super) fn new(limit: usize, sink: S) -> Self {
        Self {
            sink,
            limit,
            record: Vec::new(),
            discarding: false,
        }
    }

    fn push(&mut self, mut rest: &[u8]) -> bool {
        loop {
            let newline = rest.iter().position(|&byte| byte == b'\n');
            let len = newline.map_or(rest.len(), |index| index + 1);
            if !self.discarding && !self.segment(&rest[..len], newline.is_some()) {
                return false;
            }
            if newline.is_none() {
                return true;
            }
            self.discarding = false;
            rest = &rest[len..];
        }
    }

    fn segment(&mut self, bytes: &[u8], delimited: bool) -> bool {
        let available = self.limit - self.record.len();
        if bytes.len() > available {
            self.record.extend_from_slice(&bytes[..available]);
            self.discarding = !delimited;
            return self.send(RecordBoundary::Truncated);
        }
        self.record.extend_from_slice(bytes);
        !delimited || self.send(RecordBoundary::Complete)
    }

    fn finish(&mut self) {
        if self.record.is_empty() || self.send(RecordBoundary::Terminal) {
            self.sink.submit(Frame::End);
        }
    }

    fn send(&mut self, boundary: RecordBoundary) -> bool {
        self.sink.submit(Frame::Record {
            bytes: std::mem::take(&mut self.record),
            boundary,
        })
    }
}

pub(super) struct Tap(SyncSender<Frame>);

impl Tap {
    fn start(observation: Observation) -> Option<Framer<Self>> {
        let (send, receive) = mpsc::sync_channel(observation.queue_capacity());
        let observer = observation.observer();
        // No process or capture state moves into this worker, and the capture
        // never joins it. A blocked observer can only strand its own notices.
        std::thread::Builder::new()
            .spawn(move || {
                for frame in receive {
                    let Frame::Record { bytes, boundary } = frame else {
                        break;
                    };
                    if observer
                        .observe(ObservedRecord::new(&bytes, boundary))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Framer::new(observation.frame_limit(), Self(send)))
    }
}

impl Sink for Tap {
    fn submit(&self, frame: Frame) -> bool {
        let _ = self.0.try_send(frame);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_tap_drops_whole_records_without_stopping_framing() {
        let (send, receive) = mpsc::sync_channel(1);
        let mut tap = Framer::new(8, Tap(send));
        assert!(tap.push(b"first\nignored\npart"));
        let Frame::Record { bytes, boundary } = receive.try_recv().unwrap() else {
            panic!("expected first record");
        };
        assert_eq!(bytes, b"first\n");
        assert_eq!(boundary, RecordBoundary::Complete);
        assert!(tap.push(b"ial\n"));
        let Frame::Record { bytes, boundary } = receive.try_recv().unwrap() else {
            panic!("expected next record");
        };
        assert_eq!(bytes, b"partial\n");
        assert_eq!(boundary, RecordBoundary::Complete);
    }
}
