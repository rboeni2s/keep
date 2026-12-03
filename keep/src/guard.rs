use crate::heap::HeapRc;
use std::{marker::PhantomData, mem::ManuallyDrop, ptr::NonNull};


/// A reference counted handle to a heap allocated `T`, similar to [`Arc<T>`].
///
/// Cloning a guard is cheap and the value is dropped when the last guard to it is dropped.
/// [`Keep::read`] returns guards, and they keep the value alive even if the [`Keep<T>`]
/// is written to or dropped afterwards.
///
/// Comparisons, hashing and formatting use the guarded value. [`Guard::ptr_eq`] compares
/// the allocations.
///
/// # Examples
///
/// ```
/// use keep::Guard;
///
/// let a = Guard::new(String::from("Gwen"));
/// let b = a.clone();
///
/// assert!(a.ptr_eq(&b));
/// assert_eq!(a, Guard::new(String::from("Gwen")));
/// assert_eq!("Gwen", *b);
/// ```
///
/// [`Arc<T>`]: std::sync::Arc
/// [`Keep::read`]: crate::Keep::read
/// [`Keep<T>`]: crate::Keep
pub struct Guard<T>
{
    ptr: NonNull<HeapRc<T>>,
    _phantom: PhantomData<HeapRc<T>>,
}


impl<T> Guard<T>
{
    /// Creates a new guard to `val`.
    pub fn new(val: impl Into<Self>) -> Self
    {
        val.into()
    }

    /// Returns `true` if `self` and `other` guard the same allocation.
    ///
    /// `==` compares the guarded values instead.
    pub fn ptr_eq(&self, other: &Self) -> bool
    {
        self.ptr == other.ptr
    }

    /// Creates a [`WeakGuard<T>`] to the guarded value.
    ///
    /// # Examples
    ///
    /// ```
    /// use keep::Guard;
    ///
    /// let guard = Guard::new(39);
    /// let weak = guard.downgrade();
    /// assert_eq!(Some(39), weak.upgrade().map(|g| *g));
    ///
    /// drop(guard);
    /// assert!(weak.upgrade().is_none());
    /// ```
    pub fn downgrade(&self) -> WeakGuard<T>
    {
        // SAFETY: `self` holds a strong reference.
        unsafe { HeapRc::inc_weak(self.ptr) };

        WeakGuard {
            ptr: self.ptr,
            _phantom: PhantomData,
        }
    }

    /// Creates a guard that takes over one strong reference of `ptr`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a live `HeapRc<T>` and the caller must own the transferred reference.
    #[inline]
    pub(crate) unsafe fn from_raw(ptr: NonNull<HeapRc<T>>) -> Self
    {
        Self {
            ptr,
            _phantom: PhantomData,
        }
    }

    /// Creates a guard by adding a strong reference to `ptr`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a live `HeapRc<T>` whose strong count can not reach zero concurrently.
    #[inline]
    pub(crate) unsafe fn from_raw_inc(ptr: NonNull<HeapRc<T>>) -> Self
    {
        unsafe {
            HeapRc::inc(ptr);
            Self::from_raw(ptr)
        }
    }

    /// Consumes the guard and returns its pointer, which still owns the strong reference.
    #[inline]
    pub(crate) fn into_raw(self) -> NonNull<HeapRc<T>>
    {
        ManuallyDrop::new(self).ptr
    }

    /// Returns the pointer without affecting the reference count.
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
        // SAFETY: `alloc` returns a fresh allocation with one strong reference.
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


// Same rules as `Arc<T>`: `T` is shared between threads and may be dropped on any of them.
unsafe impl<T: Send + Sync> Send for Guard<T> {}
unsafe impl<T: Send + Sync> Sync for Guard<T> {}


/// A weak handle to a value of a [`Guard<T>`], similar to [`Weak<T>`].
///
/// A weak guard does not keep the value alive, which makes it useful to break reference cycles.
/// [`WeakGuard::upgrade`] returns a guard as long as another guard to the value exists.
/// Weak guards are created by [`Guard::downgrade`].
///
/// [`Weak<T>`]: std::sync::Weak
pub struct WeakGuard<T>
{
    ptr: NonNull<HeapRc<T>>,
    _phantom: PhantomData<HeapRc<T>>,
}


impl<T> WeakGuard<T>
{
    /// Returns a [`Guard<T>`] to the value, or `None` if the value was already dropped.
    pub fn upgrade(&self) -> Option<Guard<T>>
    {
        // SAFETY: `self` holds a weak reference. A successful `try_inc` transfers the new
        // strong reference to the guard.
        unsafe { HeapRc::try_inc(self.ptr).then(|| Guard::from_raw(self.ptr)) }
    }

    /// Returns `true` if `self` and `other` point to the same allocation.
    pub fn ptr_eq(&self, other: &Self) -> bool
    {
        self.ptr == other.ptr
    }
}


impl<T> Clone for WeakGuard<T>
{
    fn clone(&self) -> Self
    {
        // SAFETY: `self` holds a weak reference.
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
