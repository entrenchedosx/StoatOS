//! Global Descriptor Table and Task State Segment.
//!
//! Long mode ignores segment bases and limits, so the GDT only has to provide
//! flat code/data descriptors plus a TSS. The TSS supplies the Interrupt Stack
//! Table (IST): dedicated stacks for double faults, NMIs and machine checks so
//! those handlers can run (and report) even when the current stack is unusable.

use x86_64::PrivilegeLevel;
use x86_64::VirtAddr;
use x86_64::instructions::tables::load_tss;
use x86_64::registers::segmentation::{CS, DS, ES, FS, GS, SS, Segment};
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;

use super::stack::KernelStack;
use crate::sync::Once;

/// IST slot (1-based, as encoded in IDT entries) used for #DF.
pub const IST_DOUBLE_FAULT: u8 = 1;
/// IST slot used for NMI.
pub const IST_NMI: u8 = 2;
/// IST slot used for #MC.
pub const IST_MACHINE_CHECK: u8 = 3;

const IST_STACK_SIZE: usize = 32 * 1024;

#[unsafe(link_section = ".bss.ist_stacks")]
static DOUBLE_FAULT_STACK: KernelStack<IST_STACK_SIZE> = KernelStack::new();
#[unsafe(link_section = ".bss.ist_stacks")]
static NMI_STACK: KernelStack<IST_STACK_SIZE> = KernelStack::new();
#[unsafe(link_section = ".bss.ist_stacks")]
static MACHINE_CHECK_STACK: KernelStack<IST_STACK_SIZE> = KernelStack::new();

#[unsafe(link_section = ".bss.ist_stacks")]
static USER_ENTRY_STACK: KernelStack<{ 256 * 1024 }> = KernelStack::new();

pub fn user_entry_stack() -> &'static KernelStack<{ 256 * 1024 }> {
    &USER_ENTRY_STACK
}

/// Stack used while handling double faults.
pub fn double_fault_stack() -> &'static KernelStack<IST_STACK_SIZE> {
    &DOUBLE_FAULT_STACK
}

/// Stack used while handling non-maskable interrupts.
pub fn nmi_stack() -> &'static KernelStack<IST_STACK_SIZE> {
    &NMI_STACK
}

/// Stack used while handling machine checks.
pub fn machine_check_stack() -> &'static KernelStack<IST_STACK_SIZE> {
    &MACHINE_CHECK_STACK
}

/// Segment selectors handed out by the GDT.
///
/// Ring 3 contexts use the user code/data selectors; int80 uses the kernel
/// selector and the TSS privilege stack to enter the kernel safely.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct Selectors {
    pub kernel_code: SegmentSelector,
    pub kernel_data: SegmentSelector,
    pub user_data: SegmentSelector,
    pub user_code: SegmentSelector,
    pub tss: SegmentSelector,
}

static TSS: Once<TaskStateSegment> = Once::new();
static GDT: Once<(GlobalDescriptorTable, Selectors)> = Once::new();

/// Builds and loads the GDT and TSS, then reloads every segment register.
///
/// Must run before the IDT is loaded because IDT entries reference the kernel
/// code selector defined here.
pub fn init() {
    let tss = TSS.call_once(|| {
        let mut tss = TaskStateSegment::new();
        // Every userspace interrupt/syscall enters a supervisor-only, guarded
        // stack. Kernel continuations never block on this stack (single CPU).
        tss.privilege_stack_table[0] = VirtAddr::new(USER_ENTRY_STACK.top());
        tss.interrupt_stack_table[usize::from(IST_DOUBLE_FAULT - 1)] = VirtAddr::new(DOUBLE_FAULT_STACK.top());
        tss.interrupt_stack_table[usize::from(IST_NMI - 1)] = VirtAddr::new(NMI_STACK.top());
        tss.interrupt_stack_table[usize::from(IST_MACHINE_CHECK - 1)] = VirtAddr::new(MACHINE_CHECK_STACK.top());
        tss
    });

    let (gdt, selectors) = GDT.call_once(|| {
        let mut gdt = GlobalDescriptorTable::new();
        let kernel_code = gdt.append(Descriptor::kernel_code_segment());
        let kernel_data = gdt.append(Descriptor::kernel_data_segment());
        let user_data = gdt.append(Descriptor::user_data_segment());
        let user_code = gdt.append(Descriptor::user_code_segment());
        let tss = gdt.append(Descriptor::tss_segment(tss));
        (gdt, Selectors { kernel_code, kernel_data, user_data, user_code, tss })
    });

    gdt.load();
    // SAFETY: the selectors refer to descriptors in the GDT we just loaded, and
    // the code/data descriptors are valid flat 64-bit segments.
    unsafe {
        CS::set_reg(selectors.kernel_code);
        SS::set_reg(selectors.kernel_data);
        DS::set_reg(selectors.kernel_data);
        ES::set_reg(selectors.kernel_data);
        FS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0));
        GS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0));
        load_tss(selectors.tss);
    }
}

/// The kernel code segment selector (valid after [`init`]).
pub fn kernel_code_selector() -> SegmentSelector {
    GDT.expect("GDT").1.kernel_code
}

/// The kernel data/stack segment selector (valid after [`init`]).
pub fn kernel_data_selector() -> SegmentSelector {
    GDT.expect("GDT").1.kernel_data
}

pub fn user_selectors() -> (u16, u16) {
    let selectors = &GDT.expect("GDT").1;
    (selectors.user_code.0, selectors.user_data.0)
}
