//! Process-group teardown under concurrent secondary-CPU execution.
//!
//! Each child starts four Ring 3 threads, waits until they are running, then
//! exits. The leader's exit terminates the group while some workers may still
//! be executing on APs; the parent reaps the child and repeats. This exercises
//! the invariant that an address space is not freed until every CPU has left
//! it.

#![no_std]
#![no_main]

const ROUNDS: u64 = 40;

tiger_rt::entry!(main);

fn fail(message: &str) -> ! {
    tiger_rt::print("smp-exit-test: FAIL ");
    tiger_rt::print(message);
    tiger_rt::print("\n");
    tiger_rt::exit(1)
}

fn main() -> ! {
    tiger_rt::print("smp-exit-test: start rounds=40\n");
    for round in 0..ROUNDS {
        let child = tiger_rt::spawn("/bin/smp-exit-child.elf").unwrap_or_else(|_| fail("spawn"));
        let status = tiger_rt::wait(child).unwrap_or_else(|_| fail("wait"));
        if status != 0 {
            fail("child-status");
        }
        if round % 10 == 0 {
            tiger_rt::print("smp-exit-test: progress\n");
        }
    }
    tiger_rt::print("smp-exit-test: PASS rounds=40\n");
    tiger_rt::exit(0)
}
