//! A bounded, offline runtime for Apsis-generated z/Architecture programs.
pub mod binder;
pub mod cpu;
#[cfg(not(target_arch = "wasm32"))]
pub mod hercules;
pub mod jcl;
pub mod services;
#[cfg(target_arch = "wasm32")]
mod web;

pub type Result<T> = std::result::Result<T, String>;
pub use binder::{Abi, Module};
pub use cpu::{Call, Outcome};

pub fn name_ok(s: &str) -> bool {
    (1..=8).contains(&s.len())
        && s.as_bytes()[0].is_ascii_uppercase()
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}
