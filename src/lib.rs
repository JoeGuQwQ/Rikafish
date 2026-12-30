#[cfg(not(target_has_atomic = "64"))]
use portable_atomic::AtomicU64;
#[cfg(target_has_atomic = "64")]
use std::sync::atomic::AtomicU64;

pub mod attacks;
pub mod board;
pub mod nnue;
pub mod numa;
pub mod protocol;
pub mod rules;
pub mod search;
pub mod time;
pub mod tt;
