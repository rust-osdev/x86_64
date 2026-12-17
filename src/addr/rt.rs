//! Runtime virtual-address validity policy and operations.

use core::convert::TryFrom;
use core::sync::atomic::{AtomicU8, Ordering};

#[cfg(feature = "virt_addr_57")]
use super::VirtAddr57;
use super::{
    VirtAddr48, VirtAddrGeneric, VirtAddrNotValid, VirtAddrValidity, align_down, align_up,
    canonicalize_with_bits, new_truncate_with_bits, try_new_with_bits,
};

/// The runtime virtual-address validity policy.
///
/// This policy checks the currently active address-space mode using a global cache of
/// `CR4.LA57`. The first operation that needs the active mode initializes the cache. This policy
/// is available only on `x86_64` with the `virt_addr_rt` feature, which enables `instructions`.
/// Checked construction, canonicalization, and address-producing arithmetic must execute in Ring 0.
///
/// The address-space mode is typically selected early during initialization and remains unchanged.
/// After changing `CR4.LA57`, call [`VirtAddrRT::refetch_virtual_address_bits`] before relying on
/// operations using this policy to reflect the active mode. Until the cache is refreshed, the
/// cached width may not match the active mode. Using values that depend on this policy across a
/// mode change is unsupported and has no guarantees; it may produce unexpected results.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeValidity;

/// A virtual address checked against the current address-space mode when created.
///
/// This alias is available only on `x86_64` with the `virt_addr_rt` feature.
pub type VirtAddrRT = VirtAddrGeneric<RuntimeValidity>;

impl crate::sealed::Sealed for RuntimeValidity {}

impl VirtAddrValidity for RuntimeValidity {
    fn current_bits() -> usize {
        cached_virtual_address_bits()
    }
}

impl From<VirtAddr48> for VirtAddrRT {
    #[inline]
    fn from(address: VirtAddr48) -> Self {
        unsafe { Self::new_unsafe(address.as_u64()) }
    }
}

#[cfg(feature = "virt_addr_57")]
impl From<VirtAddrRT> for VirtAddr57 {
    #[inline]
    fn from(address: VirtAddrRT) -> Self {
        unsafe { Self::new_unsafe(address.as_u64()) }
    }
}

impl TryFrom<VirtAddrRT> for VirtAddr48 {
    type Error = VirtAddrNotValid;

    #[inline]
    fn try_from(address: VirtAddrRT) -> Result<Self, Self::Error> {
        Self::try_new(address.as_u64())
    }
}

/// The cached virtual-address width for the active address-space mode.
///
/// Zero indicates that the cache has not been initialized yet.
static CURRENT_VIRTUAL_ADDRESS_BITS: AtomicU8 = AtomicU8::new(0);

/// Reads the virtual-address width for the currently active address-space mode.
///
/// This function must execute in Ring 0.
#[inline]
fn read_current_virtual_address_bits() -> u8 {
    use crate::registers::control::{Cr4, Cr4Flags};

    if Cr4::read().contains(Cr4Flags::L5_PAGING) {
        57
    } else {
        48
    }
}

/// Returns the cached virtual-address width for the active address-space mode.
///
/// This function must execute in Ring 0 if the cache has not been initialized yet.
#[inline]
fn cached_virtual_address_bits() -> usize {
    #[cfg(test)]
    if let Some(bits) = tests::address_width_override() {
        return bits;
    }

    let cached = CURRENT_VIRTUAL_ADDRESS_BITS.load(Ordering::Relaxed);
    if cached != 0 {
        return usize::from(cached);
    }

    let current = read_current_virtual_address_bits();
    usize::from(
        match CURRENT_VIRTUAL_ADDRESS_BITS.compare_exchange(
            0,
            current,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => current,
            Err(initialized) => initialized,
        },
    )
}

impl VirtAddrGeneric<RuntimeValidity> {
    /// Creates a new virtual address valid in the current address-space mode.
    ///
    /// # Panics
    ///
    /// This function panics if the address is not canonical under the currently active mode.
    #[inline]
    pub fn new(addr: u64) -> Self {
        match Self::try_new(addr) {
            Ok(address) => address,
            Err(_) => panic!("virtual address must be canonical in the current address-space mode"),
        }
    }

    /// Tries to create a virtual address valid in the current address-space mode.
    ///
    /// This function checks the address using the cached active canonical width. The first runtime
    /// address operation initializes the cache from `CR4.LA57`.
    #[inline]
    pub fn try_new(addr: u64) -> Result<Self, VirtAddrNotValid> {
        // SAFETY: `cached_virtual_address_bits()` is valid, at least when the cache is initialized,
        // so this is safe.
        unsafe { try_new_with_bits(addr, cached_virtual_address_bits()) }
    }

    /// Creates a virtual address by canonicalizing it for the current address-space mode.
    ///
    /// This function uses the cached active canonical width to sign-extend the address. The first
    /// runtime address operation initializes the cache from `CR4.LA57`.
    #[inline]
    pub fn new_truncate(addr: u64) -> Self {
        // SAFETY: `cached_virtual_address_bits()` is valid, at least when the cache is initialized,
        // so this is safe.
        unsafe { new_truncate_with_bits(addr, cached_virtual_address_bits()) }
    }

    /// Creates a virtual address from the given pointer.
    ///
    /// The pointer address must be canonical in the current address-space mode.
    #[cfg(target_pointer_width = "64")]
    #[inline]
    pub fn from_ptr<T: ?Sized>(ptr: *const T) -> Self {
        Self::new(ptr as *const () as u64)
    }

    /// Aligns the virtual address upwards to the given alignment.
    ///
    /// The result is canonicalized using the current address-space mode.
    #[inline]
    pub fn align_up<U>(self, align: U) -> Self
    where
        U: Into<u64>,
    {
        Self::new_truncate(align_up(self.0, align.into()))
    }

    /// Aligns the virtual address downwards to the given alignment.
    ///
    /// The result is canonicalized using the current address-space mode.
    #[inline]
    pub fn align_down<U>(self, align: U) -> Self
    where
        U: Into<u64>,
    {
        Self::new_truncate(align_down(self.0, align.into()))
    }

    /// Refetches the virtual-address width from the active address-space mode and updates the
    /// cached value.
    ///
    /// The first runtime-valid address operation initializes the cache automatically. Call this
    /// method after changing `CR4.LA57` and before resuming operations that create or validate
    /// runtime-valid addresses. Until the cache is refreshed, those operations may use the previous
    /// address width and are not guaranteed to reflect the active mode.
    ///
    /// Refreshing the cache does not update or validate existing values. Using values that depend
    /// on `RuntimeValidity` across a mode change is unsupported and has no guarantees. The caller is
    /// responsible for synchronizing the mode change with other processors and threads.
    ///
    /// This method reads `CR4.LA57`, so it must execute in Ring 0.
    #[inline]
    pub fn refetch_virtual_address_bits() {
        CURRENT_VIRTUAL_ADDRESS_BITS.store(read_current_virtual_address_bits(), Ordering::Relaxed);
    }

    #[cfg_attr(not(feature = "step_trait"), allow(rustdoc::broken_intra_doc_links))]
    /// Add an offset to a virtual address.
    ///
    /// This function performs normal arithmetic addition and doesn't jump the
    /// address gap. If you're looking for a successor operation that jumps the
    /// address gap, use [`Step::forward`].
    ///
    /// This function returns `None` on overflow or if the result is not a
    /// canonical address.
    #[inline]
    pub fn checked_add(self, rhs: u64) -> Option<Self> {
        unsafe { self.checked_add_with_bits(rhs, cached_virtual_address_bits()) }
    }

    #[cfg_attr(not(feature = "step_trait"), allow(rustdoc::broken_intra_doc_links))]
    /// Subtract an offset from a virtual address.
    ///
    /// This function performs normal arithmetic subtraction and doesn't jump
    /// the address gap. If you're looking for a predecessor operation that
    /// jumps the address gap, use [`Step::backward`].
    ///
    /// This function returns `None` on overflow or if the result is not a
    /// canonical address.
    #[inline]
    pub fn checked_sub(self, rhs: u64) -> Option<Self> {
        unsafe { self.checked_sub_with_bits(rhs, cached_virtual_address_bits()) }
    }
}

impl<V: VirtAddrValidity> VirtAddrGeneric<V> {
    /// Checks whether the address is canonical in the currently active address-space mode.
    ///
    /// This method checks the address against the cached active canonical width even though it was
    /// valid for its policy when created.
    #[inline]
    pub fn is_valid_currently(self) -> bool {
        canonicalize_with_bits(self.0, cached_virtual_address_bits()) == self.0
    }
}

#[cfg(feature = "virt_addr_57")]
impl TryFrom<VirtAddr57> for VirtAddrRT {
    type Error = VirtAddrNotValid;

    #[inline]
    fn try_from(address: VirtAddr57) -> Result<Self, Self::Error> {
        Self::try_new(address.as_u64())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::cell::Cell;
    use core::ops::{Add, AddAssign, Sub, SubAssign};

    #[cfg(feature = "step_trait")]
    use core::iter::Step;

    use super::*;

    #[test]
    fn address_mode_override_restores_outer_width_after_unwind() {
        with_address_mode(48, || {
            assert_eq!(RuntimeValidity::current_bits(), 48);
            with_address_mode(57, || assert_eq!(RuntimeValidity::current_bits(), 57));
            assert_eq!(RuntimeValidity::current_bits(), 48);

            let result = std::panic::catch_unwind(|| {
                without_address_width_reads(RuntimeValidity::current_bits);
            });
            assert!(result.is_err());
            assert_eq!(RuntimeValidity::current_bits(), 48);
        });
    }

    #[derive(Clone, Copy)]
    enum WidthOverride {
        Width(u8),
        RejectRead,
    }

    std::thread_local! {
        static ADDRESS_WIDTH_OVERRIDE: Cell<Option<WidthOverride>> = const { Cell::new(None) };
    }

    pub(super) fn address_width_override() -> Option<usize> {
        match ADDRESS_WIDTH_OVERRIDE.get()? {
            WidthOverride::Width(bits) => Some(usize::from(bits)),
            WidthOverride::RejectRead => panic!("unexpected read of the runtime address width"),
        }
    }

    /// Runs the closure with the given override on the current thread.
    ///
    /// Restores the previous override, if any, when the closure returns or unwinds.
    fn with_override<T>(value: WidthOverride, f: impl FnOnce() -> T) -> T {
        struct Restore(Option<WidthOverride>);

        impl Drop for Restore {
            fn drop(&mut self) {
                ADDRESS_WIDTH_OVERRIDE.set(self.0);
            }
        }

        let _restore = Restore(ADDRESS_WIDTH_OVERRIDE.replace(Some(value)));
        f()
    }

    /// Runs the closure with the given virtual address width on the current thread.
    ///
    /// Leaves the global cache untouched and restores the previous override on return or unwind.
    ///
    /// # Panics
    ///
    /// Panics if `bits` is neither 48 nor 57.
    pub(crate) fn with_address_mode<T>(bits: u8, f: impl FnOnce() -> T) -> T {
        assert!(matches!(bits, 48 | 57));
        with_override(WidthOverride::Width(bits), f)
    }

    /// Runs the closure with runtime address-width reads forbidden on the current thread.
    ///
    /// Restores the previous override on return or unwind.
    ///
    /// # Panics
    ///
    /// A runtime address-width read panics while this override is active.
    pub(crate) fn without_address_width_reads<T>(f: impl FnOnce() -> T) -> T {
        with_override(WidthOverride::RejectRead, f)
    }

    #[test]
    fn runtime_page_checked_arithmetic_uses_active_width() {
        use crate::structures::paging::{Page, Size4KiB};

        for bits in [48, 57] {
            with_address_mode(bits, || {
                let lower = Page::<Size4KiB, RuntimeValidity>::containing_address(VirtAddrRT::new(
                    0x0000_7fff_ffff_f000,
                ));
                let upper = Page::<Size4KiB, RuntimeValidity>::containing_address(VirtAddrRT::new(
                    0xffff_8000_0000_0000,
                ));

                assert_eq!(
                    lower.checked_add(1).map(|p| p.start_address().as_u64()),
                    (bits == 57).then_some(0x0000_8000_0000_0000)
                );
                assert_eq!(
                    upper.checked_sub(1).map(|p| p.start_address().as_u64()),
                    (bits == 57).then_some(0xffff_7fff_ffff_f000)
                );
                assert_eq!(lower.checked_add(u64::MAX), None);
                assert_eq!(upper.checked_sub(u64::MAX), None);
            });
        }
    }

    #[test]
    fn runtime_page_range_skips_the_active_address_gap() {
        use crate::structures::paging::{Page, Size4KiB};

        for bits in [48, 57] {
            with_address_mode(bits, || {
                let [lower, upper] = match bits {
                    48 => [0x0000_7fff_ffff_f000, 0xffff_8000_0000_0000],
                    57 => [0x00ff_ffff_ffff_f000, 0xff00_0000_0000_0000],
                    _ => unreachable!(),
                }
                .map(|address| {
                    Page::<Size4KiB, RuntimeValidity>::containing_address(VirtAddrRT::new(address))
                });
                let range = Page::range_inclusive(lower, upper);

                assert_eq!(range.len(), 2);
                assert_eq!(range.into_iter().nth(1), Some(upper));
                assert_eq!(range.into_iter().nth_back(1), Some(lower));
            });
        }
    }

    #[test]
    fn runtime_l5_index_constructors_preserve_indices_or_reject() {
        use crate::structures::paging::{Page, PageTableIndex, Size1GiB, Size2MiB, Size4KiB};

        for bits in [48, 57] {
            with_address_mode(bits, || {
                for p5 in [0, 1, 255, 256, 510, 511] {
                    for p4 in [0, 255, 256, 511] {
                        let p5_index = PageTableIndex::new(p5);
                        let p4_index = PageTableIndex::new(p4);
                        let results = [
                            Page::<Size1GiB, RuntimeValidity>::from_page_table_indices_1gib(
                                p5_index,
                                p4_index,
                                PageTableIndex::new(3),
                            )
                            .map(|page| page.start_address().as_u64()),
                            Page::<Size2MiB, RuntimeValidity>::from_page_table_indices_2mib(
                                p5_index,
                                p4_index,
                                PageTableIndex::new(3),
                                PageTableIndex::new(4),
                            )
                            .map(|page| page.start_address().as_u64()),
                            Page::<Size4KiB, RuntimeValidity>::from_page_table_indices(
                                p5_index,
                                p4_index,
                                PageTableIndex::new(3),
                                PageTableIndex::new(4),
                                PageTableIndex::new(5),
                            )
                            .map(|page| page.start_address().as_u64()),
                        ];
                        for (result, low_bits) in results.into_iter().zip([
                            3 << 30,
                            (3 << 30) | (4 << 21),
                            (3 << 30) | (4 << 21) | (5 << 12),
                        ]) {
                            let fits =
                                bits == 57 || (p5 == 0 && p4 < 256) || (p5 == 511 && p4 >= 256);
                            if !fits {
                                assert!(result.is_err(), "P5={p5}, P4={p4} must be rejected");
                                continue;
                            }
                            let address = result.unwrap();
                            assert_eq!((address >> 48) & 511, u64::from(p5));
                            assert_eq!((address >> 39) & 511, u64::from(p4));
                            assert_eq!(address & ((1 << 39) - 1), low_bits);
                            assert_eq!(address >> 57, if p5 < 256 { 0 } else { 127 });
                        }
                    }
                }
            });
        }
    }

    #[test]
    fn runtime_virtaddr_arithmetic_traits_are_available() {
        fn assert_arithmetic<T>()
        where
            T: Add<u64, Output = T> + AddAssign<u64> + Sub<u64, Output = T> + SubAssign<u64>,
        {
        }

        assert_arithmetic::<VirtAddrRT>();

        #[cfg(feature = "step_trait")]
        {
            fn assert_step<T: Step>() {}
            assert_step::<VirtAddrRT>();
        }
    }

    #[test]
    fn current_validity_check_is_available_for_fixed_addresses() {
        let _: fn(VirtAddr48) -> bool = VirtAddr48::is_valid_currently;

        #[cfg(feature = "virt_addr_57")]
        let _: fn(VirtAddr57) -> bool = VirtAddr57::is_valid_currently;
    }

    #[test]
    fn runtime_fixed_conversions_preserve_or_check_values() {
        let address48 = VirtAddr48::new(0xffff_8000_0000_1234);
        let address_rt = VirtAddrRT::from(address48);

        assert_eq!(address_rt.as_u64(), address48.as_u64());
        assert_eq!(VirtAddr48::try_from(address_rt).unwrap(), address48);

        #[cfg(feature = "virt_addr_57")]
        {
            let address57 = VirtAddr57::from(address_rt);
            assert_eq!(address57.as_u64(), address48.as_u64());
        }
    }
}
