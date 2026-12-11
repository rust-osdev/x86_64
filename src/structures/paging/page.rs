//! Abstractions for default-sized and huge virtual memory pages.

#[cfg(feature = "virt_addr_57")]
use crate::addr::VirtAddr57;
#[cfg(any(
    feature = "virt_addr_57",
    all(feature = "virt_addr_rt", target_arch = "x86_64")
))]
use crate::addr::VirtAddrNotValid;
use crate::addr::{
    FixedValidity, SavedBits, VirtAddr48, VirtAddrGeneric, VirtAddrValidity, canonicalize_with_bits,
};
#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
use crate::addr::{RuntimeValidity, VirtAddrRT};
use crate::sealed::Sealed;
use crate::structures::paging::PageTableIndex;
use crate::structures::paging::page_table::PageTableLevel;
use core::convert::TryFrom;
#[cfg(feature = "step_trait")]
use core::iter::Step;
use core::marker::PhantomData;
use core::ops::{Add, AddAssign, Sub, SubAssign};
use core::{fmt, mem};

/// Trait for abstracting over the three possible page sizes on x86_64, 4KiB, 2MiB, 1GiB.
pub trait PageSize: Copy + Eq + PartialOrd + Ord + Sealed {
    /// The page size in bytes.
    const SIZE: u64;

    /// A string representation of the page size for debug output.
    const DEBUG_STR: &'static str;
}

/// This trait is implemented for 4KiB and 2MiB pages, but not for 1GiB pages.
pub trait NotGiantPageSize: PageSize {}

/// A standard 4KiB page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Size4KiB {}

/// A “huge” 2MiB page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Size2MiB {}

/// A “giant” 1GiB page.
///
/// (Only available on newer x86_64 CPUs.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Size1GiB {}

impl PageSize for Size4KiB {
    const SIZE: u64 = 4096;
    const DEBUG_STR: &'static str = "4KiB";
}

impl NotGiantPageSize for Size4KiB {}

impl Sealed for super::Size4KiB {}

impl PageSize for Size2MiB {
    const SIZE: u64 = Size4KiB::SIZE * 512;
    const DEBUG_STR: &'static str = "2MiB";
}

impl NotGiantPageSize for Size2MiB {}

impl Sealed for super::Size2MiB {}

impl PageSize for Size1GiB {
    const SIZE: u64 = Size2MiB::SIZE * 512;
    const DEBUG_STR: &'static str = "1GiB";
}

impl Sealed for super::Size1GiB {}

/// A virtual memory page.
///
/// # Representation
///
/// This struct has the same representation as a [`u64`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Page<S: PageSize = Size4KiB, V: VirtAddrValidity = FixedValidity<48>> {
    start_address: VirtAddrGeneric<V>,
    size: PhantomData<S>,
}

impl<S: PageSize, V: VirtAddrValidity> Page<S, V> {
    /// The page size in bytes.
    pub const SIZE: u64 = S::SIZE;

    /// Returns the page that starts at the given virtual address.
    ///
    /// Returns an error if the address is not correctly aligned (i.e. is not a valid page start).
    #[inline]
    pub const fn from_start_address(
        address: VirtAddrGeneric<V>,
    ) -> Result<Self, AddressNotAligned> {
        if !address.is_aligned_u64(S::SIZE) {
            return Err(AddressNotAligned);
        }
        Ok(Page {
            start_address: address,
            size: PhantomData,
        })
    }

    /// Returns the page that starts at the given virtual address.
    ///
    /// ## Safety
    ///
    /// The address must be correctly aligned.
    #[inline]
    pub const unsafe fn from_start_address_unchecked(start_address: VirtAddrGeneric<V>) -> Self {
        Page {
            start_address,
            size: PhantomData,
        }
    }

    /// Returns the page that contains the given virtual address.
    #[inline]
    pub const fn containing_address(address: VirtAddrGeneric<V>) -> Self {
        Page {
            // SAFETY: S::SIZE is always less than the half of the address space.
            start_address: unsafe { address.align_down_u64(S::SIZE) },
            size: PhantomData,
        }
    }

    /// Returns the start address of the page.
    #[inline]
    pub const fn start_address(self) -> VirtAddrGeneric<V> {
        self.start_address
    }

    /// Returns the size the page (4KB, 2MB or 1GB).
    #[inline]
    pub const fn size(self) -> u64 {
        S::SIZE
    }

    /// Returns the level 5 page table index of this page.
    #[inline]
    pub const fn p5_index(self) -> PageTableIndex {
        self.start_address().page_table_index(PageTableLevel::Five)
    }

    /// Returns the level 4 page table index of this page.
    #[inline]
    pub const fn p4_index(self) -> PageTableIndex {
        self.start_address().p4_index()
    }

    /// Returns the level 3 page table index of this page.
    #[inline]
    pub const fn p3_index(self) -> PageTableIndex {
        self.start_address().p3_index()
    }

    /// Returns the table index of this page at the specified level.
    #[inline]
    pub const fn page_table_index(self, level: PageTableLevel) -> PageTableIndex {
        self.start_address().page_table_index(level)
    }

    /// Returns a range of pages, exclusive `end`.
    #[inline]
    pub const fn range(start: Self, end: Self) -> PageRange<S, V> {
        PageRange { start, end }
    }

    /// Returns a range of pages, inclusive `end`.
    #[inline]
    pub const fn range_inclusive(start: Self, end: Self) -> PageRangeInclusive<S, V> {
        PageRangeInclusive { start, end }
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[inline]
    fn steps_between_with_bits_u64(start: &Self, end: &Self, bits: V::SavedBits) -> Option<u64> {
        VirtAddrGeneric::<V>::steps_between_with_bits(
            &start.start_address,
            &end.start_address,
            bits,
        )
        .map(|steps| steps / S::SIZE)
    }

    #[inline]
    fn steps_between_with_bits(
        start: &Self,
        end: &Self,
        bits: V::SavedBits,
    ) -> (usize, Option<usize>) {
        if let Some(steps) = Self::steps_between_with_bits_u64(start, end, bits) {
            let steps = usize::try_from(steps).ok();
            (steps.unwrap_or(usize::MAX), steps)
        } else {
            (0, None)
        }
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[cfg(any(
        feature = "step_trait",
        all(feature = "instructions", target_arch = "x86_64")
    ))]
    pub(crate) fn steps_between_impl(start: &Self, end: &Self) -> (usize, Option<usize>) {
        Self::steps_between_with_bits(start, end, V::SavedBits::save())
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[cfg(any(
        feature = "step_trait",
        all(feature = "instructions", target_arch = "x86_64")
    ))]
    pub(crate) fn forward_checked_impl(start: Self, count: usize) -> Option<Self> {
        Self::forward_checked_with_bits(start, count, V::SavedBits::save())
    }

    #[inline]
    fn forward_checked_with_bits(start: Self, count: usize, bits: V::SavedBits) -> Option<Self> {
        let offset = u64::try_from(count).ok()?.checked_mul(S::SIZE)?;
        let start_address =
            VirtAddrGeneric::<V>::forward_checked_with_bits(start.start_address, offset, bits)?;
        Some(Self {
            start_address,
            size: PhantomData,
        })
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[inline]
    fn forward_overflowing_with_bits(
        start: Self,
        count: usize,
        bits: V::SavedBits,
    ) -> (Self, bool) {
        match Self::forward_checked_with_bits(start, count, bits) {
            Some(next) => (next, false),
            None => (start, true),
        }
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[inline]
    fn backward_checked_with_bits(start: Self, count: usize, bits: V::SavedBits) -> Option<Self> {
        let offset = u64::try_from(count).ok()?.checked_mul(S::SIZE)?;
        let start_address =
            VirtAddrGeneric::<V>::backward_checked_with_bits(start.start_address, offset, bits)?;
        Some(Self {
            start_address,
            size: PhantomData,
        })
    }

    // FIXME: Move this into the `Step` impl, once `Step` is stabilized.
    #[inline]
    fn backward_overflowing_with_bits(
        start: Self,
        count: usize,
        bits: V::SavedBits,
    ) -> (Self, bool) {
        match Self::backward_checked_with_bits(start, count, bits) {
            Some(next) => (next, false),
            None => (start, true),
        }
    }

    #[inline]
    fn validate_ends_and_save_bits(start: Self, end: Self, is_empty: bool) -> V::SavedBits {
        if is_empty {
            return V::SavedBits::default();
        }

        let saved = V::SavedBits::save();
        let bits = saved.bits();
        let start = start.start_address.as_u64();
        let end = end.start_address.as_u64();
        assert!(
            canonicalize_with_bits(start, bits) == start
                && canonicalize_with_bits(end, bits) == end,
            "page range endpoints must be canonical at the saved virtual address width"
        );
        saved
    }
}

impl<S: PageSize, const BITS: usize> Page<S, FixedValidity<BITS>>
where
    FixedValidity<BITS>: VirtAddrValidity,
{
    /// Add an offset to a page.
    ///
    /// This function returns `None` on overflow or if the result does not have a
    /// valid virtual address. Unlike page range iteration, this applies the
    /// offset without skipping the address space gap.
    #[inline]
    pub const fn checked_add(self, rhs: u64) -> Option<Self> {
        let Some(offset) = rhs.checked_mul(S::SIZE) else {
            return None;
        };

        let Some(addr) = self.start_address().checked_add(offset) else {
            return None;
        };

        Some(Self::containing_address(addr))
    }

    /// Subtract an offset from a page.
    ///
    /// This function returns `None` on overflow or if the result does not have a
    /// valid virtual address. Unlike page range iteration, this applies the
    /// offset without skipping the address space gap.
    #[inline]
    pub const fn checked_sub(self, rhs: u64) -> Option<Self> {
        let Some(offset) = rhs.checked_mul(S::SIZE) else {
            return None;
        };

        let Some(addr) = self.start_address().checked_sub(offset) else {
            return None;
        };

        Some(Self::containing_address(addr))
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl<S: PageSize> Page<S, RuntimeValidity> {
    /// Add an offset to a page using the cached active address width.
    ///
    /// Returns `None` on overflow or if the resulting address is not canonical.
    /// This applies the offset without skipping the address space gap. If the
    /// cache is uninitialized, this reads CR4 and must execute in Ring 0.
    #[inline]
    pub fn checked_add(self, rhs: u64) -> Option<Self> {
        let offset = rhs.checked_mul(S::SIZE)?;
        let addr = self.start_address().checked_add(offset)?;
        Some(Self::containing_address(addr))
    }

    /// Subtract an offset from a page using the cached active address width.
    ///
    /// Returns `None` on underflow, offset overflow, or if the resulting address
    /// is not canonical. This applies the offset without skipping the address
    /// space gap. If the cache is uninitialized, this reads CR4 and must execute
    /// in Ring 0.
    #[inline]
    pub fn checked_sub(self, rhs: u64) -> Option<Self> {
        let offset = rhs.checked_mul(S::SIZE)?;
        let addr = self.start_address().checked_sub(offset)?;
        Some(Self::containing_address(addr))
    }
}

impl<S: NotGiantPageSize, V: VirtAddrValidity> Page<S, V> {
    /// Returns the level 2 page table index of this page.
    #[inline]
    pub const fn p2_index(self) -> PageTableIndex {
        self.start_address().p2_index()
    }
}

impl Page<Size1GiB, FixedValidity<48>> {
    /// Returns the 1GiB memory page with the specified page table indices.
    #[inline]
    pub const fn from_page_table_indices_1gib(
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
    ) -> Self {
        let mut addr = 0;
        addr |= p4_index.into_u64() << 39;
        addr |= p3_index.into_u64() << 30;
        Page::containing_address(VirtAddr48::new_truncate(addr))
    }
}

#[cfg(feature = "virt_addr_57")]
impl Page<Size1GiB, FixedValidity<57>> {
    /// Returns a 1GiB page from all five-level indices.
    #[inline]
    pub const fn from_page_table_indices_1gib(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
    ) -> Self {
        let addr =
            (p5_index.into_u64() << 48) | (p4_index.into_u64() << 39) | (p3_index.into_u64() << 30);
        Page::containing_address(VirtAddr57::new(canonicalize_with_bits(addr, 57)))
    }
}

impl Page<Size2MiB, FixedValidity<48>> {
    /// Returns the 2MiB memory page with the specified page table indices.
    #[inline]
    pub const fn from_page_table_indices_2mib(
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
    ) -> Self {
        let mut addr = 0;
        addr |= p4_index.into_u64() << 39;
        addr |= p3_index.into_u64() << 30;
        addr |= p2_index.into_u64() << 21;
        Page::containing_address(VirtAddr48::new_truncate(addr))
    }
}

#[cfg(feature = "virt_addr_57")]
impl Page<Size2MiB, FixedValidity<57>> {
    /// Returns a 2MiB page from all five-level indices.
    #[inline]
    pub const fn from_page_table_indices_2mib(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
    ) -> Self {
        let addr = (p5_index.into_u64() << 48)
            | (p4_index.into_u64() << 39)
            | (p3_index.into_u64() << 30)
            | (p2_index.into_u64() << 21);
        Page::containing_address(VirtAddr57::new(canonicalize_with_bits(addr, 57)))
    }
}

impl Page<Size4KiB, FixedValidity<48>> {
    /// Returns the 4KiB memory page with the specified page table indices.
    #[inline]
    pub const fn from_page_table_indices(
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
        p1_index: PageTableIndex,
    ) -> Self {
        let mut addr = 0;
        addr |= p4_index.into_u64() << 39;
        addr |= p3_index.into_u64() << 30;
        addr |= p2_index.into_u64() << 21;
        addr |= p1_index.into_u64() << 12;
        Page::containing_address(VirtAddr48::new_truncate(addr))
    }
}

#[cfg(feature = "virt_addr_57")]
impl Page<Size4KiB, FixedValidity<57>> {
    /// Returns a 4KiB page from all five-level indices.
    #[inline]
    pub const fn from_page_table_indices(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
        p1_index: PageTableIndex,
    ) -> Self {
        let addr = (p5_index.into_u64() << 48)
            | (p4_index.into_u64() << 39)
            | (p3_index.into_u64() << 30)
            | (p2_index.into_u64() << 21)
            | (p1_index.into_u64() << 12);
        Page::containing_address(VirtAddr57::new(canonicalize_with_bits(addr, 57)))
    }
}

impl<V: VirtAddrValidity> Page<Size4KiB, V> {
    /// Returns the level 1 page table index of this page.
    #[inline]
    pub const fn p1_index(self) -> PageTableIndex {
        self.start_address.p1_index()
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl Page<Size1GiB, RuntimeValidity> {
    /// Tries to create a 1GiB page from all five-level indices.
    ///
    /// Returns an error if the indices do not describe an address that is canonical in the
    /// cached active mode.
    #[inline]
    pub fn from_page_table_indices_1gib(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
    ) -> Result<Self, VirtAddrNotValid> {
        let addr =
            (p5_index.into_u64() << 48) | (p4_index.into_u64() << 39) | (p3_index.into_u64() << 30);
        VirtAddrRT::try_new(canonicalize_with_bits(addr, 57)).map(Page::containing_address)
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl Page<Size2MiB, RuntimeValidity> {
    /// Tries to create a 2MiB page from all five-level indices.
    ///
    /// Returns an error if the indices do not describe an address that is canonical in the
    /// cached active mode.
    #[inline]
    pub fn from_page_table_indices_2mib(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
    ) -> Result<Self, VirtAddrNotValid> {
        let addr = (p5_index.into_u64() << 48)
            | (p4_index.into_u64() << 39)
            | (p3_index.into_u64() << 30)
            | (p2_index.into_u64() << 21);
        VirtAddrRT::try_new(canonicalize_with_bits(addr, 57)).map(Page::containing_address)
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl Page<Size4KiB, RuntimeValidity> {
    /// Tries to create a 4KiB page from all five-level indices.
    ///
    /// Returns an error if the indices do not describe an address that is canonical in the
    /// cached active mode.
    #[inline]
    pub fn from_page_table_indices(
        p5_index: PageTableIndex,
        p4_index: PageTableIndex,
        p3_index: PageTableIndex,
        p2_index: PageTableIndex,
        p1_index: PageTableIndex,
    ) -> Result<Self, VirtAddrNotValid> {
        let addr = (p5_index.into_u64() << 48)
            | (p4_index.into_u64() << 39)
            | (p3_index.into_u64() << 30)
            | (p2_index.into_u64() << 21)
            | (p1_index.into_u64() << 12);
        VirtAddrRT::try_new(canonicalize_with_bits(addr, 57)).map(Page::containing_address)
    }
}

#[cfg(feature = "virt_addr_57")]
impl<S: PageSize> From<Page<S, FixedValidity<48>>> for Page<S, FixedValidity<57>> {
    #[inline]
    fn from(page: Page<S, FixedValidity<48>>) -> Self {
        Page {
            start_address: page.start_address.into(),
            size: PhantomData,
        }
    }
}

#[cfg(feature = "virt_addr_57")]
impl<S: PageSize> TryFrom<Page<S, FixedValidity<57>>> for Page<S, FixedValidity<48>> {
    type Error = VirtAddrNotValid;

    #[inline]
    fn try_from(page: Page<S, FixedValidity<57>>) -> Result<Self, Self::Error> {
        VirtAddr48::try_from(page.start_address).map(|start_address| Page {
            start_address,
            size: PhantomData,
        })
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl<S: PageSize> From<Page<S, FixedValidity<48>>> for Page<S, RuntimeValidity> {
    #[inline]
    fn from(page: Page<S, FixedValidity<48>>) -> Self {
        Page {
            start_address: page.start_address.into(),
            size: PhantomData,
        }
    }
}

#[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
impl<S: PageSize> TryFrom<Page<S, RuntimeValidity>> for Page<S, FixedValidity<48>> {
    type Error = VirtAddrNotValid;

    #[inline]
    fn try_from(page: Page<S, RuntimeValidity>) -> Result<Self, Self::Error> {
        VirtAddr48::try_from(page.start_address).map(|start_address| Page {
            start_address,
            size: PhantomData,
        })
    }
}

#[cfg(all(
    feature = "virt_addr_57",
    feature = "virt_addr_rt",
    target_arch = "x86_64"
))]
impl<S: PageSize> From<Page<S, RuntimeValidity>> for Page<S, FixedValidity<57>> {
    #[inline]
    fn from(page: Page<S, RuntimeValidity>) -> Self {
        Page {
            start_address: page.start_address.into(),
            size: PhantomData,
        }
    }
}

#[cfg(all(
    feature = "virt_addr_57",
    feature = "virt_addr_rt",
    target_arch = "x86_64"
))]
impl<S: PageSize> TryFrom<Page<S, FixedValidity<57>>> for Page<S, RuntimeValidity> {
    type Error = VirtAddrNotValid;

    #[inline]
    fn try_from(page: Page<S, FixedValidity<57>>) -> Result<Self, Self::Error> {
        VirtAddrRT::try_from(page.start_address).map(|start_address| Page {
            start_address,
            size: PhantomData,
        })
    }
}

impl<S: PageSize, V: VirtAddrValidity> fmt::Debug for Page<S, V> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_fmt(format_args!(
            "Page[{}]({:#x})",
            S::DEBUG_STR,
            self.start_address().as_u64()
        ))
    }
}

impl<S: PageSize, V: VirtAddrValidity> Add<u64> for Page<S, V> {
    type Output = Self;
    #[inline]
    #[track_caller]
    fn add(self, rhs: u64) -> Self::Output {
        let offset = rhs
            .checked_mul(S::SIZE)
            .expect("attempt to add with overflow");
        Self::containing_address(self.start_address() + offset)
    }
}

impl<S: PageSize, V: VirtAddrValidity> AddAssign<u64> for Page<S, V> {
    #[inline]
    #[track_caller]
    fn add_assign(&mut self, rhs: u64) {
        *self = *self + rhs;
    }
}

impl<S: PageSize, V: VirtAddrValidity> Sub<u64> for Page<S, V> {
    type Output = Self;
    #[inline]
    #[track_caller]
    fn sub(self, rhs: u64) -> Self::Output {
        let offset = rhs
            .checked_mul(S::SIZE)
            .expect("attempt to subtract with overflow");
        Self::containing_address(self.start_address() - offset)
    }
}

impl<S: PageSize, V: VirtAddrValidity> SubAssign<u64> for Page<S, V> {
    #[inline]
    #[track_caller]
    fn sub_assign(&mut self, rhs: u64) {
        *self = *self - rhs;
    }
}

impl<S: PageSize, V: VirtAddrValidity> Sub<Self> for Page<S, V> {
    type Output = u64;
    #[inline]
    #[track_caller]
    fn sub(self, rhs: Self) -> Self::Output {
        (self.start_address - rhs.start_address) / S::SIZE
    }
}

#[cfg(feature = "step_trait")]
impl<S: PageSize, V: VirtAddrValidity> Step for Page<S, V> {
    fn steps_between(start: &Self, end: &Self) -> (usize, Option<usize>) {
        Self::steps_between_impl(start, end)
    }

    fn forward_checked(start: Self, count: usize) -> Option<Self> {
        Self::forward_checked_impl(start, count)
    }

    fn backward_checked(start: Self, count: usize) -> Option<Self> {
        Self::backward_checked_with_bits(start, count, V::SavedBits::save())
    }

    fn forward_overflowing(start: Self, count: usize) -> (Self, bool) {
        Self::forward_overflowing_with_bits(start, count, V::SavedBits::save())
    }

    fn backward_overflowing(start: Self, count: usize) -> (Self, bool) {
        Self::backward_overflowing_with_bits(start, count, V::SavedBits::save())
    }
}

/// A range of pages with exclusive upper bound.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageRange<S: PageSize = Size4KiB, V: VirtAddrValidity = FixedValidity<48>> {
    /// The start of the range, inclusive.
    pub start: Page<S, V>,
    /// The end of the range, exclusive.
    pub end: Page<S, V>,
}

impl<S: PageSize, V: VirtAddrValidity> PageRange<S, V> {
    /// Returns whether this range contains no pages.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Returns the number of pages in the range.
    /// With runtime validity, this uses the current address width at the time of the call.
    /// An empty range does not access the cache. If the cache needs initialization, this must
    /// run in Ring 0.
    #[inline]
    pub fn len(&self) -> u64 {
        if self.is_empty() {
            return 0;
        }
        Page::steps_between_with_bits_u64(&self.start, &self.end, V::SavedBits::save())
            .unwrap_or_default()
    }

    /// Returns the size in bytes of all pages within the range.
    ///
    /// The runtime address-width cache and Ring 0 requirements of [`Self::len`] apply.
    #[inline]
    pub fn size(&self) -> u64 {
        S::SIZE * self.len()
    }
}

impl<S: PageSize, V: VirtAddrValidity> IntoIterator for PageRange<S, V> {
    type Item = Page<S, V>;

    type IntoIter = PageRangeIter<S, V>;

    /// Creates an iterator using the address width at the time of this call.
    /// With runtime validity, a nonempty range initializes the cache if needed (requiring Ring 0).
    ///
    /// # Panics
    ///
    /// Panics if either endpoint of a nonempty range is not canonical at that width.
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        PageRangeIter {
            start: self.start,
            end: self.end,
            bits: Page::validate_ends_and_save_bits(self.start, self.end, self.is_empty()),
        }
    }
}

/// By-value [`PageRange`] iterator.
///
/// Iteration uses the address width saved at creation. With runtime validity, a returned
/// page may not be canonical in a later active address-space mode.
#[derive(Clone, Debug)]
pub struct PageRangeIter<S: PageSize = Size4KiB, V: VirtAddrValidity = FixedValidity<48>> {
    start: Page<S, V>,
    end: Page<S, V>,
    bits: V::SavedBits,
}

impl<S: PageSize, V: VirtAddrValidity> Iterator for PageRangeIter<S, V> {
    type Item = Page<S, V>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.start < self.end {
            let n = Page::forward_checked_with_bits(self.start, 1, self.bits)
                .expect("`Step` invariants not upheld");
            Some(mem::replace(&mut self.start, n))
        } else {
            None
        }
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if self.start < self.end
            && let Some(plus_n) = Page::forward_checked_with_bits(self.start, n, self.bits)
            && plus_n < self.end
        {
            self.start = Page::forward_checked_with_bits(plus_n, 1, self.bits)
                .expect("`Step` invariants not upheld");
            return Some(plus_n);
        }

        self.start = self.end;
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.start < self.end {
            Page::steps_between_with_bits(&self.start, &self.end, self.bits)
        } else {
            (0, Some(0))
        }
    }
}

impl<S: PageSize, V: VirtAddrValidity> DoubleEndedIterator for PageRangeIter<S, V> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.start < self.end {
            self.end = Page::backward_checked_with_bits(self.end, 1, self.bits)
                .expect("`Step` invariants not upheld");
            Some(self.end)
        } else {
            None
        }
    }

    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if self.start < self.end
            && let Some(minus_n) = Page::backward_checked_with_bits(self.end, n, self.bits)
            && minus_n > self.start
        {
            self.end = Page::backward_checked_with_bits(minus_n, 1, self.bits)
                .expect("`Step` invariants not upheld");
            return Some(self.end);
        }

        self.end = self.start;
        None
    }
}

impl<V: VirtAddrValidity> PageRange<Size2MiB, V> {
    /// Converts the range of 2MiB pages to a range of 4KiB pages.
    #[inline]
    pub fn as_4kib_page_range(self) -> PageRange<Size4KiB, V> {
        PageRange {
            start: Page::containing_address(self.start.start_address()),
            end: Page::containing_address(self.end.start_address()),
        }
    }
}

impl<S: PageSize, V: VirtAddrValidity> fmt::Debug for PageRange<S, V> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("PageRange")
            .field("start", &self.start)
            .field("end", &self.end)
            .finish()
    }
}

/// A range of pages with inclusive upper bound.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageRangeInclusive<S: PageSize = Size4KiB, V: VirtAddrValidity = FixedValidity<48>> {
    /// The start of the range, inclusive.
    pub start: Page<S, V>,
    /// The end of the range, inclusive.
    pub end: Page<S, V>,
}

impl<S: PageSize, V: VirtAddrValidity> PageRangeInclusive<S, V> {
    /// Returns whether this range contains no pages.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.start > self.end
    }

    /// Returns the number of pages in the range.
    ///
    /// With runtime validity, this uses the current address width at the time of the call.
    /// An empty range does not access the cache. If the cache needs initialization, this must
    /// run in Ring 0.
    #[inline]
    pub fn len(&self) -> u64 {
        if !self.is_empty() {
            Page::steps_between_with_bits_u64(&self.start, &self.end, V::SavedBits::save())
                .map_or_default(|count| count + 1)
        } else {
            0
        }
    }

    /// Returns the size in bytes of all pages within the range.
    ///
    /// The runtime address-width cache and Ring 0 requirements of [`Self::len`] apply.
    #[inline]
    pub fn size(&self) -> u64 {
        S::SIZE * self.len()
    }
}

impl<S: PageSize, V: VirtAddrValidity> IntoIterator for PageRangeInclusive<S, V> {
    type Item = Page<S, V>;

    type IntoIter = PageRangeInclusiveIter<S, V>;

    /// Creates an iterator using the address width at the time of this call.
    /// With runtime validity, a nonempty range initializes the cache if needed (requiring Ring 0).
    ///
    /// # Panics
    ///
    /// Panics if either endpoint of a nonempty range is not canonical at that width.
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        PageRangeInclusiveIter {
            start: self.start,
            end: self.end,
            exhausted: false,
            bits: Page::validate_ends_and_save_bits(self.start, self.end, self.is_empty()),
        }
    }
}

impl<S: PageSize, V: VirtAddrValidity> fmt::Debug for PageRangeInclusive<S, V> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("PageRangeInclusive")
            .field("start", &self.start)
            .field("end", &self.end)
            .finish()
    }
}

/// By-value [`PageRangeInclusive`] iterator.
///
/// Iteration uses the address width saved at creation. With runtime validity, a returned
/// page may not be canonical in a later active address-space mode.
#[derive(Clone, Debug)]
pub struct PageRangeInclusiveIter<S: PageSize = Size4KiB, V: VirtAddrValidity = FixedValidity<48>> {
    start: Page<S, V>,
    end: Page<S, V>,
    exhausted: bool,
    bits: V::SavedBits,
}

impl<S: PageSize, V: VirtAddrValidity> PageRangeInclusiveIter<S, V> {
    fn is_empty(&self) -> bool {
        self.exhausted || !(self.start <= self.end)
    }
}

impl<S: PageSize, V: VirtAddrValidity> Iterator for PageRangeInclusiveIter<S, V> {
    type Item = Page<S, V>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }

        let (n, o) = Page::forward_overflowing_with_bits(self.start, 1, self.bits);

        self.exhausted = o;
        Some(mem::replace(&mut self.start, n))
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }

        let (plus_n, on) = Page::forward_overflowing_with_bits(self.start, n, self.bits);
        let (plus_1, o1) = Page::forward_overflowing_with_bits(plus_n, 1, self.bits);

        self.start = plus_1;
        self.exhausted = on | o1;

        if !on && plus_n <= self.end {
            Some(plus_n)
        } else {
            None
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.is_empty() {
            return (0, Some(0));
        }

        let hint = Page::steps_between_with_bits(&self.start, &self.end, self.bits);
        (
            hint.0.saturating_add(1),
            hint.1.and_then(|steps| steps.checked_add(1)),
        )
    }
}

impl<S: PageSize, V: VirtAddrValidity> DoubleEndedIterator for PageRangeInclusiveIter<S, V> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }

        let (n, o) = Page::backward_overflowing_with_bits(self.end, 1, self.bits);

        self.exhausted = o;
        Some(mem::replace(&mut self.end, n))
    }

    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }

        let (minus_n, on) = Page::backward_overflowing_with_bits(self.end, n, self.bits);
        let (minus_1, o1) = Page::backward_overflowing_with_bits(minus_n, 1, self.bits);

        self.end = minus_1;
        self.exhausted = on | o1;

        if !on && minus_n >= self.start {
            Some(minus_n)
        } else {
            None
        }
    }
}

#[cfg(kani)]
impl<S: PageSize> kani::Arbitrary for Page<S> {
    fn any() -> Self {
        Self::containing_address(kani::any())
    }
}

/// The given address was not sufficiently aligned.
#[derive(Debug)]
pub struct AddressNotAligned;

impl fmt::Display for AddressNotAligned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the given address was not sufficiently aligned")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addr::VirtAddr;

    #[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
    #[test]
    fn runtime_page_iterators_keep_their_saved_width() {
        use crate::addr::runtime_tests::{with_address_mode, without_address_width_reads};

        for (bits, other_bits, addresses) in [
            (
                48,
                57,
                [
                    0x7fff_ffff_e000,
                    0x7fff_ffff_f000,
                    0xffff_8000_0000_0000,
                    0xffff_8000_0000_1000,
                ],
            ),
            (
                57,
                48,
                [
                    0x00ff_ffff_ffff_e000,
                    0x00ff_ffff_ffff_f000,
                    0xff00_0000_0000_0000,
                    0xff00_0000_0000_1000,
                ],
            ),
        ] {
            with_address_mode(bits, || {
                let [before, lower, upper, after] = addresses.map(|addr| {
                    Page::<Size4KiB, RuntimeValidity>::containing_address(VirtAddrRT::new(addr))
                });
                let exclusive = Page::range(before, after).into_iter();
                let inclusive = Page::range_inclusive(before, after).into_iter();

                with_address_mode(other_bits, || {
                    assert_eq!(exclusive.size_hint(), (3, Some(3)));
                    assert!(exclusive.clone().eq([before, lower, upper]));
                    assert_eq!(exclusive.clone().nth(2), Some(upper));
                    assert_eq!(exclusive.rev().nth(2), Some(before));
                    assert_eq!(inclusive.size_hint(), (4, Some(4)));
                    assert!(inclusive.clone().rev().eq([after, upper, lower, before]));
                    assert_eq!(inclusive.clone().nth(2), Some(upper));
                    assert_eq!(inclusive.clone().nth_back(2), Some(lower));
                });

                without_address_width_reads(|| {
                    assert!(Page::range(upper, upper).into_iter().next().is_none());
                    assert!(
                        Page::range_inclusive(after, before)
                            .into_iter()
                            .next_back()
                            .is_none()
                    );
                    assert_eq!(inclusive.size_hint(), (4, Some(4)));
                    assert!(inclusive.eq([before, lower, upper, after]));
                });
            });
        }
    }

    #[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
    #[test]
    fn runtime_page_iterators_reject_noncanonical_endpoints_at_creation() {
        use crate::addr::runtime_tests::with_address_mode;

        with_address_mode(57, || {
            let stale = Page::<Size4KiB, RuntimeValidity>::containing_address(VirtAddrRT::new(
                0x0001_0000_0000_1000,
            ));
            let zero = Page::containing_address(VirtAddrRT::zero());
            let upper = Page::containing_address(VirtAddrRT::new(0xffff_8000_0000_0000));

            with_address_mode(48, || {
                assert!(
                    std::panic::catch_unwind(|| Page::range(stale, upper).into_iter()).is_err()
                );
                assert!(
                    std::panic::catch_unwind(|| Page::range_inclusive(zero, stale).into_iter())
                        .is_err()
                );
            });
        });
    }

    #[test]
    fn page_checked_arithmetic_48_is_const() {
        const FIRST_UPPER: Page = Page::containing_address(VirtAddr::new(0xffff_8000_0000_0000));
        const NEXT: Option<Page> = FIRST_UPPER.checked_add(1);
        const GAP: Option<Page> = FIRST_UPPER.checked_sub(1);
        const OVERFLOW: Option<Page> = FIRST_UPPER.checked_add(u64::MAX);

        assert_eq!(
            NEXT.unwrap().start_address().as_u64(),
            0xffff_8000_0000_1000
        );
        assert_eq!(GAP, None);
        assert_eq!(OVERFLOW, None);
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn page_checked_arithmetic_57_is_const() {
        use crate::addr::VirtAddr57;

        type Page57 = Page<Size4KiB, FixedValidity<57>>;
        const LAST_LOWER_48: Page57 =
            Page::containing_address(VirtAddr57::new(0x0000_7fff_ffff_f000));
        const NEXT: Page57 = LAST_LOWER_48.checked_add(1).unwrap();
        const PREVIOUS: Option<Page57> = NEXT.checked_sub(1);
        const LAST_LOWER_57: Page57 =
            Page::containing_address(VirtAddr57::new(0x00ff_ffff_ffff_f000));
        const GAP: Option<Page57> = LAST_LOWER_57.checked_add(1);

        assert_eq!(NEXT.start_address().as_u64(), 0x0000_8000_0000_0000);
        assert_eq!(PREVIOUS, Some(LAST_LOWER_48));
        assert_eq!(GAP, None);
    }

    const CONST_PAGE_1G: Page<Size1GiB> = Page::<Size1GiB>::from_page_table_indices_1gib(
        PageTableIndex::new(1),
        PageTableIndex::new(2),
    );
    const CONST_PAGE_2M: Page<Size2MiB> = Page::<Size2MiB>::from_page_table_indices_2mib(
        PageTableIndex::new(1),
        PageTableIndex::new(2),
        PageTableIndex::new(3),
    );
    const CONST_PAGE_4K: Page<Size4KiB> = Page::<Size4KiB>::from_page_table_indices(
        PageTableIndex::new(1),
        PageTableIndex::new(2),
        PageTableIndex::new(3),
        PageTableIndex::new(4),
    );

    #[cfg(feature = "virt_addr_57")]
    const CONST_PAGE_57_1G: Page<Size1GiB, FixedValidity<57>> =
        Page::<Size1GiB, FixedValidity<57>>::from_page_table_indices_1gib(
            PageTableIndex::new(1),
            PageTableIndex::new(2),
            PageTableIndex::new(3),
        );
    #[cfg(feature = "virt_addr_57")]
    const CONST_PAGE_57_2M: Page<Size2MiB, FixedValidity<57>> =
        Page::<Size2MiB, FixedValidity<57>>::from_page_table_indices_2mib(
            PageTableIndex::new(1),
            PageTableIndex::new(2),
            PageTableIndex::new(3),
            PageTableIndex::new(4),
        );
    #[cfg(feature = "virt_addr_57")]
    const CONST_PAGE_57_4K: Page<Size4KiB, FixedValidity<57>> =
        Page::<Size4KiB, FixedValidity<57>>::from_page_table_indices(
            PageTableIndex::new(1),
            PageTableIndex::new(2),
            PageTableIndex::new(3),
            PageTableIndex::new(4),
            PageTableIndex::new(5),
        );

    #[test]
    fn fixed_page_index_constructors_are_const() {
        assert_eq!(CONST_PAGE_1G.p4_index(), PageTableIndex::new(1));
        assert_eq!(CONST_PAGE_1G.p3_index(), PageTableIndex::new(2));
        assert_eq!(CONST_PAGE_2M.p2_index(), PageTableIndex::new(3));
        assert_eq!(CONST_PAGE_4K.p1_index(), PageTableIndex::new(4));

        #[cfg(feature = "virt_addr_57")]
        {
            assert_eq!(CONST_PAGE_57_1G.p5_index(), PageTableIndex::new(1));
            assert_eq!(CONST_PAGE_57_2M.p5_index(), PageTableIndex::new(1));
            assert_eq!(CONST_PAGE_57_4K.p1_index(), PageTableIndex::new(5));
        }
    }

    #[test]
    fn four_level_fixed_constructors_preserve_indices() {
        let zero = PageTableIndex::new(0);
        for p4 in [0, 255, 256, 511] {
            let p4 = PageTableIndex::new(p4);
            let one_gib = Page::<Size1GiB>::from_page_table_indices_1gib(p4, zero);
            let two_mib = Page::<Size2MiB>::from_page_table_indices_2mib(p4, zero, zero);
            let four_kib = Page::<Size4KiB>::from_page_table_indices(p4, zero, zero, zero);
            assert_eq!(one_gib.p4_index(), p4);
            assert_eq!(two_mib.p4_index(), p4);
            assert_eq!(four_kib.p4_index(), p4);
        }
        let high =
            Page::<Size4KiB>::from_page_table_indices(PageTableIndex::new(256), zero, zero, zero);
        assert_eq!(high.start_address().as_u64(), 0xffff_8000_0000_0000);
    }

    #[test]
    fn four_level_va48_high_half_constructors_are_const() {
        const P4: PageTableIndex = PageTableIndex::new(256);
        const ZERO: PageTableIndex = PageTableIndex::new(0);
        const PAGE_1G: Page<Size1GiB> = Page::<Size1GiB>::from_page_table_indices_1gib(P4, ZERO);
        const PAGE_2M: Page<Size2MiB> =
            Page::<Size2MiB>::from_page_table_indices_2mib(P4, ZERO, ZERO);
        const PAGE_4K: Page<Size4KiB> =
            Page::<Size4KiB>::from_page_table_indices(P4, ZERO, ZERO, ZERO);
        for address in [
            PAGE_1G.start_address(),
            PAGE_2M.start_address(),
            PAGE_4K.start_address(),
        ] {
            assert_eq!(address.as_u64(), 0xffff_8000_0000_0000);
        }
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn five_level_va57_constructors_preserve_all_indices_at_p5_boundaries() {
        for p5 in [0, 1, 255, 256, 510, 511] {
            let index = PageTableIndex::new;
            let addresses = [
                Page::<Size1GiB, FixedValidity<57>>::from_page_table_indices_1gib(
                    index(p5),
                    index(2),
                    index(3),
                )
                .start_address()
                .as_u64(),
                Page::<Size2MiB, FixedValidity<57>>::from_page_table_indices_2mib(
                    index(p5),
                    index(2),
                    index(3),
                    index(4),
                )
                .start_address()
                .as_u64(),
                Page::<Size4KiB, FixedValidity<57>>::from_page_table_indices(
                    index(p5),
                    index(2),
                    index(3),
                    index(4),
                    index(5),
                )
                .start_address()
                .as_u64(),
            ];
            for (address, low_bits) in addresses.into_iter().zip([
                3 << 30,
                (3 << 30) | (4 << 21),
                (3 << 30) | (4 << 21) | (5 << 12),
            ]) {
                assert_eq!((address >> 48) & 511, u64::from(p5));
                assert_eq!((address >> 39) & 511, 2);
                assert_eq!(address & ((1 << 39) - 1), low_bits);
                assert_eq!(address >> 57, if p5 < 256 { 0 } else { 127 });
            }
        }
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn five_level_page_preserves_p5_index() {
        type Page57 = Page<Size4KiB, FixedValidity<57>>;
        let low = Page57::containing_address(VirtAddr57::new(0x1234));
        let high = Page57::containing_address(VirtAddr57::new(0xffff_8000_0000_0000));
        assert_eq!(low.p5_index(), PageTableIndex::new(0));
        assert_eq!(high.p5_index(), PageTableIndex::new(511));
        let reconstructed = Page57::from_page_table_indices(
            PageTableIndex::new(511),
            PageTableIndex::new(0),
            PageTableIndex::new(0),
            PageTableIndex::new(0),
            PageTableIndex::new(0),
        );
        assert_eq!(reconstructed.p5_index(), PageTableIndex::new(511));
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn fixed_page_validity_conversions_preserve_page_size_and_address() {
        fn assert_conversion<S: PageSize>(page48: Page<S>) {
            let page57: Page<S, FixedValidity<57>> = page48.into();
            assert_eq!(
                page57.start_address().as_u64(),
                page48.start_address().as_u64()
            );
            assert_eq!(page57.size(), page48.size());
            let converted_back = Page::<S>::try_from(page57).unwrap();
            assert_eq!(converted_back, page48);
        }

        assert_conversion(Page::<Size4KiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));
        assert_conversion(Page::<Size2MiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));
        assert_conversion(Page::<Size1GiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));

        let page57 = Page::<Size4KiB, FixedValidity<57>>::containing_address(VirtAddr57::new(
            0x0001_0000_0000_1000,
        ));
        assert!(Page::<Size4KiB>::try_from(page57).is_err());
    }

    #[cfg(all(feature = "virt_addr_rt", target_arch = "x86_64"))]
    #[test]
    fn runtime_page_48_conversions_match_address_conversions() {
        fn assert_conversion<S: PageSize>(page48: Page<S>)
        where
            Page<S>: Into<Page<S, RuntimeValidity>>,
            Page<S, RuntimeValidity>: TryFrom<Page<S>>,
        {
            let page_rt: Page<S, RuntimeValidity> = page48.into();
            assert_eq!(
                page_rt.start_address().as_u64(),
                page48.start_address().as_u64()
            );
            assert_eq!(page_rt.size(), page48.size());
            assert_eq!(Page::<S>::try_from(page_rt).unwrap(), page48);

            #[cfg(feature = "virt_addr_57")]
            {
                let page57: Page<S, FixedValidity<57>> = page_rt.into();
                assert_eq!(
                    page57.start_address().as_u64(),
                    page48.start_address().as_u64()
                );
                assert_eq!(page57.size(), page48.size());
            }
        }

        assert_conversion(Page::<Size4KiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));
        assert_conversion(Page::<Size2MiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));
        assert_conversion(Page::<Size1GiB>::containing_address(VirtAddr::new(
            0xffff_8000_1234_5000,
        )));
    }

    #[cfg(all(
        feature = "virt_addr_57",
        feature = "virt_addr_rt",
        target_arch = "x86_64"
    ))]
    #[test]
    fn runtime_page_57_conversions_match_address_conversions() {
        fn assert_conversion<S: PageSize>()
        where
            Page<S, RuntimeValidity>: Into<Page<S, FixedValidity<57>>>,
            Page<S, FixedValidity<57>>: TryFrom<Page<S, RuntimeValidity>>,
            Page<S, RuntimeValidity>: TryFrom<Page<S, FixedValidity<57>>>,
        {
        }

        assert_conversion::<Size4KiB>();
        assert_conversion::<Size2MiB>();
        assert_conversion::<Size1GiB>();
    }

    fn test_is_hash<T: core::hash::Hash>() {}

    fn check_range_copies<S: PageSize, V: VirtAddrValidity>(start: Page<S, V>) {
        let end = start + 3;
        let range = Page::range(start, end);
        let mut first = range.into_iter();
        let mut second = range.into_iter();
        assert_eq!(first.next(), Some(start));
        assert_eq!(first.nth_back(1), Some(start + 1));
        assert_eq!(first.next(), None);
        assert_eq!(second.size_hint(), (3, Some(3)));
        assert_eq!(second.nth(2), Some(start + 2));
        assert_eq!(second.next(), None);
        assert_eq!(range.start, start);
        assert_eq!(range.end, end);

        let inclusive = Page::range_inclusive(start, end);
        let mut first = inclusive.into_iter();
        let mut second = inclusive.into_iter();
        assert_eq!(first.next_back(), Some(end));
        assert_eq!(first.nth(2), Some(start + 2));
        assert_eq!(first.next_back(), None);
        assert_eq!(second.size_hint(), (4, Some(4)));
        assert_eq!(second.nth_back(3), Some(start));
        assert_eq!(second.next(), None);
        assert_eq!(inclusive.start, start);
        assert_eq!(inclusive.end, end);
    }

    #[test]
    fn page_range_copies_have_independent_iterators() {
        for raw in [0x4000_0000, 0xffff_8000_4000_0000] {
            let address = VirtAddr::new(raw);
            check_range_copies(Page::<Size4KiB>::containing_address(address));
            check_range_copies(Page::<Size2MiB>::containing_address(address));
            check_range_copies(Page::<Size1GiB>::containing_address(address));
        }
        #[cfg(feature = "virt_addr_57")]
        for raw in [0x0001_0000_4000_0000, 0xff00_0000_4000_0000] {
            let address = crate::addr::VirtAddr57::new(raw);
            check_range_copies(Page::<Size4KiB, _>::containing_address(address));
            check_range_copies(Page::<Size2MiB, _>::containing_address(address));
            check_range_copies(Page::<Size1GiB, _>::containing_address(address));
        }
    }

    #[test]
    pub fn test_page_is_hash() {
        test_is_hash::<Page<Size4KiB>>();
        test_is_hash::<Page<Size2MiB>>();
        test_is_hash::<Page<Size1GiB>>();
    }

    #[test]
    pub fn test_page_ranges() {
        let page_size = Size4KiB::SIZE;
        let number = 1000;

        let start_addr = VirtAddr::new(0xdead_beaf);
        let start: Page = Page::containing_address(start_addr);
        let end = start + number;

        let mut range_iter = Page::range(start, end).into_iter();
        for i in 0..number {
            assert_eq!(
                range_iter.next(),
                Some(Page::containing_address(start_addr + page_size * i))
            );
        }
        assert_eq!(range_iter.next(), None);

        let mut range_inclusive_iter = Page::range_inclusive(start, end).into_iter();
        for i in 0..=number {
            assert_eq!(
                range_inclusive_iter.next(),
                Some(Page::containing_address(start_addr + page_size * i))
            );
        }
        assert_eq!(range_inclusive_iter.next(), None);
    }

    fn check_nth_back_lower_half_end<S: PageSize, const BITS: usize>(inclusive: bool)
    where
        FixedValidity<BITS>: VirtAddrValidity,
    {
        let last = Page::<S, FixedValidity<BITS>>::containing_address(VirtAddrGeneric::<
            FixedValidity<BITS>,
        >::new(
            FixedValidity::<BITS>::lower_half_end(),
        ));
        let start = last - 2;
        // Check skipping, exhaustion, and the state left for the next call.
        for n in 0..=4 {
            if inclusive {
                let mut range = Page::range_inclusive(start, last).into_iter();
                let expected = (n < 3).then(|| last - n as u64);
                assert_eq!(range.nth_back(n), expected);
                assert_eq!(range.next_back(), (n < 2).then(|| last - (n + 1) as u64));
            } else {
                let mut range = Page::range(start, last).into_iter();
                let expected = (n < 2).then(|| last - (n + 1) as u64);
                assert_eq!(range.nth_back(n), expected);
                assert_eq!(range.next_back(), (n == 0).then_some(start));
            }
        }
    }

    #[test]
    fn page_range_nth_back_lower_half_end_48() {
        check_nth_back_lower_half_end::<Size4KiB, 48>(false);
        check_nth_back_lower_half_end::<Size2MiB, 48>(false);
        check_nth_back_lower_half_end::<Size1GiB, 48>(false);
    }

    #[test]
    fn page_range_inclusive_nth_back_lower_half_end_48() {
        check_nth_back_lower_half_end::<Size4KiB, 48>(true);
        check_nth_back_lower_half_end::<Size2MiB, 48>(true);
        check_nth_back_lower_half_end::<Size1GiB, 48>(true);
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn page_range_nth_back_lower_half_end_57() {
        check_nth_back_lower_half_end::<Size4KiB, 57>(false);
        check_nth_back_lower_half_end::<Size2MiB, 57>(false);
        check_nth_back_lower_half_end::<Size1GiB, 57>(false);
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn page_range_inclusive_nth_back_lower_half_end_57() {
        check_nth_back_lower_half_end::<Size4KiB, 57>(true);
        check_nth_back_lower_half_end::<Size2MiB, 57>(true);
        check_nth_back_lower_half_end::<Size1GiB, 57>(true);
    }

    fn check_page_range_skips_across_gap<const BITS: usize>(addresses: [u64; 5])
    where
        FixedValidity<BITS>: VirtAddrValidity,
    {
        let [before, lower, upper, after, end] = addresses.map(|address| {
            Page::<Size4KiB, FixedValidity<BITS>>::containing_address(VirtAddrGeneric::<
                FixedValidity<BITS>,
            >::new(address))
        });

        let mut iter = Page::range(before, end).into_iter();
        assert_eq!(iter.nth(2), Some(upper));
        assert_eq!(iter.next(), Some(after));
        assert_eq!(iter.next(), None);

        let mut iter = Page::range(before, end).into_iter();
        assert_eq!(iter.nth_back(2), Some(lower));
        assert_eq!(iter.next_back(), Some(before));
        assert_eq!(iter.next_back(), None);

        let mut iter = Page::range_inclusive(before, after).into_iter();
        assert_eq!(iter.nth(2), Some(upper));
        assert_eq!(iter.next(), Some(after));
        assert_eq!(iter.next(), None);

        let mut iter = Page::range_inclusive(before, after).into_iter();
        assert_eq!(iter.nth_back(2), Some(lower));
        assert_eq!(iter.next_back(), Some(before));
        assert_eq!(iter.next_back(), None);
    }

    #[test]
    fn page_range_skips_across_gap_48() {
        check_page_range_skips_across_gap::<48>([
            0x0000_7fff_ffff_e000,
            0x0000_7fff_ffff_f000,
            0xffff_8000_0000_0000,
            0xffff_8000_0000_1000,
            0xffff_8000_0000_2000,
        ]);
    }

    #[cfg(feature = "virt_addr_57")]
    #[test]
    fn page_range_skips_across_gap_57() {
        check_page_range_skips_across_gap::<57>([
            0x00ff_ffff_ffff_e000,
            0x00ff_ffff_ffff_f000,
            0xff00_0000_0000_0000,
            0xff00_0000_0000_1000,
            0xff00_0000_0000_2000,
        ]);
    }

    #[test]
    pub fn test_page_range_inclusive_overflow() {
        let page_size = Size4KiB::SIZE;
        let number = 1000;

        let start_addr = VirtAddr::new(u64::MAX).align_down(page_size) - number * page_size;
        let start: Page = Page::containing_address(start_addr);
        let end = start + number;

        let mut range_inclusive_iter = Page::range_inclusive(start, end).into_iter();
        for i in 0..=number {
            assert_eq!(
                range_inclusive_iter.next(),
                Some(Page::containing_address(start_addr + page_size * i))
            );
        }
        assert_eq!(range_inclusive_iter.next(), None);
    }

    #[test]
    fn test_page_range_next_jumping_gap() {
        let start = 0x7fff_ffff_f000;
        let end = 0xffff_8000_0000_0000;
        let start = VirtAddr::new(start);
        let end = VirtAddr::new(end);
        let start = Page::<Size4KiB>::from_start_address(start).unwrap();
        let end = Page::from_start_address(end).unwrap();
        assert_eq!(Page::range(start, end).into_iter().next(), Some(start));
    }

    #[test]
    fn test_page_range_next_back_jumping_gap() {
        let start = 0x7fff_ffff_f000;
        let end = 0xffff_8000_0000_0000;
        let start = VirtAddr::new(start);
        let end = VirtAddr::new(end);
        let start = Page::<Size4KiB>::from_start_address(start).unwrap();
        let end = Page::from_start_address(end).unwrap();
        assert_eq!(Page::range(start, end).into_iter().next_back(), Some(start));
    }

    #[test]
    fn test_page_range_inclusive_next_jumping_gap() {
        let start = 0x7fff_ffff_f000;
        let end = 0x7fff_ffff_f000;
        let start = VirtAddr::new(start);
        let end = VirtAddr::new(end);
        let start = Page::<Size4KiB>::from_start_address(start).unwrap();
        let end = Page::from_start_address(end).unwrap();
        assert_eq!(
            Page::range_inclusive(start, end).into_iter().next(),
            Some(start)
        );
    }

    #[test]
    fn test_page_range_inclusive_next_back_jumping_gap() {
        let start = 0xffff_8000_0000_0000;
        let end = 0xffff_8000_0000_0000;
        let start = VirtAddr::new(start);
        let end = VirtAddr::new(end);
        let start = Page::<Size4KiB>::from_start_address(start).unwrap();
        let end = Page::from_start_address(end).unwrap();
        assert_eq!(
            Page::range_inclusive(start, end).into_iter().next_back(),
            Some(end)
        );
    }

    #[test]
    fn test_page_range_iteration_jumping_gap() {
        let start = Page::<Size4KiB>::from_start_address(VirtAddr::new(0x7fff_ffff_e000)).unwrap();
        let end = Page::from_start_address(VirtAddr::new(0xffff_8000_0000_2000)).unwrap();
        let pages = [
            Page::from_start_address(VirtAddr::new(0x7fff_ffff_e000)).unwrap(),
            Page::from_start_address(VirtAddr::new(0x7fff_ffff_f000)).unwrap(),
            Page::from_start_address(VirtAddr::new(0xffff_8000_0000_0000)).unwrap(),
            Page::from_start_address(VirtAddr::new(0xffff_8000_0000_1000)).unwrap(),
        ];

        let range = Page::range(start, end);
        assert_eq!(range.len(), 4);
        assert_eq!(range.size(), 4 * Size4KiB::SIZE);

        let mut iter = range.into_iter();
        assert_eq!(iter.size_hint(), (4, Some(4)));
        for &expected in &pages {
            assert_eq!(iter.next(), Some(expected));
        }
        assert_eq!(iter.next(), None);

        let mut iter = range.into_iter();
        for &expected in pages.iter().rev() {
            assert_eq!(iter.next_back(), Some(expected));
        }
        assert_eq!(iter.next_back(), None);
    }

    #[test]
    fn test_page_range_inclusive_iteration_jumping_gap() {
        let start = Page::<Size4KiB>::from_start_address(VirtAddr::new(0x7fff_ffff_f000)).unwrap();
        let end = Page::from_start_address(VirtAddr::new(0xffff_8000_0000_1000)).unwrap();
        let pages = [
            Page::from_start_address(VirtAddr::new(0x7fff_ffff_f000)).unwrap(),
            Page::from_start_address(VirtAddr::new(0xffff_8000_0000_0000)).unwrap(),
            Page::from_start_address(VirtAddr::new(0xffff_8000_0000_1000)).unwrap(),
        ];

        let range = Page::range_inclusive(start, end);
        assert_eq!(range.len(), 3);

        let mut iter = range.into_iter();
        assert_eq!(iter.size_hint(), (3, Some(3)));
        for &expected in &pages {
            assert_eq!(iter.next(), Some(expected));
        }
        assert_eq!(iter.next(), None);

        let mut iter = range.into_iter();
        for &expected in pages.iter().rev() {
            assert_eq!(iter.next_back(), Some(expected));
        }
        assert_eq!(iter.next_back(), None);
    }

    #[test]
    pub fn test_page_range_len() {
        let start_addr = VirtAddr::new(0xdead_beaf);
        let start = Page::<Size4KiB>::containing_address(start_addr);
        let end = start + 50;

        let range = PageRange { start, end };
        assert_eq!(range.len(), 50);

        let range_inclusive = PageRangeInclusive { start, end };
        assert_eq!(range_inclusive.len(), 51);
    }

    #[test]
    #[cfg(feature = "step_trait")]
    fn page_step_forward() {
        let test_cases = [
            (0, 0, Some(0)),
            (0, 1, Some(0x1000)),
            (0x1000, 1, Some(0x2000)),
            (0x7fff_ffff_f000, 1, Some(0xffff_8000_0000_0000)),
            (0xffff_8000_0000_0000, 1, Some(0xffff_8000_0000_1000)),
            (0xffff_ffff_ffff_f000, 1, None),
            #[cfg(target_pointer_width = "64")]
            (0x7fff_ffff_f000, 0x1_2345_6789, Some(0xffff_9234_5678_8000)),
            #[cfg(target_pointer_width = "64")]
            (0x7fff_ffff_f000, 0x8_0000_0000, Some(0xffff_ffff_ffff_f000)),
            #[cfg(target_pointer_width = "64")]
            (0x7fff_fff0_0000, 0x8_0000_00ff, Some(0xffff_ffff_ffff_f000)),
            #[cfg(target_pointer_width = "64")]
            (0x7fff_fff0_0000, 0x8_0000_0100, None),
            #[cfg(target_pointer_width = "64")]
            (0x7fff_ffff_f000, 0x8_0000_0001, None),
            // Make sure that we handle `steps * PAGE_SIZE > u32::MAX`
            // correctly on 32-bit targets.
            (0, 0x10_0000, Some(0x1_0000_0000)),
        ];
        for (start, count, result) in test_cases {
            let start = Page::<Size4KiB>::from_start_address(VirtAddr::new(start)).unwrap();
            let result = result
                .map(|result| Page::<Size4KiB>::from_start_address(VirtAddr::new(result)).unwrap());
            assert_eq!(Step::forward_checked(start, count), result);
        }
    }

    #[test]
    #[cfg(feature = "step_trait")]
    fn page_step_backwards() {
        let test_cases = [
            (0, 0, Some(0)),
            (0, 1, None),
            (0x1000, 1, Some(0)),
            (0xffff_8000_0000_0000, 1, Some(0x7fff_ffff_f000)),
            (0xffff_8000_0000_1000, 1, Some(0xffff_8000_0000_0000)),
            #[cfg(target_pointer_width = "64")]
            (0xffff_9234_5678_8000, 0x1_2345_6789, Some(0x7fff_ffff_f000)),
            #[cfg(target_pointer_width = "64")]
            (0xffff_8000_0000_0000, 0x8_0000_0000, Some(0)),
            #[cfg(target_pointer_width = "64")]
            (0xffff_8000_0000_0000, 0x7_ffff_ff01, Some(0xff000)),
            #[cfg(target_pointer_width = "64")]
            (0xffff_8000_0000_0000, 0x8_0000_0001, None),
            // Make sure that we handle `steps * PAGE_SIZE > u32::MAX`
            // correctly on 32-bit targets.
            (0x1_0000_0000, 0x10_0000, Some(0)),
        ];
        for (start, count, result) in test_cases {
            let start = Page::<Size4KiB>::from_start_address(VirtAddr::new(start)).unwrap();
            let result = result
                .map(|result| Page::<Size4KiB>::from_start_address(VirtAddr::new(result)).unwrap());
            assert_eq!(Step::backward_checked(start, count), result);
        }
    }

    #[test]
    #[cfg(feature = "step_trait")]
    fn page_steps_between() {
        let test_cases = [
            (0, 0, 0, Some(0)),
            (0, 0x1000, 1, Some(1)),
            (0x1000, 0, 0, None),
            (0x1000, 0x1000, 0, Some(0)),
            (0x7fff_ffff_f000, 0xffff_8000_0000_0000, 1, Some(1)),
            (0xffff_8000_0000_0000, 0x7fff_ffff_f000, 0, None),
            (0xffff_8000_0000_0000, 0xffff_8000_0000_0000, 0, Some(0)),
            (0xffff_8000_0000_0000, 0xffff_8000_0000_1000, 1, Some(1)),
            (0xffff_8000_0000_1000, 0xffff_8000_0000_0000, 0, None),
            (0xffff_8000_0000_1000, 0xffff_8000_0000_1000, 0, Some(0)),
            // Make sure that we handle `steps * PAGE_SIZE > u32::MAX` correctly on 32-bit
            // targets.
            (
                0x0000_0000_0000,
                0x0001_0000_0000,
                0x10_0000,
                Some(0x10_0000),
            ),
            // The returned bounds are different when `steps` doesn't fit in
            // into `usize`. On 64-bit targets, `0x1_0000_0000` fits into
            // `usize`, so we can return exact lower and upper bounds. On
            // 32-bit targets, `0x1_0000_0000` doesn't fit into `usize`, so we
            // only return an lower bound of `usize::MAX` and don't return an
            // upper bound.
            #[cfg(target_pointer_width = "64")]
            (
                0x0000_0000_0000,
                0x1000_0000_0000,
                0x1_0000_0000,
                Some(0x1_0000_0000),
            ),
            #[cfg(not(target_pointer_width = "64"))]
            (0x0000_0000_0000, 0x1000_0000_0000, usize::MAX, None),
        ];
        for (start, end, lower, upper) in test_cases {
            let start = Page::<Size4KiB>::from_start_address(VirtAddr::new(start)).unwrap();
            let end = Page::from_start_address(VirtAddr::new(end)).unwrap();
            assert_eq!(Step::steps_between(&start, &end), (lower, upper));
        }
    }

    #[test]
    #[cfg(feature = "step_trait")]
    fn page_step_overflowing() {
        let page = |addr| Page::<Size4KiB>::from_start_address(VirtAddr::new(addr)).unwrap();

        assert_eq!(
            Step::forward_overflowing(page(0x7fff_ffff_f000), 1),
            (page(0xffff_8000_0000_0000), false)
        );
        assert_eq!(
            Step::backward_overflowing(page(0xffff_8000_0000_0000), 1),
            (page(0x7fff_ffff_f000), false)
        );

        assert!(Step::forward_overflowing(page(0xffff_ffff_ffff_f000), 1).1);
        assert!(Step::backward_overflowing(page(0), 1).1);
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn page_range_next() {
        let start = kani::any::<Page<Size4KiB>>();
        let end = kani::any::<Page<Size4KiB>>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range(start, end).into_iter();
        let mut native_range = start..end;
        // The first assert checks that we're returning the correct value.
        assert_eq!(our_range_iter.next(), native_range.next());
        // The second assert checks that we're updating the range state correctly.
        assert_eq!(our_range_iter.next(), native_range.next());
    }

    #[kani::proof]
    fn page_range_next_back() {
        let start = kani::any::<Page<Size4KiB>>();
        let end = kani::any::<Page<Size4KiB>>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range(start, end).into_iter();
        let mut native_range = start..end;
        // The first assert checks that we're returning the correct value.
        assert_eq!(our_range_iter.next_back(), native_range.next_back());
        // The second assert checks that we're updating the range state correctly.
        assert_eq!(our_range_iter.next_back(), native_range.next_back());
    }

    #[kani::proof]
    fn page_range_inclusive_next() {
        let start = kani::any::<Page<Size4KiB>>();
        let end = kani::any::<Page<Size4KiB>>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range_inclusive(start, end).into_iter();
        let mut native_range = start..=end;
        // The first assert checks that we're returning the correct value.
        assert_eq!(our_range_iter.next(), native_range.next());
        // The second assert checks that we're updating the range state correctly.
        assert_eq!(our_range_iter.next(), native_range.next());
    }

    #[kani::proof]
    fn page_range_inclusive_next_back() {
        let start = kani::any::<Page<Size4KiB>>();
        let end = kani::any::<Page<Size4KiB>>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range_inclusive(start, end).into_iter();
        let mut native_range = start..=end;
        // The first assert checks that we're returning the correct value.
        assert_eq!(our_range_iter.next_back(), native_range.next_back());
        // The second assert checks that we're updating the range state correctly.
        assert_eq!(our_range_iter.next_back(), native_range.next_back());
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn page_range_nth() {
        let start = kani::any::<Page>();
        let end = kani::any::<Page>();
        let m = kani::any::<u64>();
        let n = kani::any::<u64>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range(start, end).into_iter();
        let mut native_range = start..end;
        assert_eq!(our_range_iter.nth(m as usize), native_range.nth(m as usize));
        assert_eq!(our_range_iter.nth(n as usize), native_range.nth(n as usize));
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn page_range_nth_back() {
        let start = kani::any::<Page>();
        let end = kani::any::<Page>();
        let m = kani::any::<u64>();
        let n = kani::any::<u64>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range(start, end).into_iter();
        let mut native_range = start..end;
        assert_eq!(
            our_range_iter.nth_back(m as usize),
            native_range.nth_back(m as usize)
        );
        assert_eq!(
            our_range_iter.nth_back(n as usize),
            native_range.nth_back(n as usize)
        );
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn page_range_inclusive_nth() {
        let start = kani::any::<Page>();
        let end = kani::any::<Page>();
        let m = kani::any::<u64>();
        let n = kani::any::<u64>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range_inclusive(start, end).into_iter();
        let mut native_range = start..=end;
        assert_eq!(our_range_iter.nth(m as usize), native_range.nth(m as usize));
        assert_eq!(our_range_iter.nth(n as usize), native_range.nth(n as usize));
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn page_range_inclusive_nth_back() {
        let start = kani::any::<Page>();
        let end = kani::any::<Page>();
        let m = kani::any::<u64>();
        let n = kani::any::<u64>();

        // The results should match what `Range` returns.
        let mut our_range_iter = Page::range_inclusive(start, end).into_iter();
        let mut native_range = start..=end;
        assert_eq!(
            our_range_iter.nth_back(m as usize),
            native_range.nth_back(m as usize)
        );
        assert_eq!(
            our_range_iter.nth_back(n as usize),
            native_range.nth_back(n as usize)
        );
    }
}
