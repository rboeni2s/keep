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

    /// Returns true if `self` and `other` guard the same allocation (like `Arc::ptr_eq`).
    ///
    /// `==` on the other hand compares the guarded values.
    pub fn ptr_eq(&self, other: &Self) -> bool
    {
        self.ptr == other.ptr
    }

    /// Creates a [`WeakGuard`] to the guarded value.
    ///
    /// A weak guard does not keep the value alive (see [`WeakGuard::upgrade`]).
    pub fn downgrade(&self) -> WeakGuard<T>
    {
        // SAFETY: `self` holds a strong reference
        unsafe { HeapRc::inc_weak(self.ptr) };

        WeakGuard {
            ptr: self.ptr,
            _phantom: PhantomData,
        }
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


impl<T> std::borrow::Borrow<T> for Guard<T>
{
    fn borrow(&self) -> &T
    {
        self
    }
}


impl<T: Default> Default for Guard<T>
{
    fn default() -> Self
    {
        Self::new(T::default())
    }
}


impl<T: std::fmt::Debug> std::fmt::Debug for Guard<T>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        self.as_ref().fmt(f)
    }
}


impl<T: std::fmt::Display> std::fmt::Display for Guard<T>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        self.as_ref().fmt(f)
    }
}


// Comparisons and hashing use the guarded values (same as `Arc<T>`), see `Guard::ptr_eq`.

impl<T: PartialEq> PartialEq for Guard<T>
{
    fn eq(&self, other: &Self) -> bool
    {
        **self == **other
    }
}


impl<T: Eq> Eq for Guard<T> {}


impl<T: PartialOrd> PartialOrd for Guard<T>
{
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering>
    {
        (**self).partial_cmp(&**other)
    }
}


impl<T: Ord> Ord for Guard<T>
{
    fn cmp(&self, other: &Self) -> std::cmp::Ordering
    {
        (**self).cmp(&**other)
    }
}


impl<T: std::hash::Hash> std::hash::Hash for Guard<T>
{
    fn hash<H: std::hash::Hasher>(&self, state: &mut H)
    {
        (**self).hash(state)
    }
}


// Same rules as `Arc<T>`: guards share `T` across threads (needs `Sync`)
// and the last guard may drop `T` on any thread (needs `Send`).
unsafe impl<T: Send + Sync> Send for Guard<T> {}
unsafe impl<T: Send + Sync> Sync for Guard<T> {}


/// A weak handle to a value guarded by `Guard<T>` (like `std::sync::Weak<T>`).
///
/// A weak guard does not keep the value alive. It can be turned into a `Guard<T>`
/// with [`WeakGuard::upgrade`] as long as at least one `Guard<T>` to the value exists.
/// Useful to break reference cycles.
pub struct WeakGuard<T>
{
    ptr: NonNull<HeapRc<T>>,
    _phantom: PhantomData<HeapRc<T>>,
}


impl<T> WeakGuard<T>
{
    /// Returns a `Guard<T>` to the value, or `None` if the value was already dropped.
    pub fn upgrade(&self) -> Option<Guard<T>>
    {
        // SAFETY: `self` holds a weak reference, so the allocation is alive.
        // If `try_inc` succeeds, the new strong reference is owned by the returned guard.
        unsafe { HeapRc::try_inc(self.ptr).then(|| Guard::from_raw(self.ptr)) }
    }

    /// Returns true if `self` and `other` point to the same allocation
    pub fn ptr_eq(&self, other: &Self) -> bool
    {
        self.ptr == other.ptr
    }
}


impl<T> Clone for WeakGuard<T>
{
    fn clone(&self) -> Self
    {
        // SAFETY: `self` holds a weak reference
        unsafe { HeapRc::inc_weak(self.ptr) };

        Self {
            ptr: self.ptr,
            _phantom: PhantomData,
        }
    }
}


impl<T> Drop for WeakGuard<T>
{
    fn drop(&mut self)
    {
        // SAFETY: `self` owns exactly one weak reference and is never used again.
        unsafe { HeapRc::dec_weak(self.ptr) };
    }
}


impl<T> std::fmt::Debug for WeakGuard<T>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.write_str("(WeakGuard)")
    }
}


// A weak guard can be upgraded to a `Guard<T>`, so it has the same requirements.
unsafe impl<T: Send + Sync> Send for WeakGuard<T> {}
unsafe impl<T: Send + Sync> Sync for WeakGuard<T> {}
