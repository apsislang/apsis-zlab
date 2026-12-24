//! Single-threaded browser adapter. JS copies the deck into fixed guest buffers.
use crate::{services::Region, Module, Result};
use std::cell::RefCell;
const SCENARIOS: [&str; 6] = [
    "post",
    "quote",
    "duplicate",
    "stale",
    "rewrite",
    "syncpoint",
];
thread_local! {
    static DECK:RefCell<[u8;65536]>=const{RefCell::new([0;65536])};
    static REPORT:RefCell<String>=const{RefCell::new(String::new())};
}
#[no_mangle]
pub extern "C" fn lab_deck() -> *mut u8 {
    DECK.with(|b| b.borrow_mut().as_mut_ptr())
}
#[no_mangle]
pub extern "C" fn lab_report() -> *const u8 {
    REPORT.with(|s| s.borrow().as_ptr())
}
fn execute(len: usize, debit: i64, scenario: usize) -> Result<String> {
    let m = DECK.with(|b| Module::bind(b.borrow().get(..len).ok_or("deck too large")?))?;
    let r = Region::seed().payment(
        &m,
        debit,
        SCENARIOS.get(scenario).ok_or("unknown scenario")?,
    )?;
    Ok(format!("{}\n{}", m.map(), r.trace.join("\n")))
}
#[no_mangle]
pub extern "C" fn lab_run(len: usize, debit: i64, scenario: usize) -> usize {
    REPORT.with(|s| {
        *s.borrow_mut() = execute(len, debit, scenario).unwrap_or_else(|e| format!("ERROR {e}"));
        s.borrow().len()
    })
}
