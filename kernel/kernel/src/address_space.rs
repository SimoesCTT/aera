//! AERA address-space management.
//!
//! Upper-half kernel page-table subtrees are shared.
//! Lower-half page tables and user frames are privately owned.

use crate::sync::{IrqSpinLock, IrqSpinLockGuard};
use crate::{hhdm, memory, vm};
use core::sync::atomic::{AtomicU64, Ordering};

const PAGE_SIZE: u64 = 4096;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const HUGE_PAGE: u64 = 1 << 7;
const NX: u64 = 1 << 63;

const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
const MAX_OWNED_FRAMES: usize = 64;

static KERNEL_ROOT: AtomicU64 = AtomicU64::new(0);

// D24-J: every address-space object and private page-table tree mutation is
// serialized by this production lock. Rank 5 permits protected paths to
// acquire the PMM rank-10 lock beneath it; the ownership pool remains rank 20.
const ADDRESS_SPACE_LOCK_RANK: u16 = 5;
static ADDRESS_SPACE_LOCK: IrqSpinLock<()> = IrqSpinLock::new((), ADDRESS_SPACE_LOCK_RANK);

pub(crate) struct AddressSpaceTestGuard {
    _guard: IrqSpinLockGuard<'static, ()>,
}

impl AddressSpaceTestGuard {
    /// Mutate the actual address-space tree while the caller holds the
    /// production lock. The AP test must not observe the new PTE until this
    /// guard is released.
    pub(crate) fn map_user_page(
        &self,
        space: &mut AddressSpace,
        virtual_address: u64,
        flags: UserPageFlags,
    ) -> Result<u64, &'static str> {
        space.map_zeroed_user_page_locked(virtual_address, flags)
    }

    pub(crate) fn release_user_page(
        &self,
        space: &mut AddressSpace,
        virtual_address: u64,
    ) -> Result<u64, &'static str> {
        space.release_user_page_locked(virtual_address)
    }

    /// Replace a live user PTE while retaining the old frame until a remote
    /// invalidation barrier has completed. The caller must not reclaim the
    /// returned old frame before the AP acknowledges the D24-K shootdown.
    pub(crate) fn replace_user_page_for_shootdown(
        &self,
        space: &mut AddressSpace,
        virtual_address: u64,
    ) -> Result<(u64, u64), &'static str> {
        space.replace_user_page_for_shootdown_locked(virtual_address)
    }

    /// Release a retired data frame only after the caller has completed the
    /// remote invalidation barrier and verified that the replacement PTE is
    /// still installed.
    pub(crate) fn reclaim_retired_user_frame(
        &self,
        space: &mut AddressSpace,
        virtual_address: u64,
        retired_frame: u64,
        replacement_frame: u64,
    ) -> Result<(), &'static str> {
        space.reclaim_retired_user_frame_locked(virtual_address, retired_frame, replacement_frame)
    }
}

/// D24-J test hook: hold the same lock used by production address-space APIs.
pub(crate) fn hold_for_contention_test() -> Result<AddressSpaceTestGuard, &'static str> {
    Ok(AddressSpaceTestGuard {
        _guard: ADDRESS_SPACE_LOCK.lock_irqsave()?,
    })
}

/// D24-J test hook: prove the AP observed the actual production lock held.
pub(crate) fn test_observe_contention() -> Result<bool, &'static str> {
    match ADDRESS_SPACE_LOCK.try_lock_irqsave() {
        Ok(guard) => {
            drop(guard);
            Ok(false)
        }
        Err("Lock is already held") => Ok(true),
        Err(error) => Err(error),
    }
}

/// Inspect an address-space mapping while holding the production ownership
/// lock. This is intentionally read-only and is used by the parked AP test.
pub(crate) fn test_verify_mapping(
    root: u64,
    virtual_address: u64,
    expected_frame: u64,
) -> Result<bool, &'static str> {
    let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
    let mapping = crate::paging::inspect_root(root, virtual_address)
        .ok_or("D24-J page-table mapping disappeared during AP inspection")?;
    Ok(mapping.physical_address == expected_frame
        && mapping.user
        && mapping.writable
        && !mapping.executable)
}

fn read_cr3() -> u64 {
    let value: u64;
    unsafe {
        core::arch::asm!(
            "mov {}, cr3",
            out(reg) value,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

fn read_cr4() -> u64 {
    let value: u64;
    unsafe {
        core::arch::asm!(
            "mov {}, cr4",
            out(reg) value,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

fn interrupts_are_disabled() -> bool {
    let flags: u64;
    unsafe {
        core::arch::asm!(
            "pushfq",
            "pop {}",
            out(reg) flags,
            options(nomem, preserves_flags)
        );
    }
    flags & (1 << 9) == 0
}

fn switch_cr3(root: u64) -> Result<(), &'static str> {
    if root == 0 || root & 0xfff != 0 || root & !ADDRESS_MASK != 0 {
        return Err("Invalid address-space root");
    }

    let current = read_cr3();
    let new_cr3 = root | (current & 0x18);

    unsafe {
        core::arch::asm!(
            "mov cr3, {}",
            in(reg) new_cr3,
            options(nostack, preserves_flags)
        );
    }

    if read_cr3() & ADDRESS_MASK != root {
        return Err("CR3 read-back verification failed");
    }

    Ok(())
}

/// Capture the boot-time kernel root exactly once, before switching begins.
pub(crate) fn capture_kernel_root() -> Result<u64, &'static str> {
    let root = read_cr3() & ADDRESS_MASK;

    if root == 0 || root & 0xfff != 0 {
        return Err("Invalid boot-time kernel PML4 root");
    }

    match KERNEL_ROOT.compare_exchange(0, root, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => Ok(root),
        Err(existing) if existing == root => Ok(existing),
        Err(_) => Err("Kernel PML4 root was already captured"),
    }
}

/// Return the permanent boot-time kernel root.
pub(crate) fn kernel_root() -> Result<u64, &'static str> {
    let root = KERNEL_ROOT.load(Ordering::SeqCst);
    if root == 0 {
        return Err("Permanent kernel root has not been captured");
    }
    Ok(root)
}

#[derive(Clone, Copy)]
pub(crate) struct UserPageFlags {
    pub writable: bool,
    pub executable: bool,
}

#[must_use]
pub(crate) struct AddressSpace {
    root_physical: u64,
    owned_frames: [u64; MAX_OWNED_FRAMES],
    owned_count: usize,
}

impl AddressSpace {
    pub(crate) fn create_kernel() -> Result<Self, &'static str> {
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        Self::create_kernel_locked()
    }

    fn create_kernel_locked() -> Result<Self, &'static str> {
        let root = vm::create_kernel_address_space()?;

        let mut space = Self {
            root_physical: root,
            owned_frames: [0; MAX_OWNED_FRAMES],
            owned_count: 0,
        };

        space.record_frame(root)?;
        Ok(space)
    }

    /// Switch from the permanent kernel root into this address space.
    ///
    /// This initial implementation requires interrupts disabled,
    /// four-level paging, and PCID disabled. It does not support nesting.
    pub(crate) fn activate(&self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space switching requires interrupts disabled");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.activate_locked()
    }

    fn activate_locked(&self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space switching requires interrupts disabled");
        }

        let cr4 = read_cr4();
        if cr4 & (1 << 17) != 0 {
            return Err("PCID must be disabled for this switching implementation");
        }
        if cr4 & (1 << 12) != 0 {
            return Err("Five-level paging is not supported");
        }

        let kernel_root = kernel_root()?;
        let current_root = read_cr3() & ADDRESS_MASK;

        if current_root != kernel_root {
            return Err("Activation is only allowed from the kernel address space");
        }
        if self.root_physical == kernel_root || !self.owns_frame(self.root_physical) {
            return Err("Target root is not privately owned by this address space");
        }

        // Verify that the target has precisely the permanent kernel half.
        for index in 256..512 {
            let kernel_ptr = Self::entry_ptr(kernel_root, index)?;
            let target_ptr = Self::entry_ptr(self.root_physical, index)?;

            let kernel_entry = unsafe { core::ptr::read_volatile(kernel_ptr) };
            let target_entry = unsafe { core::ptr::read_volatile(target_ptr) };

            if target_entry != (kernel_entry & !USER) || target_entry & USER != 0 {
                return Err("Target kernel-half mappings do not match the permanent root");
            }
        }

        switch_cr3(self.root_physical)
    }

    /// Restore the permanent kernel root from this active address space.
    pub(crate) fn deactivate(&self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space switching requires interrupts disabled");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.deactivate_locked()
    }

    fn deactivate_locked(&self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space switching requires interrupts disabled");
        }

        let cr4 = read_cr4();
        if cr4 & (1 << 17) != 0 {
            return Err("PCID must be disabled for this switching implementation");
        }
        if cr4 & (1 << 12) != 0 {
            return Err("Five-level paging is not supported");
        }

        let current_root = read_cr3() & ADDRESS_MASK;
        if current_root != self.root_physical {
            return Err("Cannot deactivate an address space that is not active");
        }

        switch_cr3(kernel_root()?)
    }

    fn add_unique_frame(
        seen: &mut [u64; MAX_OWNED_FRAMES],
        count: &mut usize,
        frame: u64,
    ) -> Result<(), &'static str> {
        if frame == 0 || frame & (PAGE_SIZE - 1) != 0 || frame & !ADDRESS_MASK != 0 {
            return Err("Invalid frame in address-space page-table tree");
        }

        if seen[..*count].contains(&frame) {
            return Err("Duplicate frame or cyclic page-table reference");
        }

        if *count == MAX_OWNED_FRAMES {
            return Err("Address-space page-table tree exceeds ownership limit");
        }

        seen[*count] = frame;
        *count += 1;
        Ok(())
    }

    fn validate_user_pt(
        &self,
        pt: u64,
        seen: &mut [u64; MAX_OWNED_FRAMES],
        seen_count: &mut usize,
    ) -> Result<(), &'static str> {
        for index in 0..512 {
            let pointer = Self::entry_ptr(pt, index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };

            if entry & PRESENT == 0 {
                continue;
            }
            // A clear leaf U/S bit is a valid Linux PROT_NONE mapping. The
            // intermediate page-table entries remain user-accessible; the
            // leaf alone enforces the protection boundary.
            if entry & (1 << 8) != 0 {
                return Err("Global user-page mapping is forbidden");
            }

            let frame = entry & ADDRESS_MASK;
            if !self.owns_frame(frame) {
                return Err("Mapped user frame is not owned by this address space");
            }

            Self::add_unique_frame(seen, seen_count, frame)?;
        }

        Ok(())
    }

    fn validate_user_pd(
        &self,
        pd: u64,
        seen: &mut [u64; MAX_OWNED_FRAMES],
        seen_count: &mut usize,
    ) -> Result<(), &'static str> {
        for index in 0..512 {
            let pointer = Self::entry_ptr(pd, index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };

            if entry & PRESENT == 0 {
                continue;
            }
            if entry & USER == 0 || entry & HUGE_PAGE != 0 {
                return Err("Unsupported or invalid user PD entry");
            }

            let pt = entry & ADDRESS_MASK;
            if !self.owns_frame(pt) {
                return Err("User PT is not owned by this address space");
            }

            Self::add_unique_frame(seen, seen_count, pt)?;
            self.validate_user_pt(pt, seen, seen_count)?;
        }

        Ok(())
    }

    fn validate_user_pdpt(
        &self,
        pdpt: u64,
        seen: &mut [u64; MAX_OWNED_FRAMES],
        seen_count: &mut usize,
    ) -> Result<(), &'static str> {
        for index in 0..512 {
            let pointer = Self::entry_ptr(pdpt, index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };

            if entry & PRESENT == 0 {
                continue;
            }
            if entry & USER == 0 || entry & HUGE_PAGE != 0 {
                return Err("Unsupported or invalid user PDPT entry");
            }

            let pd = entry & ADDRESS_MASK;
            if !self.owns_frame(pd) {
                return Err("User PD is not owned by this address space");
            }

            Self::add_unique_frame(seen, seen_count, pd)?;
            self.validate_user_pd(pd, seen, seen_count)?;
        }

        Ok(())
    }

    fn validate_private_tree(&self, kernel_root: u64) -> Result<(), &'static str> {
        if self.owned_count == 0 || self.owned_count > MAX_OWNED_FRAMES {
            return Err("Invalid address-space ownership count");
        }
        if self.owned_frames[0] != self.root_physical {
            return Err("Address-space root is not first in ownership list");
        }

        // Reject duplicate, malformed, or zero entries in the ownership list.
        let mut owned_seen = [0u64; MAX_OWNED_FRAMES];
        let mut owned_seen_count = 0usize;

        for frame in &self.owned_frames[..self.owned_count] {
            Self::add_unique_frame(&mut owned_seen, &mut owned_seen_count, *frame)?;
        }

        if !self.owns_frame(self.root_physical) {
            return Err("Address-space root is not privately owned");
        }

        // The shared kernel half must match the permanent root exactly.
        for index in 256..512 {
            let kernel_ptr = Self::entry_ptr(kernel_root, index)?;
            let target_ptr = Self::entry_ptr(self.root_physical, index)?;

            let kernel_entry = unsafe { core::ptr::read_volatile(kernel_ptr) };
            let target_entry = unsafe { core::ptr::read_volatile(target_ptr) };

            if target_entry != (kernel_entry & !USER) {
                return Err("Shared kernel-half mapping was modified");
            }
        }

        // Track every reachable table and data frame. Unmapped frames
        // retained in the ownership list are intentionally allowed.
        let mut seen = [0u64; MAX_OWNED_FRAMES];
        let mut seen_count = 0usize;
        Self::add_unique_frame(&mut seen, &mut seen_count, self.root_physical)?;

        for index in 0..256 {
            let pointer = Self::entry_ptr(self.root_physical, index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };

            if entry & PRESENT == 0 {
                continue;
            }
            if entry & USER == 0 || entry & HUGE_PAGE != 0 {
                return Err("Invalid lower-half PML4 entry");
            }

            let pdpt = entry & ADDRESS_MASK;
            if !self.owns_frame(pdpt) {
                return Err("User PDPT is not owned by this address space");
            }

            Self::add_unique_frame(&mut seen, &mut seen_count, pdpt)?;
            self.validate_user_pdpt(pdpt, &mut seen, &mut seen_count)?;
        }

        Ok(())
    }

    /// Destroy an inactive candidate address space from kernel code that may
    /// currently be running with a different process CR3 (for example, during
    /// Linux execve). The kernel stack and this method are mapped in the shared
    /// upper half, so temporarily selecting the permanent kernel root is safe.
    /// The caller's original CR3 is restored even when validation/freeing fails.
    pub(crate) fn destroy_inactive(&mut self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space destruction requires interrupts disabled");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        let kernel_root = kernel_root()?;
        let current_root = read_cr3() & ADDRESS_MASK;
        if current_root == self.root_physical {
            return Err("Cannot destroy the currently active address space");
        }

        let switched = current_root != kernel_root;
        if switched {
            switch_cr3(kernel_root)?;
        }

        let destroy_result = self.destroy_locked();
        let restore_result = if switched { switch_cr3(current_root) } else { Ok(()) };

        match (destroy_result, restore_result) {
            (Err(_error), Err(_)) => Err("Address-space rollback failed and original CR3 could not be restored"),
            (Err(error), Ok(())) => Err(error),
            (Ok(()), Err(_)) => Err("Address-space destroyed but original CR3 could not be restored"),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    /// Destroy an inactive address space and release all privately owned frames.
    ///
    /// Interrupts must be disabled, PCID and five-level paging must be off,
    /// and the permanent kernel root must be active. The caller must ensure
    /// no other CPU or address space shares these privately owned frames.
    pub(crate) fn destroy(&mut self) -> Result<(), &'static str> {
        if !interrupts_are_disabled() {
            return Err("Address-space destruction requires interrupts disabled");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.destroy_locked()
    }

    fn destroy_locked(&mut self) -> Result<(), &'static str> {
        if self.root_physical == 0 || self.owned_count == 0 {
            return Err("Address space has already been destroyed");
        }

        if !interrupts_are_disabled() {
            return Err("Address-space destruction requires interrupts disabled");
        }

        let cr4 = read_cr4();
        if cr4 & (1 << 17) != 0 {
            return Err("PCID must be disabled for address-space destruction");
        }
        if cr4 & (1 << 12) != 0 {
            return Err("Five-level paging is not supported");
        }

        let kernel_root = kernel_root()?;
        if self.root_physical == kernel_root {
            return Err("Cannot destroy the permanent kernel address space");
        }
        if read_cr3() & ADDRESS_MASK != kernel_root {
            return Err("Kernel root must be active before address-space destruction");
        }

        self.validate_private_tree(kernel_root)?;

        // Save and detach all private lower-half PML4 entries first.
        let mut saved_entries = [0u64; 256];

        for index in 0..256 {
            let pointer = Self::entry_ptr(self.root_physical, index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };
            saved_entries[index] = entry;
            unsafe { core::ptr::write_volatile(pointer, 0) };
        }

        // free_frames validates the complete batch before releasing any frame.
        // The root is first in owned_frames, so it is last to be reused by the
        // allocator's LIFO free stack.
        if let Err(error) = memory::free_frames(&self.owned_frames[..self.owned_count]) {
            for (index, entry) in saved_entries.iter().enumerate() {
                if let Ok(pointer) = Self::entry_ptr(self.root_physical, index) {
                    unsafe { core::ptr::write_volatile(pointer, *entry) };
                }
            }
            return Err(error);
        }

        self.root_physical = 0;
        self.owned_frames = [0; MAX_OWNED_FRAMES];
        self.owned_count = 0;

        Ok(())
    }

    /// D68 fork: deep-copy the private user half into a fresh
    /// kernel-rooted address space. There is no copy-on-write: every
    /// reachable intermediate table and data page gets a new frame,
    /// its contents are copied through the HHDM, and the parent entry
    /// flags are replicated exactly (including a clear leaf U/S bit
    /// for PROT_NONE, writable, and NX). Unmapped frames retained in
    /// the parent's ownership list are not copied. The parent tree
    /// is fully validated before anything is allocated, so the child
    /// frame need is bounded by the parent's reachable frame count,
    /// itself at most MAX_OWNED_FRAMES. On any failure the partial
    /// child is destroyed and the parent is untouched; no partial
    /// space is ever returned.
    ///
    /// Locking/CR3: the copy runs under ADDRESS_SPACE_LOCK (rank 5;
    /// the PMM rank-10 lock nests beneath it, as in destroy). The
    /// caller runs with the parent's CR3 active (Linux syscall
    /// entry) and interrupts disabled; every table and data frame is
    /// reached through the HHDM in the shared kernel half, which is
    /// identical in the parent, child, and permanent kernel roots,
    /// so no CR3 switch is needed for the copy itself. The child has
    /// never been active, so no TLB invalidation is required, and
    /// parent entries are never written. Rollback uses
    /// destroy_inactive after the copy lock is released, which
    /// temporarily selects the permanent kernel root and restores
    /// the caller's CR3.
    pub(crate) fn duplicate_user_half(&self) -> Result<AddressSpace, &'static str> {
        let mut child = {
            let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
            // Pre-validate before allocating: a malformed or cyclic
            // parent tree fails here with nothing allocated.
            self.validate_private_tree(kernel_root()?)?;
            let mut child = Self::create_kernel_locked()?;
            let child_root = child.root_physical;
            match self.copy_user_table(&mut child, self.root_physical, child_root, 0) {
                Ok(()) => child,
                Err(error) => {
                    // Destroy the partial child below, outside the
                    // copy lock (destroy_inactive takes it again).
                    drop(_guard);
                    if let Err(destroy_error) = child.destroy_inactive() {
                        crate::kprintln!(
                            "[LINUX-ABI] WARN: fork partial address-space rollback failed: {}",
                            destroy_error
                        );
                    }
                    return Err(error);
                }
            }
        };
        // The finished child must satisfy the same private-tree
        // invariants as any other space before it is published.
        let validation = {
            let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
            child.validate_private_tree(kernel_root()?)
        };
        if let Err(error) = validation {
            if let Err(destroy_error) = child.destroy_inactive() {
                crate::kprintln!(
                    "[LINUX-ABI] WARN: fork invalid child address-space rollback failed: {}",
                    destroy_error
                );
            }
            return Err(error);
        }
        Ok(child)
    }

    /// Recursively copy one page-table level (0=PML4 user half,
    /// 1=PDPT, 2=PD, 3=PT leaves) from the parent into the child.
    /// The caller holds ADDRESS_SPACE_LOCK and has already validated
    /// the parent tree, so every present entry names an owned frame
    /// and no huge pages exist above the leaf level.
    fn copy_user_table(
        &self,
        child: &mut AddressSpace,
        parent_table: u64,
        child_table: u64,
        level: usize,
    ) -> Result<(), &'static str> {
        let entries = if level == 0 { 256 } else { 512 };
        for index in 0..entries {
            let parent_entry =
                unsafe { core::ptr::read_volatile(Self::entry_ptr(parent_table, index)?) };
            if parent_entry & PRESENT == 0 {
                continue;
            }
            let parent_frame = parent_entry & ADDRESS_MASK;
            let child_frame = vm::allocate_zeroed_frame()?;
            if let Err(error) = child.record_frame(child_frame) {
                // Never leak a frame that ownership recording refused.
                let _ = memory::free_frame(child_frame);
                return Err(error);
            }
            let child_pointer = Self::entry_ptr(child_table, index)?;
            unsafe {
                core::ptr::write_volatile(
                    child_pointer,
                    copied_entry(parent_entry, child_frame),
                );
            }
            if level == 3 {
                // Leaf data page: copy the full frame contents.
                let source = hhdm::phys_to_virt(parent_frame).ok_or("HHDM unavailable")?;
                let destination = hhdm::phys_to_virt(child_frame).ok_or("HHDM unavailable")?;
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        source,
                        destination,
                        PAGE_SIZE as usize,
                    );
                }
            } else {
                self.copy_user_table(child, parent_frame, child_frame, level + 1)?;
            }
        }
        Ok(())
    }

    pub(crate) const fn root_physical(&self) -> u64 {
        self.root_physical
    }

    pub(crate) const fn owned_frame_count(&self) -> usize {
        self.owned_count
    }

    fn owns_frame(&self, frame: u64) -> bool {
        self.owned_frames[..self.owned_count].contains(&frame)
    }

    fn record_frame(&mut self, frame: u64) -> Result<(), &'static str> {
        if self.owned_count == MAX_OWNED_FRAMES {
            return Err("Address-space frame ownership limit reached");
        }

        self.owned_frames[self.owned_count] = frame;
        self.owned_count += 1;
        Ok(())
    }

    fn entry_ptr(table: u64, index: usize) -> Result<*mut u64, &'static str> {
        if index >= 512 {
            return Err("Invalid page-table index");
        }

        let physical = table
            .checked_add((index as u64) * 8)
            .ok_or("Page-table address overflow")?;

        let virtual_address = hhdm::phys_to_virt(physical).ok_or("HHDM unavailable")?;

        Ok(virtual_address.cast::<u64>())
    }

    fn ensure_user_table(&mut self, parent: u64, index: usize) -> Result<u64, &'static str> {
        let pointer = Self::entry_ptr(parent, index)?;
        let entry = unsafe { core::ptr::read_volatile(pointer) };

        if entry & PRESENT != 0 {
            if entry & HUGE_PAGE != 0 {
                return Err("Huge page conflicts with user mapping");
            }

            let child = entry & ADDRESS_MASK;

            if !self.owns_frame(child) {
                return Err("Refusing to modify a non-owned page table");
            }

            unsafe {
                core::ptr::write_volatile(pointer, entry | PRESENT | WRITABLE | USER);
            }

            return Ok(child);
        }

        let child = vm::allocate_zeroed_frame()?;
        self.record_frame(child)?;

        unsafe {
            core::ptr::write_volatile(pointer, child | PRESENT | WRITABLE | USER);
        }

        Ok(child)
    }

    fn user_pte_pointer(&self, virtual_address: u64) -> Result<*mut u64, &'static str> {
        if virtual_address < PAGE_SIZE
            || virtual_address >= USER_LIMIT
            || virtual_address & (PAGE_SIZE - 1) != 0
        {
            return Err("Invalid user virtual address");
        }
        let indices = [
            ((virtual_address >> 39) & 0x1ff) as usize,
            ((virtual_address >> 30) & 0x1ff) as usize,
            ((virtual_address >> 21) & 0x1ff) as usize,
            ((virtual_address >> 12) & 0x1ff) as usize,
        ];
        if indices[0] >= 256 {
            return Err("User address entered kernel PML4 range");
        }
        let mut table = self.root_physical;
        for index in &indices[..3] {
            let pointer = Self::entry_ptr(table, *index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };
            if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 || entry & USER == 0 {
                return Err("User page-table path is absent or invalid");
            }
            let child = entry & ADDRESS_MASK;
            if !self.owns_frame(child) {
                return Err("User page-table path contains a non-owned frame");
            }
            table = child;
        }
        Self::entry_ptr(table, indices[3])
    }

    fn replace_user_page_for_shootdown_locked(
        &mut self,
        virtual_address: u64,
    ) -> Result<(u64, u64), &'static str> {
        let pte = self.user_pte_pointer(virtual_address)?;
        let old_entry = unsafe { core::ptr::read_volatile(pte) };
        if old_entry & PRESENT == 0 || old_entry & USER == 0 {
            return Err("D24-K replacement requires an existing user PTE");
        }
        let old_frame = old_entry & ADDRESS_MASK;
        if !self.owns_frame(old_frame) {
            return Err("D24-K old user frame is not owned by the address space");
        }
        if self.owned_count == MAX_OWNED_FRAMES {
            return Err("D24-K address-space ownership capacity exhausted");
        }
        let new_frame = vm::allocate_zeroed_frame()?;
        self.record_frame(new_frame)?;
        let new_entry = (old_entry & !ADDRESS_MASK) | new_frame;
        unsafe { core::ptr::write_volatile(pte, new_entry) };
        Ok((old_frame, new_frame))
    }

    fn reclaim_retired_user_frame_locked(
        &mut self,
        virtual_address: u64,
        retired_frame: u64,
        replacement_frame: u64,
    ) -> Result<(), &'static str> {
        let pte = self.user_pte_pointer(virtual_address)?;
        let entry = unsafe { core::ptr::read_volatile(pte) };
        if entry & PRESENT == 0 || entry & ADDRESS_MASK != replacement_frame {
            return Err("D24-K replacement PTE changed before retired-frame reclamation");
        }
        if retired_frame == replacement_frame || !self.owns_frame(retired_frame) {
            return Err("D24-K retired frame is not privately owned");
        }
        let index = self.owned_frames[..self.owned_count]
            .iter()
            .position(|frame| *frame == retired_frame)
            .ok_or("D24-K retired frame ownership record is missing")?;
        memory::free_frame(retired_frame)?;
        self.owned_frames
            .copy_within((index + 1)..self.owned_count, index);
        self.owned_count -= 1;
        self.owned_frames[self.owned_count] = 0;
        Ok(())
    }

    /// Allocates a zeroed user frame and maps it into this address space.
    ///
    /// The returned value is the physical address of the user data frame.
    /// Frames are retained because physical-frame reclamation is not yet
    /// implemented.
    pub(crate) fn map_zeroed_user_page(
        &mut self,
        virtual_address: u64,
        flags: UserPageFlags,
    ) -> Result<u64, &'static str> {
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.map_zeroed_user_page_locked(virtual_address, flags)
    }

    fn map_zeroed_user_page_locked(
        &mut self,
        virtual_address: u64,
        flags: UserPageFlags,
    ) -> Result<u64, &'static str> {
        if virtual_address < PAGE_SIZE
            || virtual_address >= USER_LIMIT
            || virtual_address & (PAGE_SIZE - 1) != 0
        {
            return Err("Invalid user virtual address");
        }

        if flags.writable && flags.executable {
            return Err("Writable executable user pages are forbidden");
        }

        // Worst case: three intermediate tables and one data frame.
        if self.owned_count + 4 > MAX_OWNED_FRAMES {
            return Err("Insufficient address-space ownership capacity");
        }

        let pml4_index = ((virtual_address >> 39) & 0x1ff) as usize;
        let pdpt_index = ((virtual_address >> 30) & 0x1ff) as usize;
        let pd_index = ((virtual_address >> 21) & 0x1ff) as usize;
        let pt_index = ((virtual_address >> 12) & 0x1ff) as usize;

        if pml4_index >= 256 {
            return Err("User address entered kernel PML4 range");
        }

        let pdpt = self.ensure_user_table(self.root_physical, pml4_index)?;
        let pd = self.ensure_user_table(pdpt, pdpt_index)?;
        let pt = self.ensure_user_table(pd, pd_index)?;

        let pte_pointer = Self::entry_ptr(pt, pt_index)?;
        let existing = unsafe { core::ptr::read_volatile(pte_pointer) };

        if existing & PRESENT != 0 {
            return Err("User virtual page is already mapped");
        }

        let data_frame = vm::allocate_zeroed_frame()?;
        self.record_frame(data_frame)?;

        let mut entry = data_frame | PRESENT | USER;

        if flags.writable {
            entry |= WRITABLE;
        }

        if !flags.executable {
            entry |= NX;
        }

        unsafe {
            core::ptr::write_volatile(pte_pointer, entry);
            let active_cr3: u64;
            core::arch::asm!("mov {}, cr3", out(reg) active_cr3, options(nomem, nostack, preserves_flags));
            if active_cr3 & ADDRESS_MASK == self.root_physical {
                core::arch::asm!("invlpg [{}]", in(reg) virtual_address, options(nostack, preserves_flags));
            }
        }

        Ok(data_frame)
    }

    /// Write one naturally aligned 64-bit value into a writable, privately
    /// owned user mapping while the address space is inactive. Used by the
    /// ELF relocation loader before the new process is published.
    pub(crate) fn write_user_u64(
        &mut self,
        virtual_address: u64,
        value: u64,
    ) -> Result<(), &'static str> {
        if virtual_address & 7 != 0
            || virtual_address
                .checked_add(8)
                .map_or(true, |end| end > USER_LIMIT)
        {
            return Err("ELF relocation target is unaligned or outside user range");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        let page = virtual_address & !(PAGE_SIZE - 1);
        let offset = (virtual_address & (PAGE_SIZE - 1)) as usize;
        if offset > PAGE_SIZE as usize - 8 {
            return Err("ELF relocation crosses a user-page boundary");
        }
        let pte = self.user_pte_pointer(page)?;
        let entry = unsafe { core::ptr::read_volatile(pte) };
        if entry & (PRESENT | USER | WRITABLE) != (PRESENT | USER | WRITABLE) {
            return Err("ELF relocation target is not a writable user mapping");
        }
        let frame = entry & ADDRESS_MASK;
        if !self.owns_frame(frame) {
            return Err("ELF relocation target frame is not owned by address space");
        }
        let alias = hhdm::phys_to_virt(frame).ok_or("ELF relocation target lacks HHDM mapping")?;
        unsafe {
            core::ptr::write_volatile(alias.add(offset).cast::<u64>(), value);
        }
        Ok(())
    }

    /// Frame backing one user page, requiring the leaf to be a
    /// present, user, writable mapping of a privately owned frame
    /// (D71 tid-pointer writes). Intermediate tables must already
    /// be present user tables naming owned frames, exactly as
    /// `user_pte_pointer` requires, so a PROT_NONE leaf (clear
    /// U/S), a read-only leaf, and an unmapped page all fail.
    fn user_writable_page_frame(&self, page: u64) -> Result<u64, &'static str> {
        let pte = self.user_pte_pointer(page)?;
        let entry = unsafe { core::ptr::read_volatile(pte) };
        if entry & (PRESENT | USER | WRITABLE) != (PRESENT | USER | WRITABLE) {
            return Err("User page is not a writable user mapping");
        }
        let frame = entry & ADDRESS_MASK;
        if !self.owns_frame(frame) {
            return Err("User page frame is not owned by address space");
        }
        Ok(frame)
    }

    /// Whether `[address, address + length)` lies wholly in
    /// writable, privately owned user pages of this space (D71).
    /// Used to validate a `CLONE_CHILD_SETTID` pointer against
    /// the parent before the deep copy, so a bad pointer is
    /// EFAULT with no child created; the child's copy carries
    /// identical leaf flags, so the same range is writable there.
    pub(crate) fn user_range_writable(&self, address: u64, length: usize) -> bool {
        if length == 0 {
            return false;
        }
        let Some(end) = address
            .checked_add(length as u64)
            .and_then(|end| end.checked_sub(1))
        else {
            return false;
        };
        if end >= USER_LIMIT {
            return false;
        }
        let _guard = match ADDRESS_SPACE_LOCK.lock_irqsave() {
            Ok(guard) => guard,
            Err(_) => return false,
        };
        let mut page = address & !(PAGE_SIZE - 1);
        let last_page = end & !(PAGE_SIZE - 1);
        loop {
            if self.user_writable_page_frame(page).is_err() {
                return false;
            }
            if page == last_page {
                return true;
            }
            page += PAGE_SIZE;
        }
    }

    /// Write one 32-bit value into writable, privately owned user
    /// pages of this space through the HHDM (D71
    /// `CLONE_CHILD_SETTID` into the unpublished child copy and
    /// `CLONE_CHILD_CLEARTID` clearing at teardown, before the
    /// space is destroyed). The value may be unaligned and may
    /// cross a page boundary: every spanned page is validated
    /// before any byte is written, so a failure writes nothing.
    /// The caller need not have this space active; the frames are
    /// reached through the shared kernel-half HHDM, as in the
    /// fork copy. No TLB invalidation is needed for a data write.
    pub(crate) fn write_user_i32(
        &self,
        address: u64,
        value: i32,
    ) -> Result<(), &'static str> {
        let end = address
            .checked_add(4)
            .ok_or("User i32 target overflows the address space")?;
        if end > USER_LIMIT {
            return Err("User i32 target is outside the user range");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        // Validate every spanned page (at most two) before writing
        // any byte, so a bad second page cannot leave a torn value.
        let first_page = address & !(PAGE_SIZE - 1);
        let last_page = (end - 1) & !(PAGE_SIZE - 1);
        let first_frame = self.user_writable_page_frame(first_page)?;
        let last_frame = if last_page == first_page {
            first_frame
        } else {
            self.user_writable_page_frame(last_page)?
        };
        let bytes = value.to_le_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            let target = address + index as u64;
            let frame = if target & !(PAGE_SIZE - 1) == first_page {
                first_frame
            } else {
                last_frame
            };
            let alias = hhdm::phys_to_virt(frame)
                .ok_or("User i32 target lacks HHDM mapping")?;
            let offset = (target & (PAGE_SIZE - 1)) as usize;
            unsafe {
                core::ptr::write_volatile(alias.add(offset), *byte);
            }
        }
        Ok(())
    }

    /// Frame backing one user page, requiring a present, user,
    /// privately owned leaf and, when `writable`, a writable
    /// one (D73 signal-frame copies). The read form of
    /// `user_writable_page_frame`, for `rt_sigreturn` reading
    /// a frame the handler may have made read-only after
    /// delivery — Linux reads it regardless of writability.
    fn user_page_frame(&self, page: u64, writable: bool) -> Result<u64, &'static str> {
        let pte = self.user_pte_pointer(page)?;
        let entry = unsafe { core::ptr::read_volatile(pte) };
        let required = if writable {
            PRESENT | USER | WRITABLE
        } else {
            PRESENT | USER
        };
        if entry & required != required {
            return Err("User page is not a suitable user mapping");
        }
        let frame = entry & ADDRESS_MASK;
        if !self.owns_frame(frame) {
            return Err("User page frame is not owned by address space");
        }
        Ok(frame)
    }

    /// Copy `bytes` into writable, privately owned user pages
    /// of this space through the HHDM (D73 `rt_sigframe`
    /// construction). The caller need not have this space
    /// active: a signal delivered to a Ready or parked
    /// process builds its frame in that process's space from
    /// the sender's syscall, exactly as the D71 tid writes
    /// reach an inactive space. Every spanned page is
    /// validated before any byte is written, so a failure
    /// writes nothing and the caller can fail the delivery
    /// cleanly instead of leaving a torn frame. Bounded to
    /// two pages: the only caller copies one 560-byte frame.
    pub(crate) fn write_user_bytes(
        &self,
        address: u64,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        if bytes.is_empty() || bytes.len() > 2 * PAGE_SIZE as usize {
            return Err("User byte copy length is outside supported bounds");
        }
        let end = address
            .checked_add(bytes.len() as u64)
            .ok_or("User byte copy target overflows the address space")?;
        if end > USER_LIMIT {
            return Err("User byte copy target is outside the user range");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        let first_page = address & !(PAGE_SIZE - 1);
        let last_page = (end - 1) & !(PAGE_SIZE - 1);
        let mut frames = [0u64; 2];
        frames[0] = self.user_page_frame(first_page, true)?;
        frames[1] = if last_page == first_page {
            frames[0]
        } else {
            self.user_page_frame(last_page, true)?
        };
        for (index, byte) in bytes.iter().enumerate() {
            let target = address + index as u64;
            let frame = if target & !(PAGE_SIZE - 1) == first_page {
                frames[0]
            } else {
                frames[1]
            };
            let alias = hhdm::phys_to_virt(frame)
                .ok_or("User byte copy target lacks HHDM mapping")?;
            let offset = (target & (PAGE_SIZE - 1)) as usize;
            unsafe {
                core::ptr::write_volatile(alias.add(offset), *byte);
            }
        }
        Ok(())
    }

    /// Copy user bytes out of present, privately owned user
    /// pages of this space through the HHDM (D73
    /// `rt_sigreturn` frame read). Every spanned page is
    /// validated before any byte is read, so a failure reads
    /// nothing. Bounded like `write_user_bytes`.
    pub(crate) fn read_user_bytes(
        &self,
        address: u64,
        out: &mut [u8],
    ) -> Result<(), &'static str> {
        if out.is_empty() || out.len() > 2 * PAGE_SIZE as usize {
            return Err("User byte copy length is outside supported bounds");
        }
        let end = address
            .checked_add(out.len() as u64)
            .ok_or("User byte copy source overflows the address space")?;
        if end > USER_LIMIT {
            return Err("User byte copy source is outside the user range");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        let first_page = address & !(PAGE_SIZE - 1);
        let last_page = (end - 1) & !(PAGE_SIZE - 1);
        let mut frames = [0u64; 2];
        frames[0] = self.user_page_frame(first_page, false)?;
        frames[1] = if last_page == first_page {
            frames[0]
        } else {
            self.user_page_frame(last_page, false)?
        };
        for (index, byte) in out.iter_mut().enumerate() {
            let target = address + index as u64;
            let frame = if target & !(PAGE_SIZE - 1) == first_page {
                frames[0]
            } else {
                frames[1]
            };
            let alias = hhdm::phys_to_virt(frame)
                .ok_or("User byte copy source lacks HHDM mapping")?;
            let offset = (target & (PAGE_SIZE - 1)) as usize;
            *byte = unsafe { core::ptr::read_volatile(alias.add(offset)) };
        }
        Ok(())
    }

    /// Read one naturally aligned 64-bit value from a present, privately
    /// owned user mapping while the address space is inactive. This is used
    /// by the ELF loader to validate post-relocation lifecycle array entries.
    pub(crate) fn read_user_u64(
        &self,
        virtual_address: u64,
    ) -> Result<u64, &'static str> {
        if virtual_address & 7 != 0
            || virtual_address
                .checked_add(8)
                .map_or(true, |end| end > USER_LIMIT)
        {
            return Err("ELF lifecycle read is unaligned or outside user range");
        }
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        let page = virtual_address & !(PAGE_SIZE - 1);
        let offset = (virtual_address & (PAGE_SIZE - 1)) as usize;
        if offset > PAGE_SIZE as usize - 8 {
            return Err("ELF lifecycle read crosses a user-page boundary");
        }
        let pte = self.user_pte_pointer(page)?;
        let entry = unsafe { core::ptr::read_volatile(pte) };
        if entry & (PRESENT | USER) != (PRESENT | USER) {
            return Err("ELF lifecycle array is not a present user mapping");
        }
        let frame = entry & ADDRESS_MASK;
        if !self.owns_frame(frame) {
            return Err("ELF lifecycle array frame is not owned by address space");
        }
        let alias = hhdm::phys_to_virt(frame).ok_or("ELF lifecycle array lacks HHDM mapping")?;
        Ok(unsafe { core::ptr::read_volatile(alias.add(offset).cast::<u64>()) })
    }

    /// Change protection on one owned user page. PROT_NONE is represented by
    /// clearing the leaf U/S bit; all transitions invalidate the local TLB.
    pub(crate) fn protect_user_page(
        &mut self,
        virtual_address: u64,
        prot: u64,
    ) -> Result<(), &'static str> {
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        if virtual_address < PAGE_SIZE
            || virtual_address >= USER_LIMIT
            || virtual_address & (PAGE_SIZE - 1) != 0
            || prot & !7 != 0
            || (prot & 2 != 0 && prot & 4 != 0)
        {
            return Err("Invalid user page protection request");
        }
        let indices = [
            ((virtual_address >> 39) & 0x1ff) as usize,
            ((virtual_address >> 30) & 0x1ff) as usize,
            ((virtual_address >> 21) & 0x1ff) as usize,
            ((virtual_address >> 12) & 0x1ff) as usize,
        ];
        if indices[0] >= 256 {
            return Err("User address entered kernel PML4 range");
        }
        let mut table = self.root_physical;
        for index in &indices[..3] {
            let entry = unsafe { core::ptr::read_volatile(Self::entry_ptr(table, *index)?) };
            if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 || entry & USER == 0 {
                return Err("User page-table path is absent or invalid");
            }
            table = entry & ADDRESS_MASK;
            if !self.owns_frame(table) {
                return Err("User page-table path is not privately owned");
            }
        }
        let pte_ptr = Self::entry_ptr(table, indices[3])?;
        let mut pte = unsafe { core::ptr::read_volatile(pte_ptr) };
        if pte & PRESENT == 0 || !self.owns_frame(pte & ADDRESS_MASK) {
            return Err("User page is not mapped or not owned");
        }
        pte &= !(WRITABLE | NX | USER);
        if prot & 2 != 0 {
            pte |= WRITABLE;
        }
        if prot & 4 == 0 {
            pte |= NX;
        }
        if prot != 0 {
            pte |= USER;
        }
        unsafe {
            core::ptr::write_volatile(pte_ptr, pte);
            let active_cr3: u64;
            core::arch::asm!("mov {}, cr3", out(reg) active_cr3, options(nomem, nostack, preserves_flags));
            if active_cr3 & ADDRESS_MASK == self.root_physical {
                core::arch::asm!("invlpg [{}]", in(reg) virtual_address, options(nostack, preserves_flags));
            }
        }
        Ok(())
    }

    /// Reclaim an empty, privately owned child page table.
    ///
    /// The parent entry is restored if the PMM refuses the release.
    fn reclaim_empty_table(&mut self, parent: u64, index: usize, child: u64) -> bool {
        let Some(owned_index) = self.owned_frames[..self.owned_count]
            .iter()
            .position(|frame| *frame == child)
        else {
            return false;
        };

        // A table is reclaimable only when none of its entries are present.
        for slot in 0..512 {
            let Ok(pointer) = Self::entry_ptr(child, slot) else {
                return false;
            };

            if unsafe { core::ptr::read_volatile(pointer) } & PRESENT != 0 {
                return false;
            }
        }

        let Ok(parent_pointer) = Self::entry_ptr(parent, index) else {
            return false;
        };

        let parent_entry = unsafe { core::ptr::read_volatile(parent_pointer) };

        if parent_entry & PRESENT == 0
            || parent_entry & ADDRESS_MASK != child
            || parent_entry & USER == 0
        {
            return false;
        }

        // Disconnect the table before making its frame available.
        unsafe {
            core::ptr::write_volatile(parent_pointer, 0);
        }

        if memory::free_frame(child).is_err() {
            // Keep the still-owned table reachable if release fails.
            unsafe {
                core::ptr::write_volatile(parent_pointer, parent_entry);
            }
            return false;
        }

        self.owned_frames
            .copy_within((owned_index + 1)..self.owned_count, owned_index);
        self.owned_count -= 1;
        self.owned_frames[self.owned_count] = 0;

        true
    }

    /// Remove a privately owned user mapping. When the address space is
    /// active on this CPU, invalidate the local translation before reclaiming
    /// its data frame. Remote shootdown is not yet provided for Linux mappings.
    pub(crate) fn unmap_user_page(&mut self, virtual_address: u64) -> Result<u64, &'static str> {
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.unmap_user_page_locked(virtual_address)
    }

    fn unmap_user_page_locked(&mut self, virtual_address: u64) -> Result<u64, &'static str> {
        if virtual_address < PAGE_SIZE
            || virtual_address >= USER_LIMIT
            || virtual_address & (PAGE_SIZE - 1) != 0
        {
            return Err("Invalid user virtual address");
        }

        let active_cr3: u64;
        unsafe {
            core::arch::asm!(
                "mov {}, cr3",
                out(reg) active_cr3,
                options(nomem, nostack, preserves_flags)
            );
        }

        let active_here = active_cr3 & ADDRESS_MASK == self.root_physical;
        // The current process may unmap its own pages from a syscall. The
        // scheduler never runs one process concurrently on two CPUs; remote
        // address-space shootdown remains a separate SMP extension.

        let indices = [
            ((virtual_address >> 39) & 0x1ff) as usize,
            ((virtual_address >> 30) & 0x1ff) as usize,
            ((virtual_address >> 21) & 0x1ff) as usize,
            ((virtual_address >> 12) & 0x1ff) as usize,
        ];

        if indices[0] >= 256 {
            return Err("User address entered kernel PML4 range");
        }

        let mut table = self.root_physical;
        let mut path = [self.root_physical; 4];

        for (level, index) in indices[..3].iter().enumerate() {
            let pointer = Self::entry_ptr(table, *index)?;
            let entry = unsafe { core::ptr::read_volatile(pointer) };

            if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 || entry & USER == 0 {
                return Err("User page-table path is absent or invalid");
            }

            let child = entry & ADDRESS_MASK;

            if !self.owns_frame(child) {
                return Err("Refusing to traverse a non-owned page table");
            }

            table = child;
            path[level + 1] = child;
        }

        let pte_pointer = Self::entry_ptr(table, indices[3])?;
        let pte = unsafe { core::ptr::read_volatile(pte_pointer) };

        if pte & PRESENT == 0 {
            return Err("User page is not mapped");
        }

        let frame = pte & ADDRESS_MASK;

        if !self.owns_frame(frame) {
            return Err("Refusing to unmap a non-owned physical frame");
        }

        unsafe {
            core::ptr::write_volatile(pte_pointer, 0);
            if active_here {
                core::arch::asm!("invlpg [{}]", in(reg) virtual_address, options(nostack, preserves_flags));
            }
        }

        // Reclaim empty private tables from the bottom upward:
        // PT -> PD -> PDPT. Stop as soon as a table still has entries.
        if self.reclaim_empty_table(path[2], indices[2], path[3]) {
            if self.reclaim_empty_table(path[1], indices[1], path[2]) {
                self.reclaim_empty_table(path[0], indices[0], path[1]);
            }
        }

        Ok(frame)
    }

    /// Unmap a user page and return its data frame to the PMM.
    /// Intermediate page tables remain allocated and owned.
    pub(crate) fn release_user_page(&mut self, virtual_address: u64) -> Result<u64, &'static str> {
        let _guard = ADDRESS_SPACE_LOCK.lock_irqsave()?;
        self.release_user_page_locked(virtual_address)
    }

    fn release_user_page_locked(&mut self, virtual_address: u64) -> Result<u64, &'static str> {
        let frame = self.unmap_user_page_locked(virtual_address)?;

        let index = self.owned_frames[..self.owned_count]
            .iter()
            .position(|owned| *owned == frame)
            .ok_or("Released frame is not owned by this address space")?;

        memory::free_frame(frame)?;

        self.owned_frames
            .copy_within((index + 1)..self.owned_count, index);
        self.owned_count -= 1;
        self.owned_frames[self.owned_count] = 0;

        Ok(frame)
    }
}

/// D68 fork entry replication: the child entry names the new frame
/// and carries every parent flag bit exactly — present, writable,
/// user (clear for a PROT_NONE leaf), accessed/dirty, PAT/global
/// positions, and NX. Only the frame-address field changes.
fn copied_entry(parent_entry: u64, child_frame: u64) -> u64 {
    (parent_entry & !ADDRESS_MASK) | (child_frame & ADDRESS_MASK)
}

#[cfg(test)]
mod d68_fork_copy_tests {
    use super::{copied_entry, ADDRESS_MASK, NX, PRESENT, USER, WRITABLE};

    #[test]
    fn copied_leaf_replicates_flags_exactly() {
        // Writable, user, NX data page (typical heap/stack leaf).
        let parent = 0x0012_3000 | PRESENT | WRITABLE | USER | NX;
        let child = copied_entry(parent, 0x0045_6000);
        assert_eq!(child & ADDRESS_MASK, 0x0045_6000);
        assert_eq!(child & !ADDRESS_MASK, parent & !ADDRESS_MASK);
        // Executable read-only leaf (typical text page): no writable,
        // no NX, still user.
        let text = 0x0012_3000 | PRESENT | USER;
        let child = copied_entry(text, 0x0045_6000);
        assert_eq!(child, 0x0045_6000 | PRESENT | USER);
    }

    #[test]
    fn copied_prot_none_leaf_keeps_user_bit_clear() {
        // PROT_NONE is a present leaf with U/S clear; the copy must
        // not silently become user-accessible.
        let parent = 0x0012_3000 | PRESENT | NX;
        let child = copied_entry(parent, 0x0045_6000);
        assert_eq!(child & USER, 0);
        assert_eq!(child, 0x0045_6000 | PRESENT | NX);
        // Intermediate table entries keep present/writable/user.
        let table = 0x0012_3000 | PRESENT | WRITABLE | USER;
        assert_eq!(
            copied_entry(table, 0x0045_6000),
            0x0045_6000 | PRESENT | WRITABLE | USER
        );
    }
}
