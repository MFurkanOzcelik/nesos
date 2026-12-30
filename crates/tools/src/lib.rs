//! Pure logic: calculator, text tools, currency/ICS parsing, QR.
//!
//! Every module but `command` mirrors a piece of the Electron reference (`klonisland/app.js`); the doc comment of
//! each function names the reference function it was translated from. No clock reads, no network.

pub mod calc;
pub mod color;
pub mod command;
pub mod fx;
pub mod ics;
mod js;
pub mod qr;
pub mod text;
pub mod timer;
