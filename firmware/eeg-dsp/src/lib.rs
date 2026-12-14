#![no_std]

pub mod ads1299;
pub mod recording;
pub mod sigma;

extern crate alloc;
pub mod page;
mod power;
pub use crc32fast::Hasher as PayloadCrc;
