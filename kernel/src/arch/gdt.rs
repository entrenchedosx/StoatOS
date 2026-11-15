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

const IST_STACK_SIZE: usize = 16 * 1024;
const MAX_CPUS: usize = 8;

#[unsafe(link_section = ".bss.ist_stacks")]
static DOUBLE_FAULT_STACKS: [KernelStack<IST_STACK_SIZE>; MAX_CPUS] = [const { KernelStack::new() }; MAX_CPUS];
#[unsafe(link_section = ".bss.ist_stacks")]
static NMI_STACKS: [KernelStack<IST_STACK_SIZE>; MAX_CPUS] = [const { KernelStack::new() }; MAX_CPUS];
#[unsafe(link_section = ".bss.ist_stacks")]
static MACHINE_CHECK_STACKS: [KernelStack<IST_STACK_SIZE>; MAX_CPUS] = [const { KernelStack::new() }; MAX_CPUS];

#[unsafe(link_section = ".bss.ist_stacks")]
static USER_ENTRY_STACKS: [KernelStack<{ 64 * 1024 }>; MAX_CPUS] = [const { KernelStack::new() }; MAX_CPUS];

pub fn user_entry_stack(cpu: usize) -> &'static KernelStack<{ 64 * 1024 }> {
    &USER_ENTRY_STACKS[cpu.min(MAX_CPUS - 1)]
}

/// Stack used while handling double faults on `cpu`.
pub fn double_fault_stack(cpu: usize) -> &'static KernelStack<IST_STACK_SIZE> {
    &DOUBLE_FAULT_STACKS[cpu.min(MAX_CPUS - 1)]
}

/// Stack used while handling non-maskable interrupts on `cpu`.
pub fn nmi_stack(cpu: usize) -> &'static KernelStack<IST_STACK_SIZE> {
    &NMI_STACKS[cpu.min(MAX_CPUS - 1)]
}

/// Stack used while handling machine checks on `cpu`.
pub fn machine_check_stack(cpu: usize) -> &'static KernelStack<IST_STACK_SIZE> {
    &MACHINE_CHECK_STACKS[cpu.min(MAX_CPUS - 1)]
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
    pub tss: [SegmentSelector; MAX_CPUS],
}

/// Five fixed descriptors plus two slots for every per-CPU TSS.
const GDT_CAPACITY: usize = 32;
type GdtTable = GlobalDescriptorTable<GDT_CAPACITY>;
static GDT: Once<(GdtTable, Selectors)> = Once::new();

/// One TSS per CPU. The GDT descriptor for a TSS becomes busy when its CPU
/// loads it, so a secondary processor must never load the BSP's TSS.
struct TssSlot(core::cell::UnsafeCell<core::mem::MaybeUninit<TaskStateSegment>>);

// SAFETY: each slot is written once by the BSP while building the shared GDT,
// before any AP is released. Afterwards only the owning CPU reads its TSS.
unsafe impl Sync for TssSlot {}

impl TssSlot {
    const fn new() -> Self {
        Self(core::cell::UnsafeCell::new(core::mem::MaybeUninit::uninit()))
    }
}

static TSS_SLOTS: [TssSlot; MAX_CPUS] = [const { TssSlot::new() }; MAX_CPUS];

/// Builds and loads the GDT and TSS, then reloads every segment register.
///
/// Must run before the IDT is loaded because IDT entries reference the kernel
/// code selector defined here.
pub fn init() {
    let (gdt, selectors) = GDT.call_once(|| {
        let mut gdt = GdtTable::empty();
        let kernel_code = gdt.append(Descriptor::kernel_code_segment());
        let kernel_data = gdt.append(Descriptor::kernel_data_segment());
        let user_data = gdt.append(Descriptor::user_data_segment());
        let user_code = gdt.append(Descriptor::user_code_segment());
        let mut tss = [SegmentSelector::new(0, PrivilegeLevel::Ring0); MAX_CPUS];
        for (cpu, slot) in TSS_SLOTS.iter().enumerate() {
            // SAFETY: the BSP is building the GDT before any AP starts. Each
            // slot is written exactly once and lives for the kernel's lifetime.
            let state = unsafe {
                let tss = (*slot.0.get()).write(TaskStateSegment::new());
                tss.privilege_stack_table[0] = VirtAddr::new(user_entry_stack(cpu).top());
                tss.interrupt_stack_table[usize::from(IST_DOUBLE_FAULT - 1)] = VirtAddr::new(double_fault_stack(cpu).top());
                tss.interrupt_stack_table[usize::from(IST_NMI - 1)] = VirtAddr::new(nmi_stack(cpu).top());
                tss.interrupt_stack_table[usize::from(IST_MACHINE_CHECK - 1)] = VirtAddr::new(machine_check_stack(cpu).top());
                &*tss
            };
            tss[cpu] = gdt.append(Descriptor::tss_segment(state));
        }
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
        load_tss(selectors.tss[0]);
    }
}

/// Loads the already-built kernel GDT, selector registers and TSS on a
/// secondary processor. The BSP built the table before releasing the APs; the
/// AP must not continue with the bootloader's selector layout because the IDT
/// gates name TigerOS selectors. Each CPU loads its own TSS descriptor, so the
/// busy bit is never shared; APs still run only kernel code in this milestone.
pub fn load_for_ap(cpu: usize) {
    let (gdt, selectors) = GDT.expect("GDT");
    gdt.load();
    // SAFETY: the selectors name descriptors in the GDT just loaded, and the
    // code/data entries are valid flat 64-bit segments.
    unsafe {
        CS::set_reg(selectors.kernel_code);
        SS::set_reg(selectors.kernel_data);
        DS::set_reg(selectors.kernel_data);
        ES::set_reg(selectors.kernel_data);
        FS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0));
        GS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0));
        load_tss(selectors.tss[cpu.min(MAX_CPUS - 1)]);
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
