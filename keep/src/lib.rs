pub mod guard;
pub mod keep;

mod heap;

pub use guard::Guard;
pub use keep::Keep;

pub mod prelude
{
    pub use crate::guard::Guard;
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
