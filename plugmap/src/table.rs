use crossbeam_epoch::{Atomic, Guard as Pin};
use keep::Guard;
use std::sync::{Mutex, MutexGuard, atomic::Ordering};


/// Tags the head of a bucket whose entries were moved to `Table::next` during a resize.
pub(crate) const MOVED: usize = 1;


/// An entry of the map. Nodes are immutable once published, updates replace the node.
pub(crate) struct Node<K, V>
{
    pub hash: u64,
    pub key: Guard<K>,
    pub value: Guard<V>,
    pub next: Atomic<Node<K, V>>,
}


/// A linked list of nodes. Readers traverse it while pinned, writers modify it while holding `lock`.
pub(crate) struct Bucket<K, V>
{
    pub head: Atomic<Node<K, V>>,
    lock: Mutex<()>,
}


impl<K, V> Bucket<K, V>
{
    /// Locks the bucket for writing.
    pub fn lock(&self) -> MutexGuard<'_, ()>
    {
        // Writers only change the list through single atomic stores, so poisoning is harmless.
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
}


pub(crate) struct Table<K, V>
{
    buckets: Box<[Bucket<K, V>]>,

    /// The table this table is resized into. Set before the first bucket is moved.
    pub next: Atomic<Table<K, V>>,
}


impl<K, V> Table<K, V>
{
    /// Creates a table with `capacity` buckets. `capacity` must be a power of two.
    pub fn new(capacity: usize) -> Self
    {
        debug_assert!(capacity.is_power_of_two());

        let buckets = (0..capacity)
            .map(|_| {
                Bucket {
                    head: Atomic::null(),
                    lock: Mutex::new(()),
                }
            })
            .collect();

        Self {
            buckets,
            next: Atomic::null(),
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize
    {
        self.buckets.len()
    }

    #[inline]
    pub fn bucket(&self, hash: u64) -> &Bucket<K, V>
    {
        &self.buckets[hash as usize & (self.capacity() - 1)]
    }

    #[inline]
    pub fn bucket_at(&self, index: usize) -> &Bucket<K, V>
    {
        &self.buckets[index]
    }

    #[inline]
    pub fn buckets(&self) -> &[Bucket<K, V>]
    {
        &self.buckets
    }

    /// Returns the table the moved buckets of this table are in.
    ///
    /// # Safety
    ///
    /// Must only be called after observing a moved bucket of this table with `Acquire`.
    #[inline]
    pub unsafe fn next<'g>(&self, pin: &'g Pin) -> &'g Table<K, V>
    {
        unsafe { self.next.load(Ordering::Acquire, pin).deref() }
    }
}
