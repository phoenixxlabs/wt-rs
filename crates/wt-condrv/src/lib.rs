//! Userspace server for the Windows console driver (ConDrv): the part `conhost.exe` plays.
//! Protocol reference: Microsoft's MIT-licensed OpenConsole sources (dep/Console/condrv.h etc).

#![allow(non_snake_case, non_camel_case_types)]

pub mod alias;
pub mod colortab;
pub mod cooked;
pub mod history;
pub mod host;
pub mod input;
pub mod raw;
pub mod router;
pub mod server;
pub mod term_host;

pub use host::ConsoleHost;
pub use router::Router;
pub use server::ConsoleServer;
pub use term_host::TermHost;
