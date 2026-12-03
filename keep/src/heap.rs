use std::{
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering, fence},
};


/// A heap allocated `T` together with an atomic count of all of its owners.
///
/// This is the shared allocation behind every `Guard<T>`. It is an internal type:
/// all reference counting goes through `Guard<T>` and `Keep<T>`.
///
/// `repr(C)` keeps `ref_count` at offset 0 and `data` right behind it for every `T`.
/// plug's `Registry::get` currently relies on this layout.
#[repr(C)]
pub(crate) struct HeapRc<T>
{
    ref_count: AtomicUsize,
    data: T,
}


impl<T> HeapRc<T>
{
    /// Moves `data` to the heap. The returned allocation has a reference count of 1.
    pub(crate) fn alloc(data: T) -> NonNull<Self>
    {
        let boxed = Box::new(Self {
            ref_count: AtomicUsize::new(1),
            data,
        });

        NonNull::from(Box::leak(boxed))
    }

    #[inline]
    pub(crate) fn data(&self) -> &T
    {
        &self.data
    }

    /// Increments the reference count of `ptr`.
    ///
    /// # Safety
    /// * `ptr` must point to a live `HeapRc<T>`, i.e. the caller must ensure that
    ///   the reference count can not reach zero concurrently.
    /// * Every call must eventually be matched by a call to [`HeapRc::dec`].
    #[inline]
    pub(crate) unsafe fn inc(ptr: NonNull<Self>)
    {
        // Relaxed is enough here, the caller already has access to the allocation (same as `Arc`).
        let old = unsafe { ptr.as_ref() }
            .ref_count
            .fetch_add(1, Ordering::Relaxed);

        if old >= isize::MAX as usize
        {
            std::process::abort();
        }
    }

    /// Decrements the reference count of `ptr` and frees it if this was the last reference.
    ///
    /// # Safety
    /// * `ptr` must point to a live `HeapRc<T>`.
    /// * The caller must own one reference and must not use `ptr` after this call.
    #[inline]
    pub(crate) unsafe fn dec(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }
            .ref_count
            .fetch_sub(1, Ordering::Release)
            == 1
        {
            // Synchronize with all previous decrements before dropping the data.
            fence(Ordering::Acquire);
            drop(unsafe { Box::from_raw(ptr.as_ptr()) });
        }
    }
}
