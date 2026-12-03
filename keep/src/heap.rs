use std::{
    mem::ManuallyDrop,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering, fence},
};


/// A heap allocated `T` with a strong and a weak reference count, using the same scheme as `Arc<T>`.
///
/// `data` is dropped when `strong` reaches zero. `weak` counts the weak references plus one
/// for all strong references together, and the allocation is freed when it reaches zero.
pub(crate) struct HeapRc<T>
{
    strong: AtomicUsize,
    weak: AtomicUsize,
    data: ManuallyDrop<T>,
}


const MAX_REFCOUNT: usize = isize::MAX as usize;


impl<T> HeapRc<T>
{
    /// Moves `data` to the heap and returns it with one strong reference.
    pub(crate) fn alloc(data: T) -> NonNull<Self>
    {
        let boxed = Box::new(Self {
            strong: AtomicUsize::new(1),
            weak: AtomicUsize::new(1),
            data: ManuallyDrop::new(data),
        });

        NonNull::from(Box::leak(boxed))
    }

    /// Returns the data. Must only be used while the caller holds a strong reference.
    #[inline]
    pub(crate) fn data(&self) -> &T
    {
        &self.data
    }

    /// Increments the strong count.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a live `HeapRc<T>` whose strong count can not reach zero concurrently.
    /// Every call must be matched by a call to [`HeapRc::dec`].
    #[inline]
    pub(crate) unsafe fn inc(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }
            .strong
            .fetch_add(1, Ordering::Relaxed)
            >= MAX_REFCOUNT
        {
            std::process::abort();
        }
    }

    /// Decrements the strong count and drops the data if it was the last strong reference.
    ///
    /// # Safety
    ///
    /// The caller must own one strong reference to `ptr` and must not use it afterwards.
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

        fence(Ordering::Acquire);

        // SAFETY: the strong count is zero and can not be raised again by `try_inc`.
        unsafe {
            ManuallyDrop::drop(&mut (*ptr.as_ptr()).data);
            Self::dec_weak(ptr);
        }
    }

    /// Increments the weak count.
    ///
    /// # Safety
    ///
    /// The caller must hold a strong or weak reference to `ptr`.
    #[inline]
    pub(crate) unsafe fn inc_weak(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }.weak.fetch_add(1, Ordering::Relaxed) >= MAX_REFCOUNT
        {
            std::process::abort();
        }
    }

    /// Decrements the weak count and frees the allocation if it reaches zero.
    ///
    /// # Safety
    ///
    /// The caller must own one weak reference to `ptr` and must not use it afterwards.
    #[inline]
    pub(crate) unsafe fn dec_weak(ptr: NonNull<Self>)
    {
        if unsafe { ptr.as_ref() }.weak.fetch_sub(1, Ordering::Release) == 1
        {
            fence(Ordering::Acquire);
            drop(unsafe { Box::from_raw(ptr.as_ptr()) });
        }
    }

    /// Adds a strong reference if the data was not dropped yet and returns whether it did.
    ///
    /// # Safety
    ///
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

            // Acquire pairs with the Release in `dec`.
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
