#![no_std]

//! Decide whether a scoped observation supports a proposed local change.
//!
//! The owner supplies the applied setting, one legal alternative, and the
//! criterion for switching. Kens does not apply a proposal or acquire a
//! reading. An owner may assess evidence alone or retain a sample watermark
//! to ensure a repeated observation cannot prompt a second proposal.

pub mod decision;
pub mod evidence;
pub mod repo_shape;
