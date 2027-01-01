#![no_std]

//! Decide whether a scoped observation supports a proposed local change.
//!
//! The owner supplies the applied setting, one legal alternative, and the
//! criterion for switching. Kens does not apply a proposal. Native owners can
//! supply service events to derive evidence, or evaluate their own readings.
//! A repeated observation cannot prompt a second proposal.

#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
pub mod contention;
pub mod decision;
pub mod evidence;
pub mod repo_shape;
