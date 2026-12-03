use crate::{guard::Guard, heap::HeapRc};
use crossbeam_epoch as epoch;
use std::{
    marker::PhantomData,
    ptr::NonNull,
    sync::atomic::{AtomicPtr, Ordering},
};


/// The shared storage of a `Keep<T>`.
///
/// `ptr` always points to a live `HeapRc<T>` and owns one reference to it.
struct Cell<T>
{
    ptr: AtomicPtr<HeapRc<T>>,
}


impl<T> Cell<T>
{
    #[inline]
    fn load(&self) -> NonNull<HeapRc<T>>
    {
        // SAFETY: `ptr` is never null (see `Cell`)
        unsafe { NonNull::new_unchecked(self.ptr.load(Ordering::Acquire)) }
    }
}


impl<T> Drop for Cell<T>
{
    fn drop(&mut self)
    {
        // The cell is only dropped once the last `Keep<T>` handle pointing to it is gone.
        // Every reader needs such a handle, so nobody can be in the middle of a `read()`
        // and the cell's reference can be released immediately.
        let ptr = unsafe { NonNull::new_unchecked(*self.ptr.get_mut()) };
        drop(unsafe { Guard::from_raw(ptr) });
    }
}


/// A concurrently readable and writable value.
///
/// * [`Keep::read`] returns a [`Guard<T>`] to the current value. The guard stays valid
///   no matter what happens to the keep afterwards.
/// * [`Keep::write`], [`Keep::swap`] and [`Keep::cas`] replace the current value.
///
/// Cloning a `Keep<T>` creates another handle to the *same* value
/// (a write through one handle is visible through all of them).
///
/// # Reclamation
/// A replaced value may still be in the middle of being read by another thread. Therefore
/// the keep's reference to a replaced value is released with a short delay, using
/// epoch based reclamation (`crossbeam-epoch`). As a consequence, a value replaced
/// through `write`, `swap` or `cas` is not dropped immediately but shortly afterwards
/// (once all threads that might still read it have moved on). See [`crate::flush`].
///
/// Values still held by a `Guard<T>` and the value held by the keep when its last handle is
/// dropped are not affected by this; they are dropped immediately as usual.
pub struct Keep<T>
{
    cell: Guard<Cell<T>>,

    // `Keep<T>` hands out `Guard<T>`s, so it is only `Send`/`Sync` if `Guard<T>` is.
    _phantom: PhantomData<Guard<T>>,
}


impl<T> Keep<T>
{
    /// Creates a new `Keep<T>`
    pub fn new(val: impl Into<Keep<T>>) -> Self
    {
        val.into()
    }

    /// Read the current value of this keep.
    ///
    /// Returns a `Guard<T>` guarding the current value.
    pub fn read(&self) -> Guard<T>
    {
        let _pin = epoch::pin();
        let ptr = self.cell.load();

        // SAFETY: While this thread is pinned, the reference owned by the cell can not be
        // released: writers only release it deferred (see `retire`), and the deferred release
        // can not run before this thread unpins. So the count can not reach zero here.
        unsafe { Guard::from_raw_inc(ptr) }
    }
}


impl<T: Send + 'static> Keep<T>
{
    /// Writes `val` to this keep.
    ///
    /// `val` becomes the new current value.
    pub fn write(&self, val: impl Into<Guard<T>>)
    {
        let new = val.into().into_raw();
        let pin = epoch::pin();
        let old = self.cell.ptr.swap(new.as_ptr(), Ordering::AcqRel);

        unsafe { Self::retire(&pin, old) };
    }

    /// Swaps the current value with `val` returning the old value
    pub fn swap(&self, val: impl Into<Guard<T>>) -> Guard<T>
    {
        let new = val.into().into_raw();
        let pin = epoch::pin();
        let old = self.cell.ptr.swap(new.as_ptr(), Ordering::AcqRel);

        // SAFETY: the cell's reference to `old` is only released by `retire` below (deferred)
        let ret = unsafe { Guard::from_raw_inc(NonNull::new_unchecked(old)) };
        unsafe { Self::retire(&pin, old) };
        ret
    }

    /// Performs a compare and swap operation on the current value.
    ///
    /// Replaces the current value with `new` if the current value is the one guarded by `current`.
    ///
    /// # Returns
    /// * `Ok(old)` if the value was replaced, `old` guards the replaced value (the same value as `current`).
    /// * `Err(actual)` if the current value was not `current`, `actual` guards the actual current value.
    ///   `new` is dropped in this case.
    pub fn cas(&self, current: &Guard<T>, new: impl Into<Guard<T>>) -> Result<Guard<T>, Guard<T>>
    {
        let new = new.into().into_raw();
        let pin = epoch::pin();

        // `current` holds a reference to its value, so its address can not be reused
        // while we compare against it (no ABA problem).
        let result = self.cell.ptr.compare_exchange(
            current.as_raw().as_ptr(),
            new.as_ptr(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );

        match result
        {
            Ok(old) =>
            {
                unsafe { Self::retire(&pin, old) };
                Ok(current.clone())
            }

            Err(actual) =>
            {
                // `new` was never published, so it can be dropped right away.
                drop(unsafe { Guard::from_raw(new) });

                // SAFETY: `actual` was loaded while pinned (see `read`)
                Err(unsafe { Guard::from_raw_inc(NonNull::new_unchecked(actual)) })
            }
        }
    }

    /// Atomically replaces the current value with `f(current value)` and returns the previous value.
    ///
    /// If another thread changes the value concurrently, `f` is called again with the new value,
    /// so `f` may be called more than once.
    pub fn update<G: Into<Guard<T>>>(&self, mut f: impl FnMut(&T) -> G) -> Guard<T>
    {
        let mut current = self.read();

        loop
        {
            match self.cas(&current, f(&current))
            {
                Ok(previous) => return previous,
                Err(actual) => current = actual,
            }
        }
    }

    /// Releases the cell's reference to a value that was just replaced.
    ///
    /// Other threads may have loaded `ptr` in `read()` but not yet incremented its count,
    /// so the release is deferred until all currently pinned threads are unpinned.
    ///
    /// # Safety
    /// `ptr` must have been swapped out of the cell by the caller, transferring the
    /// cell's reference to the caller.
    unsafe fn retire(pin: &epoch::Guard, ptr: *mut HeapRc<T>)
    {
        let ptr = unsafe { NonNull::new_unchecked(ptr) };

        // SAFETY: `T: Send + 'static`, so the deferred drop may run later on any thread.
        unsafe { pin.defer_unchecked(move || drop(Guard::from_raw(ptr))) };
    }
}


impl<T> From<&Guard<T>> for Keep<T>
{
    fn from(value: &Guard<T>) -> Self
    {
        value.clone().into()
    }
}


impl<T, G: Into<Guard<T>>> From<G> for Keep<T>
{
    fn from(value: G) -> Self
    {
        let ptr = value.into().into_raw();

        Self {
            cell: Guard::new(Cell {
                ptr: AtomicPtr::new(ptr.as_ptr()),
            }),
            _phantom: PhantomData,
        }
    }
}


impl<T: Default> Default for Keep<T>
{
    fn default() -> Self
    {
        Self::new(T::default())
    }
}


impl<T: std::fmt::Debug> std::fmt::Debug for Keep<T>
{
    /// Shows the current value
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_tuple("Keep").field(&*self.read()).finish()
    }
}


impl<T> Clone for Keep<T>
{
    /// Creates a new handle to the same value
    fn clone(&self) -> Self
    {
        Self {
            cell: self.cell.clone(),
            _phantom: PhantomData,
        }
    }
}
