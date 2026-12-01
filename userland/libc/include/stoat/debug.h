/*
 * StoatOS child-debugging records (ABI 1.20).
 *
 * These calls do not implement ptrace. A process can only trace a child it
 * started with stoat_trace_spawn(); there is no attach. Every operation names
 * that child's PID, and the kernel checks the trace's recorded tracer PID.
 *
 * The stop record is 64 bytes, eight little-endian uint64_t fields:
 *
 *   [0] event       TRACE_EVENT_*
 *   [1] signal      signal that would be delivered (fault events)
 *   [2] pid         traced child
 *   [3] status      raw wait status for TRACE_EVENT_EXIT, else 0
 *   [4] rip         instruction pointer at the stop
 *   [5] fault_addr  CR2 for a page fault, else the faulting RIP
 *   [6] vector      x86 exception vector
 *   [7] error       hardware error code
 *
 * The register record is 192 bytes, 24 little-endian uint64_t fields:
 *
 *   r15 r14 r13 r12 r11 r10 r9 r8 rdi rsi rbp rbx rdx rcx rax rip
 *   rflags rsp cs ss vector error fault_addr fs_base
 *
 * There is no debug-location information in TinyCC output, so these records
 * describe instructions and registers, not source lines or local variables.
 */
#ifndef STOAT_DEBUG_H
#define STOAT_DEBUG_H

#include <stdint.h>

#define STOAT_TRACE_STOP_BYTES 64
#define STOAT_TRACE_REGS_BYTES 192
#define STOAT_TRACE_MAX_BREAKPOINTS 32
#define STOAT_TRACE_MAX_READ 4096

#define STOAT_TRACE_EVENT_EXIT 0
#define STOAT_TRACE_EVENT_INITIAL 1
#define STOAT_TRACE_EVENT_BREAKPOINT 2
#define STOAT_TRACE_EVENT_STEP 3
#define STOAT_TRACE_EVENT_FAULT 4

#define STOAT_TRACE_BREAK_SET 0
#define STOAT_TRACE_BREAK_CLEAR 1

struct stoat_trace_stop {
    uint64_t event;
    uint64_t signal;
    uint64_t pid;
    uint64_t status;
    uint64_t rip;
    uint64_t fault_addr;
    uint64_t vector;
    uint64_t error;
};

struct stoat_trace_regs {
    uint64_t r15, r14, r13, r12, r11, r10, r9, r8;
    uint64_t rdi, rsi, rbp, rbx, rdx, rcx, rax, rip;
    uint64_t rflags, rsp, cs, ss, vector, error, fault_addr, fs_base;
};

#endif /* STOAT_DEBUG_H */
