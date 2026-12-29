//! Watches the USB devices of this computer and decides what a change calls for.
#![forbid(unsafe_code)]

pub mod action;
pub mod cli;
pub mod control;
pub mod device;
pub mod error;
pub mod files;
pub mod guard;
pub mod known;
pub mod monitor;
pub mod paths;
pub mod policy;
pub mod probe;
pub mod report;
pub mod run;
pub mod service;
pub mod settings;
pub mod state;
pub mod system;
