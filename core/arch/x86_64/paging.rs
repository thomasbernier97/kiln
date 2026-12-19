//! x86-64 page tables.
//!
//! An [`AddressSpace`] is one set of page tables: a tree, four levels deep,
//! that says which virtual addresses lead to which physical memory and what
//! may be done there. Kiln runs everything in one address space today, but
//! nothing here assumes that: any number can exist, and they can share the
//! core's half of the address space (see [`AddressSpace::new_sharing_core`]).
//!
//! This module only edits tables. Where the tables' own memory comes from,
//! and how to reach it, is supplied through [`TableMemory`], which lets the
//! same code run in unit tests on the build machine.

pub const PAGE_4K: u64 = 4096;
pub const PAGE_2M: u64 = 2 * 1024 * 1024;

const ENTRIES: usize = 512;
/// The first top-level entry of the upper half of the address space, which
/// belongs to the core.
const UPPER_HALF: usize = 256;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const LARGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// One page table: 512 entries.
pub type Table = [u64; ENTRIES];

/// Supplies memory for page tables.
///
/// # Safety
/// `table` must return a pointer that is valid for reads and writes of a
/// whole [`Table`] for every address that `alloc_table` has returned and
/// `free_table` has not yet been given, and `alloc_table` must return
/// memory that is all zeroes and used by nothing else.
pub unsafe trait TableMemory {
    /// Returns the physical address of a new, zeroed, 4 KiB table.
    fn alloc_table(&mut self) -> Option<u64>;
    fn free_table(&mut self, phys: u64);
    /// Where the table at physical address `phys` can be accessed.
    fn table(&self, phys: u64) -> *mut Table;
}

/// What may be done with a mapped page. Reading is always allowed. All
/// mappings are for supervisor mode; Kiln does not use user mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub write: bool,
    pub execute: bool,
}

impl Access {
    pub const READ: Access = Access {
        write: false,
        execute: false,
    };
    pub const READ_WRITE: Access = Access {
        write: true,
        execute: false,
    };
    pub const READ_EXECUTE: Access = Access {
        write: false,
        execute: true,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    /// An address or length is not a multiple of 4 KiB, or the range is not
    /// a valid range of addresses on this CPU.
    BadRange,
    /// Writable and executable at once is never allowed.
    WriteAndExecute,
    /// Part of the range is already mapped.
    AlreadyMapped,
    /// Part of the range is not mapped.
    NotMapped,
    /// The range covers only part of a 2 MiB page.
    SplitsLargePage,
    /// No memory for a new page table.
    OutOfMemory,
}

/// The result of looking up a virtual address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Translation {
    pub phys: u64,
    pub access: Access,
    /// The size of the page the address is in: 4 KiB or 2 MiB.
    pub page_size: u64,
}

/// One set of page tables.
pub struct AddressSpace {
    root: u64,
    /// True if the upper half's tables belong to another address space.
    shares_upper_half: bool,
}

impl AddressSpace {
    /// Creates the core's address space. All 256 top-level entries of the
    /// upper half are filled in now and never change afterwards, so every
    /// address space that shares them sees the same core mappings for ever,
    /// including ones made later.
    pub fn new_core(mem: &mut impl TableMemory) -> Result<Self, MapError> {
        let root = mem.alloc_table().ok_or(MapError::OutOfMemory)?;
        for index in UPPER_HALF..ENTRIES {
            let table = mem.alloc_table().ok_or(MapError::OutOfMemory)?;
            // SAFETY: `root` was just allocated from `mem`, so `mem.table`
            // gives a valid pointer to it and nothing else is using it.
            unsafe { (*mem.table(root))[index] = table | PRESENT | WRITABLE };
        }
        Ok(Self {
            root,
            shares_upper_half: false,
        })
    }

    /// Creates another address space whose upper half is the core's and
    /// whose lower half is empty and its own.
    pub fn new_sharing_core(
        core: &AddressSpace,
        mem: &mut impl TableMemory,
    ) -> Result<Self, MapError> {
        let root = mem.alloc_table().ok_or(MapError::OutOfMemory)?;
        // SAFETY: both roots came from `mem` and are distinct tables, so
        // both pointers are valid and do not overlap.
        unsafe {
            let from: &Table = &*mem.table(core.root);
            let to: &mut Table = &mut *mem.table(root);
            to[UPPER_HALF..].copy_from_slice(&from[UPPER_HALF..]);
        }
        Ok(Self {
            root,
            shares_upper_half: true,
        })
    }

    /// The physical address of the top-level table, as the CPU wants it.
    pub fn root(&self) -> u64 {
        self.root
    }

    /// Maps `len` bytes at virtual address `virt` to physical address
    /// `phys`. Uses 2 MiB pages wherever alignment and length allow.
    ///
    /// If this fails part-way, pages mapped so far stay mapped.
    ///
    /// # Safety
    /// If this address space is, or ever becomes, active on a CPU, the
    /// mapping gives running code access to `phys`. The caller must make
    /// sure that is sound: for example that writable access to a frame is
    /// not handed to two owners.
    pub unsafe fn map(
        &mut self,
        mem: &mut impl TableMemory,
        virt: u64,
        phys: u64,
        len: u64,
        access: Access,
    ) -> Result<(), MapError> {
        check_range(virt, len)?;
        if !phys.is_multiple_of(PAGE_4K) || phys & !ADDRESS != 0 {
            return Err(MapError::BadRange);
        }
        if access.write && access.execute {
            return Err(MapError::WriteAndExecute);
        }
        if self.shares_upper_half && virt + len > LOWER_HALF_END {
            // The upper half belongs to the core's address space.
            return Err(MapError::BadRange);
        }
        let mut flags = PRESENT;
        if access.write {
            flags |= WRITABLE;
        }
        if !access.execute {
            flags |= NO_EXECUTE;
        }

        let mut offset = 0;
        while offset < len {
            let (v, p) = (virt + offset, phys + offset);
            let large =
                v.is_multiple_of(PAGE_2M) && p.is_multiple_of(PAGE_2M) && len - offset >= PAGE_2M;
            // SAFETY: tables are reached only through `mem` from this
            // address space's root, so the pointers are valid; `&mut self`
            // means nothing else is editing these tables.
            unsafe {
                let directory = self.walk(mem, v, 1, true)?.ok_or(MapError::AlreadyMapped)?;
                let entry = &mut (*directory)[index(v, 1)];
                if large {
                    if *entry & PRESENT != 0 {
                        return Err(MapError::AlreadyMapped);
                    }
                    *entry = p | flags | LARGE;
                    offset += PAGE_2M;
                    continue;
                }
                let table = self.walk(mem, v, 0, true)?.ok_or(MapError::AlreadyMapped)?;
                let entry = &mut (*table)[index(v, 0)];
                if *entry & PRESENT != 0 {
                    return Err(MapError::AlreadyMapped);
                }
                *entry = p | flags;
                offset += PAGE_4K;
            }
        }
        Ok(())
    }

    /// Removes the mappings for `len` bytes at `virt`. The range must cover
    /// whole pages as they were mapped. Page tables themselves are kept.
    ///
    /// If this fails part-way, pages unmapped so far stay unmapped.
    ///
    /// # Safety
    /// Nothing may still be using the addresses. If the address space is
    /// active, the caller must also make the CPU forget its cached copy of
    /// each mapping before the memory is reused.
    pub unsafe fn unmap(
        &mut self,
        mem: &mut impl TableMemory,
        virt: u64,
        len: u64,
    ) -> Result<(), MapError> {
        check_range(virt, len)?;
        if self.shares_upper_half && virt + len > LOWER_HALF_END {
            return Err(MapError::BadRange);
        }
        let mut offset = 0;
        while offset < len {
            let v = virt + offset;
            // SAFETY: as in `map`.
            unsafe {
                let directory = self.walk(mem, v, 1, false)?.ok_or(MapError::NotMapped)?;
                let entry = &mut (*directory)[index(v, 1)];
                if *entry & PRESENT == 0 {
                    return Err(MapError::NotMapped);
                }
                if *entry & LARGE != 0 {
                    if !v.is_multiple_of(PAGE_2M) || len - offset < PAGE_2M {
                        return Err(MapError::SplitsLargePage);
                    }
                    *entry = 0;
                    offset += PAGE_2M;
                    continue;
                }
                let table = self.walk(mem, v, 0, false)?.ok_or(MapError::NotMapped)?;
                let entry = &mut (*table)[index(v, 0)];
                if *entry & PRESENT == 0 {
                    return Err(MapError::NotMapped);
                }
                *entry = 0;
                offset += PAGE_4K;
            }
        }
        Ok(())
    }

    /// Changes what may be done with `len` bytes of already-mapped memory
    /// at `virt`. The range must cover whole pages as they were mapped.
    ///
    /// # Safety
    /// As for [`Self::map`] when access is added, and as for
    /// [`Self::unmap`] (including making the CPU forget cached mappings)
    /// when access is taken away.
    pub unsafe fn set_access(
        &mut self,
        mem: &mut impl TableMemory,
        virt: u64,
        len: u64,
        access: Access,
    ) -> Result<(), MapError> {
        check_range(virt, len)?;
        if access.write && access.execute {
            return Err(MapError::WriteAndExecute);
        }
        if self.shares_upper_half && virt + len > LOWER_HALF_END {
            return Err(MapError::BadRange);
        }
        let rewrite = |entry: u64| {
            let mut entry = entry & !(WRITABLE | NO_EXECUTE);
            if access.write {
                entry |= WRITABLE;
            }
            if !access.execute {
                entry |= NO_EXECUTE;
            }
            entry
        };
        let mut offset = 0;
        while offset < len {
            let v = virt + offset;
            // SAFETY: as in `map`.
            unsafe {
                let directory = self.walk(mem, v, 1, false)?.ok_or(MapError::NotMapped)?;
                let entry = &mut (*directory)[index(v, 1)];
                if *entry & PRESENT == 0 {
                    return Err(MapError::NotMapped);
                }
                if *entry & LARGE != 0 {
                    if !v.is_multiple_of(PAGE_2M) || len - offset < PAGE_2M {
                        return Err(MapError::SplitsLargePage);
                    }
                    *entry = rewrite(*entry);
                    offset += PAGE_2M;
                    continue;
                }
                let table = self.walk(mem, v, 0, false)?.ok_or(MapError::NotMapped)?;
                let entry = &mut (*table)[index(v, 0)];
                if *entry & PRESENT == 0 {
                    return Err(MapError::NotMapped);
                }
                *entry = rewrite(*entry);
                offset += PAGE_4K;
            }
        }
        Ok(())
    }

    /// Removes every mapping inside `len` bytes at `virt`, skipping parts
    /// that are not mapped, and calls `each(virt, phys, page_size)` for
    /// each page removed. Stretches with nothing mapped are skipped a whole
    /// table at a time, so this is fast even for a very large range that is
    /// mostly empty.
    ///
    /// # Safety
    /// As for [`Self::unmap`].
    pub unsafe fn unmap_sparse(
        &mut self,
        mem: &mut impl TableMemory,
        virt: u64,
        len: u64,
        mut each: impl FnMut(u64, u64, u64),
    ) -> Result<(), MapError> {
        check_range(virt, len)?;
        if self.shares_upper_half && virt + len > LOWER_HALF_END {
            return Err(MapError::BadRange);
        }
        let end = virt.wrapping_add(len); // may be 0: the top of the address space
        let mut v = virt;
        'pages: while v != end {
            let mut table = self.root;
            for level in (0..4).rev() {
                let span = 1u64 << (12 + 9 * level);
                // SAFETY: as in `map`.
                let entry = unsafe { &mut (*mem.table(table))[index(v, level)] };
                if *entry & PRESENT == 0 {
                    // Nothing here: jump to the start of the next entry.
                    let next = (v & !(span - 1)).wrapping_add(span);
                    v = if next.wrapping_sub(virt) >= len {
                        end
                    } else {
                        next
                    };
                    continue 'pages;
                }
                let is_page = level == 0 || (level == 1 && *entry & LARGE != 0);
                if is_page {
                    if !v.is_multiple_of(span) || end.wrapping_sub(v) < span {
                        return Err(MapError::SplitsLargePage);
                    }
                    let phys = *entry & ADDRESS & !(span - 1);
                    *entry = 0;
                    each(v, phys, span);
                    v = v.wrapping_add(span);
                    continue 'pages;
                }
                table = *entry & ADDRESS;
            }
        }
        Ok(())
    }

    /// Looks up where `virt` leads, if anywhere.
    pub fn translate(&self, mem: &impl TableMemory, virt: u64) -> Option<Translation> {
        if !is_canonical(virt) {
            return None;
        }
        let mut table = self.root;
        for level in (0..4).rev() {
            // SAFETY: `table` is this address space's root or was read from
            // a present entry of one of its tables, so `mem` knows it.
            let entry = unsafe { (*mem.table(table))[index(virt, level)] };
            if entry & PRESENT == 0 {
                return None;
            }
            let page_size = match level {
                0 => PAGE_4K,
                1 if entry & LARGE != 0 => PAGE_2M,
                _ => {
                    table = entry & ADDRESS;
                    continue;
                }
            };
            return Some(Translation {
                phys: (entry & ADDRESS & !(page_size - 1)) + (virt & (page_size - 1)),
                access: Access {
                    write: entry & WRITABLE != 0,
                    execute: entry & NO_EXECUTE == 0,
                },
                page_size,
            });
        }
        None
    }

    /// Gives back the memory of this address space's own page tables. The
    /// memory that was mapped is not touched, and tables shared with the
    /// core's address space are left alone.
    ///
    /// # Safety
    /// The address space must not be active on any CPU.
    pub unsafe fn destroy(self, mem: &mut impl TableMemory) {
        let top = if self.shares_upper_half {
            UPPER_HALF
        } else {
            ENTRIES
        };
        // SAFETY: the tables are reachable only from this address space,
        // which is consumed here, so freeing them leaves no user.
        unsafe {
            free_tables(mem, self.root, 3, top);
        }
    }

    /// Returns the table at `level` on the path to `virt` (3 is the root, 0
    /// holds 4 KiB pages), creating missing tables if `create` is set.
    /// `Ok(None)` means a 2 MiB page is in the way, or with `create` unset,
    /// that a table is missing.
    ///
    /// # Safety
    /// The caller must have exclusive access to the tables.
    unsafe fn walk(
        &self,
        mem: &mut impl TableMemory,
        virt: u64,
        level: usize,
        create: bool,
    ) -> Result<Option<*mut Table>, MapError> {
        let mut table = self.root;
        for current in ((level + 1)..4).rev() {
            // SAFETY: `table` is the root or came from a present entry, so
            // `mem.table` returns a valid pointer; access is exclusive.
            let entry = unsafe { &mut (*mem.table(table))[index(virt, current)] };
            if *entry & PRESENT == 0 {
                if !create {
                    return Ok(None);
                }
                let new = mem.alloc_table().ok_or(MapError::OutOfMemory)?;
                // SAFETY: re-borrowed because `alloc_table` needed `mem`;
                // the pointer is valid for the same reason as above.
                unsafe { (*mem.table(table))[index(virt, current)] = new | PRESENT | WRITABLE };
                table = new;
            } else if *entry & LARGE != 0 {
                return Ok(None);
            } else {
                table = *entry & ADDRESS;
            }
        }
        Ok(Some(mem.table(table)))
    }
}

/// Frees the tables below the first `count` entries of `table`, then
/// `table` itself.
///
/// # Safety
/// Nothing may use the tables afterwards.
unsafe fn free_tables(mem: &mut impl TableMemory, table: u64, level: usize, count: usize) {
    if level > 0 {
        for i in 0..count {
            // SAFETY: `table` is a live table of this tree.
            let entry = unsafe { (*mem.table(table))[i] };
            if entry & PRESENT != 0 && entry & LARGE == 0 {
                // SAFETY: the entry points to a lower table of this tree.
                unsafe { free_tables(mem, entry & ADDRESS, level - 1, ENTRIES) };
            }
        }
    }
    mem.free_table(table);
}

/// One past the last address of the lower half.
const LOWER_HALF_END: u64 = 0x0000_8000_0000_0000;
const UPPER_HALF_START: u64 = 0xffff_8000_0000_0000;

fn is_canonical(virt: u64) -> bool {
    !(LOWER_HALF_END..UPPER_HALF_START).contains(&virt)
}

fn check_range(virt: u64, len: u64) -> Result<(), MapError> {
    let aligned = virt.is_multiple_of(PAGE_4K) && len.is_multiple_of(PAGE_4K);
    // The end may be exactly the top of the address space (it wraps to 0).
    let last = virt.wrapping_add(len).wrapping_sub(1);
    let fits = len > 0 && last >= virt;
    // A range may not cross the gap between the two halves.
    let same_half = (virt < LOWER_HALF_END) == (last < LOWER_HALF_END);
    if aligned && fits && is_canonical(virt) && is_canonical(last) && same_half {
        Ok(())
    } else {
        Err(MapError::BadRange)
    }
}

/// The index into the table at `level` for `virt`.
fn index(virt: u64, level: usize) -> usize {
    ((virt >> (12 + 9 * level)) & 0x1ff) as usize
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::boxed::Box;
    use std::cell::UnsafeCell;
    use std::collections::BTreeMap;

    /// Page-table memory for tests: tables live on the heap and are found
    /// by a made-up physical address.
    struct FakeMemory {
        tables: BTreeMap<u64, Box<UnsafeCell<Table>>>,
        next: u64,
        limit: usize,
    }

    impl FakeMemory {
        fn new() -> Self {
            Self {
                tables: BTreeMap::new(),
                next: 0x10_0000,
                limit: usize::MAX,
            }
        }
        fn live(&self) -> usize {
            self.tables.len()
        }
    }

    // SAFETY: each table is a live heap allocation of the right size for as
    // long as it is in the map, and new tables are zeroed and unshared.
    unsafe impl TableMemory for FakeMemory {
        fn alloc_table(&mut self) -> Option<u64> {
            if self.tables.len() >= self.limit {
                return None;
            }
            let phys = self.next;
            self.next += PAGE_4K;
            self.tables
                .insert(phys, Box::new(UnsafeCell::new([0; ENTRIES])));
            Some(phys)
        }
        fn free_table(&mut self, phys: u64) {
            assert!(self.tables.remove(&phys).is_some(), "freed a table twice");
        }
        fn table(&self, phys: u64) -> *mut Table {
            self.tables.get(&phys).expect("not a page table").get()
        }
    }

    const CORE_BASE: u64 = 0xffff_ffff_8000_0000;
    const DIRECT_MAP: u64 = 0xffff_8000_0000_0000;

    #[test]
    fn maps_and_translates_a_4k_page() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, CORE_BASE, 0x5000, PAGE_4K, Access::READ_EXECUTE)
                .unwrap()
        };

        let t = space.translate(&mem, CORE_BASE + 0x123).unwrap();
        assert_eq!(
            t,
            Translation {
                phys: 0x5123,
                access: Access::READ_EXECUTE,
                page_size: PAGE_4K
            }
        );
        assert_eq!(space.translate(&mem, CORE_BASE + PAGE_4K), None);
        assert_eq!(space.translate(&mem, 0x5000), None);
    }

    #[test]
    fn uses_2m_pages_where_alignment_allows() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        // 4 KiB short of 2 MiB-aligned at the start, and 4 KiB past at the end.
        let phys = PAGE_2M - PAGE_4K;
        let len = PAGE_4K + 2 * PAGE_2M + PAGE_4K;
        let before = mem.live();
        unsafe {
            space
                .map(&mut mem, DIRECT_MAP + phys, phys, len, Access::READ_WRITE)
                .unwrap()
        };

        let size = |p: u64| {
            space
                .translate(&mem, DIRECT_MAP + p)
                .map(|t| (t.phys, t.page_size))
        };
        assert_eq!(size(phys), Some((phys, PAGE_4K)));
        assert_eq!(size(PAGE_2M + 0x1234), Some((PAGE_2M + 0x1234, PAGE_2M)));
        assert_eq!(size(3 * PAGE_2M - 1), Some((3 * PAGE_2M - 1, PAGE_2M)));
        assert_eq!(size(3 * PAGE_2M), Some((3 * PAGE_2M, PAGE_4K)));
        assert_eq!(size(3 * PAGE_2M + PAGE_4K), None);
        // One directory, plus one table for each of the two 4 KiB ends.
        assert_eq!(mem.live() - before, 3);
    }

    #[test]
    fn records_access_rights() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, CORE_BASE, 0x1000, PAGE_4K, Access::READ)
                .unwrap();
            space
                .map(
                    &mut mem,
                    CORE_BASE + 0x1000,
                    0x2000,
                    PAGE_4K,
                    Access::READ_WRITE,
                )
                .unwrap();
            space
                .map(
                    &mut mem,
                    CORE_BASE + 0x2000,
                    0x3000,
                    PAGE_4K,
                    Access::READ_EXECUTE,
                )
                .unwrap();
        }
        let access = |v| space.translate(&mem, v).unwrap().access;
        assert_eq!(access(CORE_BASE), Access::READ);
        assert_eq!(access(CORE_BASE + 0x1000), Access::READ_WRITE);
        assert_eq!(access(CORE_BASE + 0x2000), Access::READ_EXECUTE);
    }

    #[test]
    fn rejects_bad_requests() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        let mut map =
            |virt, phys, len, access| unsafe { space.map(&mut mem, virt, phys, len, access) };
        let rw = Access::READ_WRITE;
        assert_eq!(
            map(CORE_BASE + 1, 0x1000, PAGE_4K, rw),
            Err(MapError::BadRange)
        );
        assert_eq!(map(CORE_BASE, 0x1001, PAGE_4K, rw), Err(MapError::BadRange));
        assert_eq!(map(CORE_BASE, 0x1000, 100, rw), Err(MapError::BadRange));
        assert_eq!(map(CORE_BASE, 0x1000, 0, rw), Err(MapError::BadRange));
        // Not valid addresses on x86-64 (the gap between the two halves).
        assert_eq!(
            map(0x0000_8000_0000_0000, 0x1000, PAGE_4K, rw),
            Err(MapError::BadRange)
        );
        assert_eq!(
            map(0x0000_7fff_ffff_f000, 0x1000, 2 * PAGE_4K, rw),
            Err(MapError::BadRange)
        );
        // Running off the top of the address space.
        assert_eq!(
            map(0xffff_ffff_ffff_f000, 0x1000, 2 * PAGE_4K, rw),
            Err(MapError::BadRange)
        );
        assert_eq!(
            map(
                CORE_BASE,
                0x1000,
                PAGE_4K,
                Access {
                    write: true,
                    execute: true
                }
            ),
            Err(MapError::WriteAndExecute)
        );
        // The very last page is fine.
        assert_eq!(map(0xffff_ffff_ffff_f000, 0x1000, PAGE_4K, rw), Ok(()));
    }

    #[test]
    fn refuses_to_map_over_an_existing_mapping() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, DIRECT_MAP, 0, PAGE_2M, Access::READ_WRITE)
                .unwrap();
            space
                .map(&mut mem, CORE_BASE, 0x1000, PAGE_4K, Access::READ)
                .unwrap();
            // Over a 4 KiB page, inside a 2 MiB page, and a 2 MiB page over
            // 4 KiB pages.
            let r = space.map(&mut mem, CORE_BASE, 0x2000, PAGE_4K, Access::READ);
            assert_eq!(r, Err(MapError::AlreadyMapped));
            let r = space.map(&mut mem, DIRECT_MAP + 0x3000, 0x3000, PAGE_4K, Access::READ);
            assert_eq!(r, Err(MapError::AlreadyMapped));
            let r = space.map(&mut mem, CORE_BASE, PAGE_2M, PAGE_2M, Access::READ);
            assert_eq!(r, Err(MapError::AlreadyMapped));
        }
        assert_eq!(space.translate(&mem, CORE_BASE).unwrap().phys, 0x1000);
    }

    #[test]
    fn unmap_removes_exactly_what_was_asked() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(
                    &mut mem,
                    CORE_BASE,
                    0x10000,
                    3 * PAGE_4K,
                    Access::READ_WRITE,
                )
                .unwrap();
            space.unmap(&mut mem, CORE_BASE + PAGE_4K, PAGE_4K).unwrap();
        }
        assert!(space.translate(&mem, CORE_BASE).is_some());
        assert!(space.translate(&mem, CORE_BASE + PAGE_4K).is_none());
        assert!(space.translate(&mem, CORE_BASE + 2 * PAGE_4K).is_some());
        unsafe {
            assert_eq!(
                space.unmap(&mut mem, CORE_BASE + PAGE_4K, PAGE_4K),
                Err(MapError::NotMapped)
            );
            // The address can be mapped again afterwards.
            space
                .map(&mut mem, CORE_BASE + PAGE_4K, 0x7000, PAGE_4K, Access::READ)
                .unwrap();
        }
        assert_eq!(
            space.translate(&mem, CORE_BASE + PAGE_4K).unwrap().phys,
            0x7000
        );
    }

    #[test]
    fn unmap_will_not_split_a_2m_page() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, DIRECT_MAP, 0, PAGE_2M, Access::READ_WRITE)
                .unwrap();
            let r = space.unmap(&mut mem, DIRECT_MAP, PAGE_4K);
            assert_eq!(r, Err(MapError::SplitsLargePage));
            let r = space.unmap(&mut mem, DIRECT_MAP + PAGE_4K, PAGE_2M);
            assert_eq!(r, Err(MapError::SplitsLargePage));
            space.unmap(&mut mem, DIRECT_MAP, PAGE_2M).unwrap();
        }
        assert!(space.translate(&mem, DIRECT_MAP).is_none());
    }

    #[test]
    fn running_out_of_table_memory_is_an_error_not_a_crash() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        mem.limit = mem.live() + 1;
        let r = unsafe { space.map(&mut mem, CORE_BASE, 0x1000, PAGE_4K, Access::READ) };
        assert_eq!(r, Err(MapError::OutOfMemory));
        mem.limit = 0;
        assert!(AddressSpace::new_core(&mut mem).is_err());
    }

    /// Several address spaces at once: each has its own lower half, and all
    /// see the same core mappings, including ones made after they were
    /// created.
    #[test]
    fn several_address_spaces_share_the_core_half_only() {
        let mut mem = FakeMemory::new();
        let mut core = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            core.map(&mut mem, CORE_BASE, 0x1000, PAGE_4K, Access::READ_EXECUTE)
                .unwrap()
        };

        let mut a = AddressSpace::new_sharing_core(&core, &mut mem).unwrap();
        let mut b = AddressSpace::new_sharing_core(&core, &mut mem).unwrap();
        assert_ne!(a.root(), b.root());
        assert_ne!(a.root(), core.root());

        // The same lower-half address leads somewhere different in each.
        let user = 0x4000_0000;
        unsafe {
            a.map(&mut mem, user, 0xa000, PAGE_4K, Access::READ_WRITE)
                .unwrap();
            b.map(&mut mem, user, 0xb000, PAGE_4K, Access::READ_WRITE)
                .unwrap();
        }
        assert_eq!(a.translate(&mem, user).unwrap().phys, 0xa000);
        assert_eq!(b.translate(&mem, user).unwrap().phys, 0xb000);
        assert_eq!(core.translate(&mem, user), None);

        // A core mapping made *after* the others were created shows up in
        // all of them.
        unsafe {
            core.map(&mut mem, DIRECT_MAP, 0, PAGE_2M, Access::READ_WRITE)
                .unwrap()
        };
        for space in [&core, &a, &b] {
            assert_eq!(space.translate(&mem, CORE_BASE).unwrap().phys, 0x1000);
            assert_eq!(space.translate(&mem, DIRECT_MAP + 0x42).unwrap().phys, 0x42);
        }

        // Only the core's address space may change the core half.
        let r = unsafe { a.map(&mut mem, CORE_BASE + PAGE_4K, 0x2000, PAGE_4K, Access::READ) };
        assert_eq!(r, Err(MapError::BadRange));
        let r = unsafe { a.unmap(&mut mem, CORE_BASE, PAGE_4K) };
        assert_eq!(r, Err(MapError::BadRange));
    }

    #[test]
    fn set_access_changes_rights_and_keeps_the_mapping() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, CORE_BASE, 0x5000, 2 * PAGE_4K, Access::READ_WRITE)
                .unwrap();
            space
                .map(&mut mem, DIRECT_MAP, 0, PAGE_2M, Access::READ_WRITE)
                .unwrap();
            space
                .set_access(&mut mem, CORE_BASE, PAGE_4K, Access::READ_EXECUTE)
                .unwrap();
            space
                .set_access(&mut mem, DIRECT_MAP, PAGE_2M, Access::READ)
                .unwrap();
        }
        let t = space.translate(&mem, CORE_BASE + 4).unwrap();
        assert_eq!((t.phys, t.access), (0x5004, Access::READ_EXECUTE));
        let t = space.translate(&mem, CORE_BASE + PAGE_4K).unwrap();
        assert_eq!((t.phys, t.access), (0x6000, Access::READ_WRITE));
        let t = space.translate(&mem, DIRECT_MAP + 0x1234).unwrap();
        assert_eq!(
            (t.phys, t.access, t.page_size),
            (0x1234, Access::READ, PAGE_2M)
        );

        let mut set = |virt, len, access| unsafe { space.set_access(&mut mem, virt, len, access) };
        assert_eq!(
            set(CORE_BASE + 2 * PAGE_4K, PAGE_4K, Access::READ),
            Err(MapError::NotMapped)
        );
        assert_eq!(
            set(DIRECT_MAP, PAGE_4K, Access::READ),
            Err(MapError::SplitsLargePage)
        );
        let both = Access {
            write: true,
            execute: true,
        };
        assert_eq!(
            set(CORE_BASE, PAGE_4K, both),
            Err(MapError::WriteAndExecute)
        );
    }

    #[test]
    fn unmap_sparse_removes_scattered_pages_from_a_huge_range() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        let base = 0xffff_e000_0000_0000_u64;
        let gib = 1u64 << 30;
        unsafe {
            space
                .map(&mut mem, base, 0x10_0000, 3 * PAGE_4K, Access::READ_WRITE)
                .unwrap();
            space
                .map(
                    &mut mem,
                    base + 5 * gib,
                    0x40_0000,
                    PAGE_2M,
                    Access::READ_WRITE,
                )
                .unwrap();
            space
                .map(&mut mem, base + 600 * gib, 0x90_0000, PAGE_4K, Access::READ)
                .unwrap();
            // Just outside the range on either side: must survive.
            space
                .map(&mut mem, base - PAGE_4K, 0x1000, PAGE_4K, Access::READ)
                .unwrap();
            space
                .map(&mut mem, base + 700 * gib, 0x2000, PAGE_4K, Access::READ)
                .unwrap();
        }
        let mut removed = std::vec::Vec::new();
        unsafe {
            space
                .unmap_sparse(&mut mem, base, 700 * gib, |v, p, size| {
                    removed.push((v - base, p, size))
                })
                .unwrap();
        }
        assert_eq!(
            removed,
            [
                (0, 0x10_0000, PAGE_4K),
                (PAGE_4K, 0x10_1000, PAGE_4K),
                (2 * PAGE_4K, 0x10_2000, PAGE_4K),
                (5 * gib, 0x40_0000, PAGE_2M),
                (600 * gib, 0x90_0000, PAGE_4K),
            ]
        );
        assert!(space.translate(&mem, base).is_none());
        assert!(space.translate(&mem, base + 5 * gib).is_none());
        assert!(space.translate(&mem, base - PAGE_4K).is_some());
        assert!(space.translate(&mem, base + 700 * gib).is_some());

        // An empty range is fine, and so is one ending at the very top.
        unsafe {
            space
                .unmap_sparse(&mut mem, base, 700 * gib, |_, _, _| panic!("nothing left"))
                .unwrap();
            let top = 0xffff_ffff_ffff_f000_u64;
            space
                .map(&mut mem, top, 0x3000, PAGE_4K, Access::READ)
                .unwrap();
            let mut count = 0;
            space
                .unmap_sparse(&mut mem, top - gib, gib + PAGE_4K, |_, _, _| count += 1)
                .unwrap();
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn unmap_sparse_will_not_split_a_2m_page() {
        let mut mem = FakeMemory::new();
        let mut space = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            space
                .map(&mut mem, DIRECT_MAP, 0, PAGE_2M, Access::READ_WRITE)
                .unwrap();
            let r = space.unmap_sparse(&mut mem, DIRECT_MAP, PAGE_4K, |_, _, _| {});
            assert_eq!(r, Err(MapError::SplitsLargePage));
            let r = space.unmap_sparse(&mut mem, DIRECT_MAP + PAGE_4K, PAGE_2M, |_, _, _| {});
            assert_eq!(r, Err(MapError::SplitsLargePage));
        }
        assert!(space.translate(&mem, DIRECT_MAP).is_some());
    }

    #[test]
    fn destroying_an_address_space_frees_only_its_own_tables() {
        let mut mem = FakeMemory::new();
        let mut core = AddressSpace::new_core(&mut mem).unwrap();
        unsafe {
            core.map(&mut mem, CORE_BASE, 0x1000, PAGE_4K, Access::READ)
                .unwrap()
        };
        let core_tables = mem.live();

        let mut other = AddressSpace::new_sharing_core(&core, &mut mem).unwrap();
        unsafe {
            other
                .map(&mut mem, 0x1000, 0x8000, PAGE_4K, Access::READ_WRITE)
                .unwrap();
            other
                .map(
                    &mut mem,
                    0x40_0000_0000,
                    PAGE_2M,
                    PAGE_2M,
                    Access::READ_WRITE,
                )
                .unwrap();
        }
        assert!(mem.live() > core_tables + 1);
        unsafe { other.destroy(&mut mem) };
        assert_eq!(mem.live(), core_tables);
        assert_eq!(core.translate(&mem, CORE_BASE).unwrap().phys, 0x1000);

        unsafe { core.destroy(&mut mem) };
        assert_eq!(mem.live(), 0);
    }
}
