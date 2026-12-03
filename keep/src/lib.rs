//! Shares values between threads without locks.
//!
//! * [`Guard<T>`] is a reference counted handle like `Arc<T>`, [`WeakGuard<T>`] its weak
//!   counterpart.
//! * [`Keep<T>`] holds a value that many threads can read and replace concurrently. Reading
//!   returns a guard that stays valid after the value was replaced, so readers and writers
//!   never block each other.
//!
//! # Examples
//!
//! ```
//! use keep::prelude::*;
//!
//! let config = Keep::new(String::from("v1"));
//!
//! let old = config.read();
//! config.write(String::from("v2"));
//!
//! assert_eq!("v1", *old);
//! assert_eq!("v2", *config.read());
//!
//! let shared = config.clone();
//! std::thread::spawn(move || shared.update(|v| format!("{v}!"))).join().unwrap();
//! assert_eq!("v2!", *config.read());
//! ```


/// Contains [`Guard<T>`] and [`WeakGuard<T>`].
pub mod guard;
/// Contains [`Keep<T>`].
pub mod keep;

mod heap;

pub use guard::{Guard, WeakGuard};
pub use keep::Keep;

/// Contains all public types of this crate.
pub mod prelude
{
    pub use crate::guard::{Guard, WeakGuard};
    pub use crate::keep::Keep;
}


/// Pushes the delayed release of values replaced in a [`Keep<T>`] forward.
///
/// Calling this is never required, releasing happens automatically while keeps are in use.
/// It is useful in tests. One call does not guarantee that every replaced value was dropped,
/// because other threads may still read them.
pub fn flush()
{
    crossbeam_epoch::pin().flush();
}
