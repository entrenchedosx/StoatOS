//! Interrupt Descriptor Table and the assembly entry stubs behind it.
//!
//! All 256 vectors point at tiny generated stubs (16 bytes each) that normalise
//! the stack — pushing a dummy error code where the CPU does not — record the
//! vector number, and funnel into one common routine. That routine saves every
//! general-purpose register into a [`TrapFrame`] and calls the Rust dispatcher
//! in [`super::interrupts`]. A uniform full-register frame is what a future
//! preemptive scheduler needs for context switching.
//!
//! The DPL3 int 0x80 gate is the v1 syscall entry. No kernel code uses GS;
//! therefore entry requires no swapgs or user-controlled GS dereference.

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::mem::size_of;

use x86_64::VirtAddr;
use x86_64::instructions::tables::lidt;
use x86_64::structures::DescriptorTablePointer;

use super::gdt;
use super::interrupts::dispatch;

/// Number of IDT vectors.
pub const VECTORS: usize = 256;

/// Byte distance between consecutive entry stubs.
const STUB_SIZE: u64 = 16;

/// Gate type/attribute byte: present, DPL 0, 64-bit interrupt gate (IF cleared on entry).
const GATE_INTERRUPT: u8 = 0x8E;

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    const MISSING: Self = Self { offset_low: 0, selector: 0, ist: 0, flags: 0, offset_mid: 0, offset_high: 0, reserved: 0 };

    fn interrupt_gate(handler: u64, selector: u16, ist: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector,
            ist: ist & 0b111,
            flags: GATE_INTERRUPT,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

#[repr(C, align(16))]
struct IdtTable(UnsafeCell<[IdtEntry; VECTORS]>);

// SAFETY: the table is written exactly once, by the boot CPU, before it is
// loaded and before interrupts are enabled; afterwards only the CPU reads it.
unsafe impl Sync for IdtTable {}

static IDT: IdtTable = IdtTable(UnsafeCell::new([IdtEntry::MISSING; VECTORS]));

/// CPU state saved by the entry stubs, laid out exactly as they push it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    /// Vector number (sign-extended by the assembler for vectors >= 128).
    vector: u64,
    /// Hardware error code, or 0 for vectors that do not push one.
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl TrapFrame {
    pub fn user(entry: u64, stack: u64) -> Self {
        // All-zero general registers, reserved RFLAGS bit plus IF; IOPL=0.
        let (cs, ss) = gdt::user_selectors();
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rdi: 0,
            rsi: 0,
            rbp: 0,
            rbx: 0,
            rdx: 0,
            rcx: 0,
            rax: 0,
            vector: 0,
            error_code: 0,
            rip: entry,
            cs: u64::from(cs),
            rflags: 0x202,
            rsp: stack,
            ss: u64::from(ss),
        }
    }

    /// A new user thread context. `arg` is passed in the SysV first-argument
    /// register and the stack contains a zero return slot, so a thread entry
    /// that accidentally returns faults instead of reading attacker data.
    pub fn user_thread(entry: u64, stack: u64, arg: u64) -> Self {
        let mut frame = Self::user(entry, stack.saturating_sub(8));
        frame.rdi = arg;
        frame
    }

    /// A context that starts in the kernel at `entry` on the stack ending at
    /// `stack`, with interrupts enabled. Used for kernel threads.
    pub fn kernel(entry: u64, stack: u64) -> Self {
        Self { cs: u64::from(gdt::kernel_code_selector().0), ss: u64::from(gdt::kernel_data_selector().0), ..Self::user(entry, stack) }
    }

    pub fn is_user(&self) -> bool {
        self.cs & 3 == 3
    }
    /// The interrupt vector that produced this frame.
    pub fn vector(&self) -> u8 {
        self.vector as u8
    }
}

unsafe extern "C" {
    /// First of 256 consecutive entry stubs, defined in the assembly below.
    fn isr_stubs_start();
    /// Loads a complete trap frame and returns to it with `iretq`.
    fn stoat_resume_frame(frame: *const TrapFrame) -> !;
}

/// Resumes a saved trap frame. Used only to enter the first task on a
/// secondary processor, where there is no interrupted context to return from:
/// the frame names a kernel thread entry or a Ring 3 context, and the CPU's
/// descriptor tables and CR3 have already been prepared.
///
/// # Safety
/// `frame` must describe a canonical context that the caller owns, with valid
/// selectors and a mapped stack. After this call the current kernel stack is
/// no longer used until the frame's task traps back into the kernel.
pub unsafe fn resume(frame: &TrapFrame) -> ! {
    // SAFETY: the caller upholds the frame contract above.
    unsafe { stoat_resume_frame(frame) }
}

/// Builds the IDT and loads it. The GDT must already be loaded.
pub fn init() {
    let selector = gdt::kernel_code_selector().0;
    let stubs = isr_stubs_start as *const () as usize as u64;
    // SAFETY: boot-time, single-threaded, interrupts disabled; nothing else
    // references the table yet (see `IdtTable`'s Sync impl).
    let table = unsafe { &mut *IDT.0.get() };
    for (vector, entry) in table.iter_mut().enumerate() {
        let ist = match vector {
            2 => gdt::IST_NMI,
            8 => gdt::IST_DOUBLE_FAULT,
            18 => gdt::IST_MACHINE_CHECK,
            _ => 0,
        };
        *entry = IdtEntry::interrupt_gate(stubs + vector as u64 * STUB_SIZE, selector, ist);
        if vector == 0x80 {
            entry.flags = 0xEE; // present, DPL3, interrupt gate: IF cleared
        }
        // A Ring 3 software breakpoint is delivered as #BP only when vector 3 is
        // reachable at CPL3. With a DPL0 gate the CPU turns the same `int3`
        // into a #GP, which is not a breakpoint at all. The handler still runs
        // on the TSS kernel stack and contains the target; this does not expose
        // a kernel entry point.
        if vector == 3 {
            entry.flags = 0xEE;
        }
    }
    load();
}

/// Loads the shared IDT on the current processor. The table is immutable after
/// boot, so an AP can use it without rebuilding it. Each CPU's TSS supplies
/// the IST stacks named by these gates.
pub fn load() {
    let table = IDT.0.get();
    // SAFETY: `IDT` is a static, fully initialised table; taking its address
    // for `lidt` neither reads nor mutates its entries.
    let base = VirtAddr::new(unsafe { (*table).as_ptr() as u64 });
    let pointer = DescriptorTablePointer { limit: (size_of::<[IdtEntry; VECTORS]>() - 1) as u16, base };
    // SAFETY: `pointer` describes the fully initialised static table whose
    // entries point at valid handler stubs in kernel text.
    unsafe { lidt(&pointer) };
}

global_asm!(
    r#"
    .section .text.isr, "ax", @progbits
    .p2align 4
    .global isr_stubs_start
isr_stubs_start:
    .set vec, 0
    .rept 256
    .p2align 4
    .if (vec == 8) || ((vec >= 10) && (vec <= 14)) || (vec == 17) || (vec == 21) || (vec == 29) || (vec == 30)
        push vec
    .else
        push 0
        push vec
    .endif
        jmp isr_common
    .set vec, vec + 1
    .endr

isr_common:
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    cld
    mov rdi, rsp
    call {dispatch}
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq

    .global stoat_resume_frame
    .p2align 4
 stoat_resume_frame:
    mov rsp, rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq
    "#,
    dispatch = sym dispatch,
);
