use std::{
    mem::ManuallyDrop,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering, fence},
};


/// A heap allocated `T` together with atomic counts of its owners (same scheme as `Arc<T>`).
///
/// * `strong` counts the `Guard<T>`s (and `Keep<T>` cells). `data` is dropped when it reaches zero.
/// * `weak` counts the `WeakGuard<T>`s plus one for all strong references together.
///   The allocation is freed when it reaches zero.
///
/// This is the shared allocation behind every `Guard<T>`. It is an internal type:
/// all reference counting goes through `Guard<T>`, `WeakGuard<T>` and `Keep<T>`.
pub(crate) struct HeapRc<T>
{
    strong: AtomicUsize,
    weak: AtomicUsize,
    data: ManuallyDrop<T>,
}


/// Abort instead of overflowing a reference count (same as `Arc`)
const MAX_REFCOUNT: usize = isize::MAX as usize;


impl<T> HeapRc<T>
{
    /// Moves `data` to the heap. The returned allocation has one strong reference.
    pub(crate) fn alloc(data: T) -> NonNull<Self>
    {
        let boxed = Box::new(Self {
            strong: AtomicUsize::new(1),
            weak: AtomicUsize::new(1),
            data: ManuallyDrop::new(data),
        });

        NonNull::from(Box::leak(boxed))
    }

    /// Must only be used while the caller holds a strong reference.
    #[inline]
    pub(crate) fn data(&self) -> &T
    {
        &self.data
    }

    /// Increments the strong count of `ptr`.
    ///
    /// # Safety
    /// * `ptr` must point to a live `HeapRc<T>` and the caller must ensure that
    ///   the strong count can not reach zero concurrently.
    /// * Every call must eventually be matched by a call to [`HeapRc::dec`].
    #[inline]
    pub(crate) unsafe fn inc(ptr: NonNull<Self>)
    {
        // Relaxed is enough here, the caller already has access to the allocation (same as `Arc`).
        if unsafe { ptr.as_ref() }
            .strong
            .fetch_add(1, Ordering::Relaxed)
            >= MAX_REFCOUNT
        {
            std::process::abort();
        }
    }

    /// Decrements the strong count of `ptr`. Drops the data if this was the last strong reference.
    ///
    /// # Safety
    /// * `ptr` must point to a live `HeapRc<T>`.
    /// * The caller must own one strong reference and must not use it after this call.
    #[inline]
    pub(crate) unsafe fn dec(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }
            .strong
            .fetch_sub(1, Ordering::Release)
            != 1
        {
            return;
        }

        // Synchronize with all previous decrements before dropping the data.
        fence(Ordering::Acquire);

        // SAFETY: the strong count reached zero, nobody can access `data` anymore
        // (weak references can not upgrade once the count is zero).
        unsafe {
            ManuallyDrop::drop(&mut (*ptr.as_ptr()).data);
            Self::dec_weak(ptr);
        }
    }

    /// Increments the weak count of `ptr`.
    ///
    /// # Safety
    /// The caller must hold a strong or weak reference to `ptr`.
    #[inline]
    pub(crate) unsafe fn inc_weak(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }.weak.fetch_add(1, Ordering::Relaxed) >= MAX_REFCOUNT
        {
            std::process::abort();
        }
    }

    /// Decrements the weak count of `ptr` and frees the allocation if it reaches zero.
    ///
    /// # Safety
    /// The caller must own one weak reference and must not use it after this call.
    #[inline]
    pub(crate) unsafe fn dec_weak(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }.weak.fetch_sub(1, Ordering::Release) == 1
        {
            fence(Ordering::Acquire);

            // `data` is `ManuallyDrop` and was already dropped by the last strong reference
            drop(unsafe { Box::from_raw(ptr.as_ptr()) });
        }
    }

    /// Adds a strong reference if the data is still alive.
    ///
    /// # Safety
    /// The caller must hold a weak reference to `ptr`.
    #[inline]
    pub(crate) unsafe fn try_inc(ptr: NonNull<Self>) -> bool
    {
        let strong = &unsafe { ptr.as_ref() }.strong;
        let mut count = strong.load(Ordering::Relaxed);

        loop
        {
            if count == 0
            {
                return false;
            }

            if count >= MAX_REFCOUNT
            {
                std::process::abort();
            }

            // Acquire pairs with the Release in `dec`, so the data is visible to the new guard.
            match strong.compare_exchange_weak(
                count,
                count + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            {
                Ok(_) => return true,
                Err(actual) => count = actual,
            }
        }
    }
}
