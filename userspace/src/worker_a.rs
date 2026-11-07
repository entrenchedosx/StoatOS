#![no_std]
#![no_main]
const STARTED: &str = "worker-a started cpu-bound\n";
const COMPLETE: &str = "worker-a cpu-bound complete\n";
const EXITING: &str = "worker-a woke and exiting\n";
const FP_PATTERN: u64 = 0x3ff0_0000_0000_0000; // x87: exactly 1.0
include!("worker.rs");
