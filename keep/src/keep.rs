use crate::{guard::Guard, heap::HeapRc};
use crossbeam_epoch as epoch;
use std::{
    marker::PhantomData,
    ptr::NonNull,
    sync::atomic::{AtomicPtr, Ordering},
};


/// The shared storage of a `Keep<T>`. `ptr` is never null and owns one strong reference.
struct Cell<T>
{
    ptr: AtomicPtr<HeapRc<T>>,
}


impl<T> Cell<T>
{
    #[inline]
    fn load(&self) -> NonNull<HeapRc<T>>
    {
        // SAFETY: `ptr` is never null.
        unsafe { NonNull::new_unchecked(self.ptr.load(Ordering::Acquire)) }
    }
}


impl<T> Drop for Cell<T>
{
    fn drop(&mut self)
    {
        // No `Keep<T>` handle is left, so no reader can be in `read()` and the
        // reference can be released immediately.
        let ptr = unsafe { NonNull::new_unchecked(*self.ptr.get_mut()) };
        drop(unsafe { Guard::from_raw(ptr) });
    }
}


/// A value that many threads can read and replace concurrently without locks.
///
/// [`Keep::read`] returns a [`Guard<T>`] to the current value, which stays valid no matter what
/// happens to the keep afterwards. [`Keep::write`], [`Keep::swap`], [`Keep::cas`] and
/// [`Keep::update`] replace the value. Clones of a keep share the same value.
///
/// A replaced value may still be read by another thread, so the keep releases it with a short
/// delay using epoch based reclamation (see [`flush`]). The value held when the last handle
/// is dropped is released immediately.
///
/// # Examples
///
/// ```
/// use keep::Keep;
///
/// let counter = Keep::new(0);
///
/// std::thread::scope(|s| {
///     for _ in 0..4
///     {
///         s.spawn(|| counter.update(|n| n + 1));
///     }
/// });
///
/// assert_eq!(4, *counter.read());
/// ```
///
/// [`flush`]: crate::flush
pub struct Keep<T>
{
    cell: Guard<Cell<T>>,

    // Makes `Keep<T>` exactly as `Send`/`Sync` as the guards it hands out.
    _phantom: PhantomData<Guard<T>>,
}


impl<T> Keep<T>
{
    /// Creates a new keep holding `val`.
    pub fn new(val: impl Into<Keep<T>>) -> Self
    {
        val.into()
    }

    /// Returns a guard to the current value.
    pub fn read(&self) -> Guard<T>
    {
        let _pin = epoch::pin();
        let ptr = self.cell.load();

        // SAFETY: writers release the cell's reference deferred (see `retire`), which can not
        // happen while this thread is pinned, so the count can not reach zero here.
        unsafe { Guard::from_raw_inc(ptr) }
    }
}


impl<T: Send + 'static> Keep<T>
{
    /// Replaces the current value with `val`.
    pub fn write(&self, val: impl Into<Guard<T>>)
    {
        let new = val.into().into_raw();
        let pin = epoch::pin();
        let old = self.cell.ptr.swap(new.as_ptr(), Ordering::AcqRel);

        unsafe { Self::retire(&pin, old) };
    }

    /// Replaces the current value with `val` and returns the previous value.
    pub fn swap(&self, val: impl Into<Guard<T>>) -> Guard<T>
    {
        let new = val.into().into_raw();
        let pin = epoch::pin();
        let old = self.cell.ptr.swap(new.as_ptr(), Ordering::AcqRel);

        // SAFETY: the cell's reference to `old` is released deferred by `retire` below.
        let ret = unsafe { Guard::from_raw_inc(NonNull::new_unchecked(old)) };
        unsafe { Self::retire(&pin, old) };
        ret
    }

    /// Replaces the current value with `new` if it is still the value guarded by `current`.
    ///
    /// # Errors
    ///
    /// Returns a guard to the actual current value if it is not `current`. `new` is dropped
    /// in this case.
    ///
    /// # Examples
    ///
    /// ```
    /// use keep::Keep;
    ///
    /// let keep = Keep::new(1);
    /// let current = keep.read();
    ///
    /// assert!(keep.cas(&current, 2).is_ok());
    /// assert_eq!(Err(2), keep.cas(&current, 3).map_err(|actual| *actual));
    /// ```
    pub fn cas(&self, current: &Guard<T>, new: impl Into<Guard<T>>) -> Result<Guard<T>, Guard<T>>
    {
        let new = new.into().into_raw();
        let pin = epoch::pin();

        // `current` keeps its allocation alive, so its address can not be reused (no ABA).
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
                drop(unsafe { Guard::from_raw(new) });

                // SAFETY: `actual` was loaded while pinned, see `read`.
                Err(unsafe { Guard::from_raw_inc(NonNull::new_unchecked(actual)) })
            }
        }
    }

    /// Atomically replaces the current value with `f(current)` and returns the previous value.
    ///
    /// `f` is called again if another thread replaced the value in the meantime.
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

    /// Releases the cell's reference to a replaced value once no pinned thread can read it anymore.
    ///
    /// # Safety
    ///
    /// The caller must have swapped `ptr` out of the cell, taking over the cell's reference.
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
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_tuple("Keep").field(&*self.read()).finish()
    }
}


impl<T> Clone for Keep<T>
{
    /// Creates another handle to the same value.
    fn clone(&self) -> Self
    {
        Self {
            cell: self.cell.clone(),
            _phantom: PhantomData,
        }
    }
}
