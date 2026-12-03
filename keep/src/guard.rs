use crate::heap::HeapRc;
use std::{marker::PhantomData, mem::ManuallyDrop, ptr::NonNull};


/// A reference counted handle to a heap allocated `T`.
///
/// `Guard<T>` behaves similar to `std::sync::Arc<T>`: cloning a guard is cheap and
/// the value is dropped as soon as the last guard pointing to it is dropped.
/// Guards are what `Keep<T>::read` hands out, and they keep the value alive
/// even if the `Keep<T>` was written to or dropped in the meantime.
pub struct Guard<T>
{
    ptr: NonNull<HeapRc<T>>,
    _phantom: PhantomData<HeapRc<T>>,
}


impl<T> Guard<T>
{
    /// Creates a new `Guard<T>`
    pub fn new(val: impl Into<Self>) -> Self
    {
        val.into()
    }

    /// Returns true if `self` is guarding the same value as `other`
    pub fn compare(&self, other: &Self) -> bool
    {
        self.ptr == other.ptr
    }

    /// Takes over one reference of `ptr`.
    ///
    /// # Safety
    /// `ptr` must point to a live `HeapRc<T>` and the caller must transfer
    /// ownership of exactly one reference to the returned guard.
    #[inline]
    pub(crate) unsafe fn from_raw(ptr: NonNull<HeapRc<T>>) -> Self
    {
        Self {
            ptr,
            _phantom: PhantomData,
        }
    }

    /// Creates a new guard from `ptr` by adding a reference.
    ///
    /// # Safety
    /// `ptr` must point to a live `HeapRc<T>` and its reference count must not
    /// be able to reach zero during this call.
    #[inline]
    pub(crate) unsafe fn from_raw_inc(ptr: NonNull<HeapRc<T>>) -> Self
    {
        unsafe {
            HeapRc::inc(ptr);
            Self::from_raw(ptr)
        }
    }

    /// Consumes the guard without decrementing the reference count.
    ///
    /// The returned pointer owns one reference that must eventually be
    /// given back through [`Guard::from_raw`].
    #[inline]
    pub(crate) fn into_raw(self) -> NonNull<HeapRc<T>>
    {
        ManuallyDrop::new(self).ptr
    }

    #[inline]
    pub(crate) fn as_raw(&self) -> NonNull<HeapRc<T>>
    {
        self.ptr
    }
}


impl<T> From<T> for Guard<T>
{
    fn from(val: T) -> Self
    {
        // SAFETY: `alloc` returns a fresh allocation with a reference count of 1
        unsafe { Self::from_raw(HeapRc::alloc(val)) }
    }
}


impl<T> From<Box<T>> for Guard<T>
{
    fn from(val: Box<T>) -> Self
    {
        Self::from(*val)
    }
}


impl<T> Clone for Guard<T>
{
    fn clone(&self) -> Self
    {
        // SAFETY: `self` owns a reference, so the count can not reach zero.
        unsafe { Self::from_raw_inc(self.ptr) }
    }
}


impl<T> std::ops::Deref for Guard<T>
{
    type Target = T;

    fn deref(&self) -> &Self::Target
    {
        // SAFETY: `self` owns a reference, so the allocation is alive.
        unsafe { self.ptr.as_ref() }.data()
    }
}


impl<T> AsRef<T> for Guard<T>
{
    fn as_ref(&self) -> &T
    {
        self
    }
}


impl<T> Drop for Guard<T>
{
    fn drop(&mut self)
    {
        // SAFETY: `self` owns exactly one reference and is never used again.
        unsafe { HeapRc::dec(self.ptr) };
    }
}


impl<T: std::fmt::Debug> std::fmt::Debug for Guard<T>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        self.as_ref().fmt(f)
    }
}


// Same rules as `Arc<T>`: guards share `T` across threads (needs `Sync`)
// and the last guard may drop `T` on any thread (needs `Send`).
unsafe impl<T: Send + Sync> Send for Guard<T> {}
unsafe impl<T: Send + Sync> Sync for Guard<T> {}
