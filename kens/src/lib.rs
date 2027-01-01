#![no_std]

//! Interpret scoped evidence and choose what is worth observing next.
//!
//! The owner supplies the decision, admissible choices, and authority to
//! acquire readings. Kens derives evidence from service events or owner
//! readings and returns advice without acquiring observations or applying it.

#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
pub mod contention;
pub mod decision;
pub mod evidence;
pub mod inquiry;
pub mod repo_shape;
