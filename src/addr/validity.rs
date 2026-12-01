//! Virtual-address validity and fixed-width validity policies.

use core::{fmt, hash::Hash};

/// A policy for virtual-address validity.
///
/// This trait is sealed and cannot be implemented outside this crate. Three validities are
/// supported:
///
/// - [`FixedValidity<48>`]: 48-bit fixed width.
/// - [`FixedValidity<57>`]: 57-bit fixed width (requires the `virt_addr_57` feature).
/// - `RuntimeValidity`: Runtime validity (requires `x86_64` and the `virt_addr_rt` feature).
///
/// This trait is used by [`VirtAddrGeneric`](super::VirtAddrGeneric) to construct different
/// virtual-address types.
///
/// # Examples
///
/// ```
/// use x86_64::addr::{FixedValidity, VirtAddrGeneric};
///
/// let addr = VirtAddrGeneric::<FixedValidity<48>>::new(0x1000);
/// ```
///
/// The set of validity policies is closed:
///
/// ```compile_fail
/// struct CustomValidity;
///
/// let _ = x86_64::addr::VirtAddrGeneric::<CustomValidity>::zero();
/// ```
///
/// `FixedValidity<57>` requires the `virt_addr_57` feature, the following code fails to compile
/// when the feature is disabled:
///
/// ```ignored
/// use x86_64::{FixedValidity, VirtAddrGeneric};
///
/// let _ = VirtAddrGeneric::<FixedValidity<57>>::zero();
/// ```
pub trait VirtAddrValidity: crate::sealed::Sealed + Copy + Ord + Hash {
    /// A type that can be used to save the current number of valid bits of this validity.
    ///
    /// It's mainly used for the runtime validity, to keep behavior consistent after changing the
    /// address width.
    type SavedBits: SavedBits;

    /// Returns the number of valid bits in the virtual address.
    ///
    /// If the number of bits may change, this function should return the current number of bits.
    ///
    /// This function is not used in const contexts for `FixedValidity`, where the number of bits is
    /// known as a const parameter. It is used for common code that is generic over validity
    /// policies, including `RuntimeValidity`.
    fn current_bits() -> usize;

    /// Returns the last canonical address in the lower half of this validity's
    /// address space.
    #[inline]
    fn lower_half_end() -> u64 {
        !Self::upper_half_start()
    }

    /// Returns the first canonical address in the upper half of this validity's
    /// address space.
    #[inline]
    fn upper_half_start() -> u64 {
        u64::MAX << (Self::current_bits() - 1)
    }
}

/// A type to save the current number of valid bits of a validity.
///
/// The `Default` implementation should provide a valid `Self` without actually reading the current
/// bits.
pub trait SavedBits: crate::sealed::Sealed + Copy + Ord + Hash + fmt::Debug + Default {
    /// Saves the current number of valid bits of a validity.
    fn save() -> Self;

    /// Returns the saved number of valid bits.
    fn bits(self) -> usize;
}

/// A fixed-width virtual-address validity policy.
///
/// `FixedValidity<48>` is always supported. `FixedValidity<57>` is supported with the
/// `virt_addr_57` feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedValidity<const BITS: usize>;

/// A [`SavedBits`] that is known at compile time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedBits<const BITS: usize>;

impl crate::sealed::Sealed for FixedBits<48> {}

#[cfg(feature = "virt_addr_57")]
impl crate::sealed::Sealed for FixedBits<57> {}

impl SavedBits for FixedBits<48> {
    #[inline]
    fn save() -> Self {
        Self
    }

    #[inline]
    fn bits(self) -> usize {
        48
    }
}

#[cfg(feature = "virt_addr_57")]
impl SavedBits for FixedBits<57> {
    #[inline]
    fn save() -> Self {
        Self
    }

    #[inline]
    fn bits(self) -> usize {
        57
    }
}

impl crate::sealed::Sealed for FixedValidity<48> {}

#[cfg(feature = "virt_addr_57")]
impl crate::sealed::Sealed for FixedValidity<57> {}

impl VirtAddrValidity for FixedValidity<48> {
    type SavedBits = FixedBits<48>;

    fn current_bits() -> usize {
        48
    }
}

#[cfg(feature = "virt_addr_57")]
impl VirtAddrValidity for FixedValidity<57> {
    type SavedBits = FixedBits<57>;

    fn current_bits() -> usize {
        57
    }
}
