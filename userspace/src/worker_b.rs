#![no_std]
#![no_main]
const STARTED: &str = "worker-b started cpu-bound\n";
const COMPLETE: &str = "worker-b cpu-bound complete\n";
const EXITING: &str = "worker-b woke and exiting\n";
const FP_PATTERN: u64 = 0x4000_0000_0000_0000; // x87: exactly 2.0
include!("worker.rs");
