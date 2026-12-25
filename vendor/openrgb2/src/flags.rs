//! Sets of one-bit options, as OpenRGB sends them (a `u32`).
//!
//! Own replacement for the `flagset` crate, whose license (Apache-2.0) does not mix with this
//! crate's GPL-2.0. See `PARCHE.md`.

use std::fmt;
use std::marker::PhantomData;
use std::ops::{BitOr, BitOrAssign};

/// An option that can go in a [`FlagSet`].
pub trait Flags: Copy + fmt::Debug + 'static {
    /// Every option there is.
    const ALL: &'static [Self];

    /// The bits of this option.
    fn bits(self) -> u32;
}

/// Several options of the same kind.
pub struct FlagSet<T> {
    bits: u32,
    kind: PhantomData<T>,
}

/// The value has bits that are no known option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownBits(pub u32);

impl fmt::Display for UnknownBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown bits {:#b}", self.0)
    }
}

impl std::error::Error for UnknownBits {}

impl<T: Flags> FlagSet<T> {
    const fn raw(bits: u32) -> Self {
        Self {
            bits,
            kind: PhantomData,
        }
    }

    /// The options in `bits`, unless one of them is unknown.
    pub fn new(bits: u32) -> Result<Self, UnknownBits> {
        match bits & !Self::full().bits {
            0 => Ok(Self::raw(bits)),
            unknown => Err(UnknownBits(unknown)),
        }
    }

    /// Every option.
    pub fn full() -> Self {
        Self::raw(T::ALL.iter().fold(0, |all, f| all | f.bits()))
    }

    /// The options as OpenRGB sends them.
    pub fn bits(self) -> u32 {
        self.bits
    }

    /// Whether all of `other` is in this set.
    pub fn contains(self, other: impl Into<Self>) -> bool {
        let other = other.into().bits;
        self.bits & other == other
    }
}

impl<T> Clone for FlagSet<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for FlagSet<T> {}

impl<T> PartialEq for FlagSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.bits == other.bits
    }
}

impl<T> Eq for FlagSet<T> {}

impl<T: Flags> Default for FlagSet<T> {
    fn default() -> Self {
        Self::raw(0)
    }
}

impl<T: Flags> From<T> for FlagSet<T> {
    fn from(flag: T) -> Self {
        Self::raw(flag.bits())
    }
}

impl<T: Flags, R: Into<FlagSet<T>>> BitOr<R> for FlagSet<T> {
    type Output = Self;

    fn bitor(self, other: R) -> Self {
        Self::raw(self.bits | other.into().bits)
    }
}

impl<T: Flags, R: Into<FlagSet<T>>> BitOrAssign<R> for FlagSet<T> {
    fn bitor_assign(&mut self, other: R) {
        self.bits |= other.into().bits;
    }
}

impl<T: Flags> fmt::Debug for FlagSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(T::ALL.iter().filter(|flag| self.contains(**flag)))
            .finish()
    }
}

/// Defines an enum whose variants are options, to be joined with `|`.
macro_rules! flags {
    (
        $(#[$meta:meta])*
        pub enum $name:ident: u32 {
            $($(#[$doc:meta])* $variant:ident = $bits:expr),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u32)]
        pub enum $name {
            $($(#[$doc])* $variant = $bits),+
        }

        impl $crate::flags::Flags for $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];

            fn bits(self) -> u32 {
                self as u32
            }
        }

        impl<R: Into<$crate::flags::FlagSet<$name>>> std::ops::BitOr<R> for $name {
            type Output = $crate::flags::FlagSet<$name>;

            fn bitor(self, other: R) -> Self::Output {
                $crate::flags::FlagSet::from(self) | other
            }
        }
    };
}

pub(crate) use flags;

#[cfg(test)]
mod tests {
    use super::*;

    flags! {
        /// For the tests.
        pub enum Demo: u32 {
            /// One.
            A = 1 << 0,
            /// Two.
            B = 1 << 1,
            /// The two of them.
            Both = (1 << 0) | (1 << 1),
            /// Far away.
            C = 1 << 16,
        }
    }

    #[test]
    fn joins_and_asks() {
        let set = Demo::A | Demo::C;
        assert_eq!(set.bits(), 0x1_0001);
        assert!(set.contains(Demo::A) && set.contains(Demo::A | Demo::C));
        assert!(!set.contains(Demo::B) && !set.contains(Demo::Both));
        assert!((set | Demo::B).contains(Demo::Both));
        assert_eq!(FlagSet::<Demo>::full().bits(), 0x1_0003);
        assert_eq!(format!("{set:?}"), "{A, C}");
        assert!(FlagSet::<Demo>::default().contains(FlagSet::default()));
    }

    #[test]
    fn unknown_bits_are_an_error() {
        assert_eq!(FlagSet::<Demo>::new(0b11).map(FlagSet::bits), Ok(0b11));
        assert_eq!(FlagSet::<Demo>::new(0b101), Err(UnknownBits(0b100)));
    }
}
