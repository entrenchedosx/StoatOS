//! Narrow core/alloc portability helpers; this is not a standard-library port.

pub(crate) mod collections {
    #[cfg(not(feature = "std"))]
    pub use hashbrown::{HashMap, HashSet};
    #[cfg(feature = "std")]
    pub use std::collections::{HashMap, HashSet};
}

#[cfg(feature = "std")]
pub(crate) use std::sync::OnceLock;

/// Safe allocation-backed publication for immutable lookup tables. Concurrent
/// initializers may compute duplicates; once_cell publishes one and drops the
/// others. No scheduler, TLS, blocking mutex, or unsafe game code is required.
#[cfg(not(feature = "std"))]
#[derive(Debug)]
pub(crate) struct OnceLock<T>(once_cell::race::OnceBox<T>);

#[cfg(not(feature = "std"))]
impl<T> OnceLock<T> {
    pub const fn new() -> Self {
        Self(once_cell::race::OnceBox::new())
    }

    pub fn get(&self) -> Option<&T> {
        self.0.get()
    }

    pub fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(|| alloc::boxed::Box::new(f()))
    }
}

#[cfg(not(feature = "std"))]
impl<T> Default for OnceLock<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
pub(crate) mod prelude {
    pub(crate) use super::FloatExt as _;
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}

// Freestanding Rust supplies basic arithmetic but no libm methods. The game
// already pins libm 0.2.16: use it rather than approximating its calculations.
#[cfg(not(feature = "std"))]
#[allow(dead_code)]
pub(crate) trait FloatExt: Sized {
    fn floor(self) -> Self;
    fn ceil(self) -> Self;
    fn round(self) -> Self;
    fn trunc(self) -> Self;
    fn sqrt(self) -> Self;
    fn sin(self) -> Self;
    fn cos(self) -> Self;
    fn tan(self) -> Self;
    fn asin(self) -> Self;
    fn atan2(self, other: Self) -> Self;
    fn exp(self) -> Self;
    fn ln(self) -> Self;
    fn log10(self) -> Self;
    fn powf(self, exponent: Self) -> Self;
    fn cbrt(self) -> Self;
    fn mul_add(self, a: Self, b: Self) -> Self;
    fn rem_euclid(self, rhs: Self) -> Self;
}

#[cfg(not(feature = "std"))]
macro_rules! float_ext {
    ($ty:ty, $floor:ident, $ceil:ident, $round:ident, $trunc:ident, $sqrt:ident,
     $sin:ident, $cos:ident, $tan:ident, $asin:ident, $atan2:ident, $exp:ident, $log:ident, $log10:ident,
     $pow:ident, $cbrt:ident, $fma:ident) => {
        impl FloatExt for $ty {
            fn floor(self) -> Self {
                libm::$floor(self)
            }
            fn ceil(self) -> Self {
                libm::$ceil(self)
            }
            fn round(self) -> Self {
                libm::$round(self)
            }
            fn trunc(self) -> Self {
                libm::$trunc(self)
            }
            fn sqrt(self) -> Self {
                libm::$sqrt(self)
            }
            fn sin(self) -> Self {
                libm::$sin(self)
            }
            fn cos(self) -> Self {
                libm::$cos(self)
            }
            fn tan(self) -> Self {
                libm::$tan(self)
            }
            fn asin(self) -> Self {
                libm::$asin(self)
            }
            fn atan2(self, other: Self) -> Self {
                libm::$atan2(self, other)
            }
            fn exp(self) -> Self {
                libm::$exp(self)
            }
            fn ln(self) -> Self {
                libm::$log(self)
            }
            fn log10(self) -> Self {
                libm::$log10(self)
            }
            fn powf(self, exponent: Self) -> Self {
                libm::$pow(self, exponent)
            }
            fn cbrt(self) -> Self {
                libm::$cbrt(self)
            }
            fn mul_add(self, a: Self, b: Self) -> Self {
                libm::$fma(self, a, b)
            }
            fn rem_euclid(self, rhs: Self) -> Self {
                let remainder = self % rhs;
                if remainder < 0.0 {
                    remainder + rhs.abs()
                } else {
                    remainder
                }
            }
        }
    };
}

#[cfg(not(feature = "std"))]
float_ext!(
    f32, floorf, ceilf, roundf, truncf, sqrtf, sinf, cosf, tanf, asinf, atan2f, expf, logf, log10f,
    powf, cbrtf, fmaf
);
#[cfg(not(feature = "std"))]
float_ext!(
    f64, floor, ceil, round, trunc, sqrt, sin, cos, tan, asin, atan2, exp, log, log10, pow, cbrt,
    fma
);
