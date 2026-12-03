//! Concurrently shared values without locks.
//!
//! * [`Guard<T>`]: a reference counted handle to a value, similar to `Arc<T>`.
//!   [`WeakGuard<T>`] is the weak counterpart (like `Weak<T>`).
//! * [`Keep<T>`]: a cell holding a `Guard<T>` that many threads can read and replace
//!   concurrently, similar to an atomically swappable `Arc<T>`.
//!
//! Reading a `Keep` returns a `Guard` to the current value. The guard stays valid no matter
//! what happens to the keep afterwards, so readers never block writers and vice versa.
//!
//! ```
//! use keep::prelude::*;
//!
//! let config = Keep::new(String::from("v1"));
//!
//! let old = config.read();
//! config.write(String::from("v2"));
//!
//! // The guard read before the write still sees the old value
//! assert_eq!("v1", *old);
//! assert_eq!("v2", *config.read());
//!
//! // Clones of a keep share the value
//! let shared = config.clone();
//! std::thread::spawn(move || shared.update(|v| format!("{v}!"))).join().unwrap();
//! assert_eq!("v2!", *config.read());
//! ```
//!
//! Values replaced in a `Keep` are reclaimed with a short delay using epoch based
//! reclamation (`crossbeam-epoch`), see [`Keep`] and [`flush`].

/// [`Guard<T>`] and [`WeakGuard<T>`]
pub mod guard;
/// [`Keep<T>`]
pub mod keep;

mod heap;

pub use guard::{Guard, WeakGuard};
pub use keep::Keep;

/// All public types of this crate
pub mod prelude
{
    pub use crate::guard::{Guard, WeakGuard};
    pub use crate::keep::Keep;
}


/// Pushes reclamation of values replaced by `Keep::write`, `Keep::swap` and `Keep::cas` forward.
///
/// Replaced values are dropped with a delay (see [`Keep`]). Calling this is never required,
/// reclamation happens automatically while keeps are in use. It can be useful in tests or before
/// shutdown. One call does not guarantee that every replaced value has been dropped, since other
/// threads may still be reading.
pub fn flush()
{
    crossbeam_epoch::pin().flush();
}
