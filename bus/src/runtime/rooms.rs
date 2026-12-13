//! Room-authority reads through the writer queue.

use std::sync::mpsc;

use super::{BusError, BusReadError, BusReader, JournalRead, Request};

impl BusReader {
    /// Read the positions of current room-authority facts through a captured
    /// horizon, in journal order.
    pub fn app_room_positions(
        &self,
        horizon: journal::crossing::Seq,
    ) -> Result<Vec<journal::crossing::Seq>, BusReadError> {
        let (answer, receiver) = mpsc::sync_channel(1);
        self.requests
            .send(Request::Read(JournalRead::AppRoomPositions {
                horizon,
                answer,
            }))
            .map_err(|_| BusReadError::Bus(BusError::Closed))?;
        receiver
            .recv()
            .map_err(|_| BusReadError::Bus(BusError::Closed))?
            .map_err(BusReadError::Head)
    }

    /// Read the facts at `positions`, in order, stopping before the first
    /// that would exceed `budget`.
    pub fn app_facts_at(
        &self,
        positions: Vec<journal::crossing::Seq>,
        budget: journal::FactReadBudget,
    ) -> Result<Vec<journal::crossing::Envelope<journal::crossing::AnyFact>>, BusReadError> {
        let (answer, receiver) = mpsc::sync_channel(1);
        self.requests
            .send(Request::Read(JournalRead::AppFactsAt {
                positions,
                budget,
                answer,
            }))
            .map_err(|_| BusReadError::Bus(BusError::Closed))?;
        receiver
            .recv()
            .map_err(|_| BusReadError::Bus(BusError::Closed))?
            .map_err(BusReadError::Head)
    }

    /// Read one room publication's admitted envelope, absent when
    /// `publication` names none in `room` through the current horizon.
    pub fn room_publication(
        &self,
        room: journal::crossing::TaskStamp,
        publication: journal::crossing::rooms::RoomAuthorityStamp,
    ) -> Result<Option<journal::crossing::Envelope<journal::crossing::AnyFact>>, BusReadError> {
        let (answer, receiver) = mpsc::sync_channel(1);
        self.requests
            .send(Request::Read(JournalRead::RoomPublication {
                room,
                publication,
                answer,
            }))
            .map_err(|_| BusReadError::Bus(BusError::Closed))?;
        receiver
            .recv()
            .map_err(|_| BusReadError::Bus(BusError::Closed))?
            .map_err(BusReadError::Head)
    }
}
