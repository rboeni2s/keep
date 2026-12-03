use crossbeam_epoch::{Atomic, Guard as Pin, Shared};
use keep::Guard;
use std::{
    borrow::Borrow,
    sync::{Mutex, MutexGuard, atomic::Ordering},
};


/// Tag of a bucket head that was moved to the next (bigger) table during a resize.
///
/// A moved bucket is empty, its entries have to be looked up in `Table::next`.
pub(crate) const MOVED: usize = 1;


/// A single entry of the map.
///
/// Nodes are immutable once they were published. Updating an entry replaces its node.
pub(crate) struct Node<K, V>
{
    pub hash: u64,
    pub key: Guard<K>,
    pub value: Guard<V>,
    pub next: Atomic<Node<K, V>>,
}


/// A bucket is a linked list of nodes.
///
/// * Readers traverse the list without locking (protected by an epoch pin).
/// * Writers modify the list only while holding `lock`.
pub(crate) struct Bucket<K, V>
{
    pub head: Atomic<Node<K, V>>,
    lock: Mutex<()>,
}


impl<K, V> Bucket<K, V>
{
    /// Locks the bucket for writing
    pub fn lock(&self) -> MutexGuard<'_, ()>
    {
        // The lock protects no data itself, so a poisoned lock can be used as usual:
        // writers only change the list through single atomic stores.
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
}


pub(crate) struct Table<K, V>
{
    buckets: Box<[Bucket<K, V>]>,

    /// The table this table is being resized into. Set before the first bucket is moved.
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

    /// Returns the table moved buckets of this table can be found in.
    ///
    /// # Safety
    /// Must only be called after observing a moved bucket of this table (with `Acquire`).
    #[inline]
    pub unsafe fn next<'g>(&self, pin: &'g Pin) -> &'g Table<K, V>
    {
        unsafe { self.next.load(Ordering::Acquire, pin).deref() }
    }
}


/// Searches `key` in the bucket list starting at `head`.
pub(crate) fn find_in_list<'g, K, V, Q>(
    mut current: Shared<'g, Node<K, V>>,
    hash: u64,
    key: &Q,
    pin: &'g Pin,
) -> Option<&'g Node<K, V>>
where
    K: Borrow<Q>,
    Q: Eq + ?Sized,
{
    // SAFETY: nodes reachable while pinned are only freed deferred
    while let Some(node) = unsafe { current.as_ref() }
    {
        if node.hash == hash && (*node.key).borrow() == key
        {
            return Some(node);
        }

        current = node.next.load(Ordering::Acquire, pin);
    }

    None
}
