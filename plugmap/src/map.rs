use crate::{
    iter::Iter,
    table::{Bucket, MOVED, Node, Table, find_in_list},
};
use crossbeam_epoch::{self as epoch, Atomic, Guard as Pin, Owned, Shared};
use keep::prelude::*;
use std::{
    borrow::Borrow,
    hash::{BuildHasher, Hash, RandomState},
    sync::{
        Mutex,
        MutexGuard,
        TryLockError,
        atomic::{AtomicUsize, Ordering},
    },
};


/// A concurrent hash map optimized for reading.
///
/// * Reads (`get`, `contains_key`, iteration) never lock and never wait for writers.
/// * Writes (`insert`, `remove`) lock the single bucket they modify, so writes to
///   different buckets run in parallel.
/// * The map grows automatically (it never shrinks). Growing moves one bucket at a time,
///   reads and writes keep working while the map is growing.
///
/// Values are handed out as `Guard<V>`, which stay valid even if the entry is removed or replaced.
///
/// Cloning a `PlugMap` creates another handle to the *same* map.
pub struct PlugMap<K, V, S = RandomState>
{
    inner: Guard<Inner<K, V, S>>,
}


struct Inner<K, V, S>
{
    table: Atomic<Table<K, V>>,
    len: AtomicUsize,
    resize_lock: Mutex<()>,
    hasher: S,
}


impl<K, V, S> PlugMap<K, V, S>
{
    /// The default capacity of a map is `2^DEFAULT_SIZE` buckets.
    pub const DEFAULT_SIZE: usize = 4;

    /// Returns the number of entries in the map.
    ///
    /// If the map is modified concurrently this is only a snapshot.
    pub fn len(&self) -> usize
    {
        self.inner.len.load(Ordering::Acquire)
    }

    /// Returns true if the map contains no entries
    pub fn is_empty(&self) -> bool
    {
        self.len() == 0
    }
}


impl<K, V, S> PlugMap<K, V, S>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
    S: BuildHasher,
{
    /// Creates a new PlugMap with a capacity of `2^size` buckets and a `BuildHasher` provided by the caller.
    pub fn new_with_hasher(size: usize, hasher: S) -> Self
    {
        Self::with_buckets(1 << size.max(Self::DEFAULT_SIZE), hasher)
    }

    /// Creates a new PlugMap that can hold at least `capacity` entries without growing.
    pub fn with_capacity_and_hasher(capacity: usize, hasher: S) -> Self
    {
        let buckets = (capacity.saturating_mul(4) / 3 + 1)
            .next_power_of_two()
            .max(1 << Self::DEFAULT_SIZE);

        Self::with_buckets(buckets, hasher)
    }

    fn with_buckets(buckets: usize, hasher: S) -> Self
    {
        Self {
            inner: Guard::new(Inner {
                table: Atomic::new(Table::new(buckets)),
                len: AtomicUsize::new(0),
                resize_lock: Mutex::new(()),
                hasher,
            }),
        }
    }

    /// Returns the value associated with `key`, or `None` if no such value exists.
    pub fn get<Q>(&self, key: &Q) -> Option<Guard<V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let pin = epoch::pin();
        self.find(key, &pin).map(|node| node.value.clone())
    }

    /// Returns true if the map contains a value for `key`
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let pin = epoch::pin();
        self.find(key, &pin).is_some()
    }

    /// Inserts a new key-value pair into the map or updates an existing one.
    ///
    /// Returns the old value if `key` was already present. In that case the
    /// key already stored in the map is kept and `key` is dropped.
    pub fn insert(&self, key: K, val: impl Into<Guard<V>>) -> Option<Guard<V>>
    {
        let value = val.into();
        let hash = self.hash(&key);
        let pin = epoch::pin();

        let (bucket, lock, head) = self.lock_bucket(hash, &pin);

        // Update an existing entry by replacing its node
        let mut link = &bucket.head;
        let mut current = head;

        while let Some(node) = unsafe { current.as_ref() }
        {
            if node.hash == hash && *node.key == key
            {
                let replacement = Owned::new(Node {
                    hash,
                    key: node.key.clone(),
                    value,
                    next: Atomic::from(node.next.load(Ordering::Acquire, &pin)),
                });

                link.store(replacement, Ordering::Release);
                let old = node.value.clone();

                // SAFETY: the node is unlinked, readers that still see it are pinned
                unsafe { pin.defer_destroy(current) };
                return Some(old);
            }

            link = &node.next;
            current = node.next.load(Ordering::Acquire, &pin);
        }

        // Insert a new entry at the head of the bucket
        let node = Owned::new(Node {
            hash,
            key: Guard::new(key),
            value,
            next: Atomic::from(head),
        });

        bucket.head.store(node, Ordering::Release);
        drop(lock);

        self.inner.len.fetch_add(1, Ordering::AcqRel);
        self.grow_if_needed(&pin);
        None
    }

    /// Removes the entry for `key` from the map and returns its value.
    pub fn remove<Q>(&self, key: &Q) -> Option<Guard<V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let hash = self.hash(key);
        let pin = epoch::pin();

        let (bucket, _lock, head) = self.lock_bucket(hash, &pin);

        let mut link = &bucket.head;
        let mut current = head;

        while let Some(node) = unsafe { current.as_ref() }
        {
            if node.hash == hash && (*node.key).borrow() == key
            {
                link.store(node.next.load(Ordering::Acquire, &pin), Ordering::Release);
                let old = node.value.clone();

                // SAFETY: the node is unlinked, readers that still see it are pinned
                unsafe { pin.defer_destroy(current) };
                self.inner.len.fetch_sub(1, Ordering::AcqRel);
                return Some(old);
            }

            link = &node.next;
            current = node.next.load(Ordering::Acquire, &pin);
        }

        None
    }

    #[inline]
    fn hash<Q: Hash + ?Sized>(&self, key: &Q) -> u64
    {
        self.inner.hasher.hash_one(key)
    }

    #[inline]
    fn current_table<'g>(&self, pin: &'g Pin) -> &'g Table<K, V>
    {
        // SAFETY: the table pointer is never null and old tables are freed deferred
        unsafe { self.inner.table.load(Ordering::Acquire, pin).deref() }
    }

    /// Finds the node of `key` without locking
    fn find<'g, Q>(&self, key: &Q, pin: &'g Pin) -> Option<&'g Node<K, V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let hash = self.hash(key);
        let mut table = self.current_table(pin);

        loop
        {
            let head = table.bucket(hash).head.load(Ordering::Acquire, pin);

            if head.tag() == MOVED
            {
                // SAFETY: a moved bucket was observed
                table = unsafe { table.next(pin) };
                continue;
            }

            return find_in_list(head, hash, key, pin);
        }
    }

    /// Locks the bucket `hash` belongs to, following moved buckets into newer tables.
    ///
    /// Returns the bucket, its lock and its head (loaded while locked).
    fn lock_bucket<'g>(
        &self,
        hash: u64,
        pin: &'g Pin,
    ) -> (&'g Bucket<K, V>, MutexGuard<'g, ()>, Shared<'g, Node<K, V>>)
    {
        let mut table = self.current_table(pin);

        loop
        {
            let bucket = table.bucket(hash);
            let lock = bucket.lock();
            let head = bucket.head.load(Ordering::Acquire, pin);

            if head.tag() != MOVED
            {
                return (bucket, lock, head);
            }

            // SAFETY: a moved bucket was observed
            table = unsafe { table.next(pin) };
        }
    }

    /// Grows the table if it is too full.
    ///
    /// Only one thread grows the table at a time. Other writers do not wait for it:
    /// they keep writing into buckets that have not been moved yet, or into the new
    /// table if their bucket was already moved.
    fn grow_if_needed(&self, pin: &Pin)
    {
        loop
        {
            let _resizing = match self.inner.resize_lock.try_lock()
            {
                Ok(lock) => lock,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),

                // Another thread is growing the table, it re-checks the size when it is done.
                Err(TryLockError::WouldBlock) => return,
            };

            let old_shared = self.inner.table.load(Ordering::Acquire, pin);
            let old = unsafe { old_shared.deref() };

            // Grow at a load factor of 75%
            let capacity = old.capacity();
            if self.len() <= (capacity >> 1) + (capacity >> 2)
            {
                return;
            }

            let new_shared = Owned::new(Table::new(capacity * 2)).into_shared(pin);
            let new = unsafe { new_shared.deref() };

            // Publish the new table before the first bucket is marked as moved
            old.next.store(new_shared, Ordering::Release);

            for bucket in old.buckets()
            {
                Self::move_bucket(bucket, new, pin);
            }

            self.inner.table.store(new_shared, Ordering::Release);

            // SAFETY: the old table is no longer reachable from the map,
            // threads that still use it are pinned. All of its buckets were moved
            // so dropping it does not free any nodes.
            unsafe { pin.defer_destroy(old_shared) };
        }
    }

    /// Copies all nodes of `bucket` into `new` and marks `bucket` as moved.
    fn move_bucket(bucket: &Bucket<K, V>, new: &Table<K, V>, pin: &Pin)
    {
        let _lock = bucket.lock();
        let head = bucket.head.load(Ordering::Acquire, pin);

        // The target buckets in `new` are only used by others once `bucket` is marked
        // as moved, so they can be filled without locking.
        let mut current = head;
        while let Some(node) = unsafe { current.as_ref() }
        {
            let target = new.bucket(node.hash);

            let copy = Owned::new(Node {
                hash: node.hash,
                key: node.key.clone(),
                value: node.value.clone(),
                next: Atomic::from(target.head.load(Ordering::Relaxed, pin)),
            });

            target.head.store(copy, Ordering::Release);
            current = node.next.load(Ordering::Acquire, pin);
        }

        bucket
            .head
            .store(Shared::null().with_tag(MOVED), Ordering::Release);

        // Free the old nodes once no reader can see them anymore
        let mut current = head;
        while let Some(node) = unsafe { current.as_ref() }
        {
            let next = node.next.load(Ordering::Acquire, pin);
            unsafe { pin.defer_destroy(current) };
            current = next;
        }
    }

    /// Returns an iterator over all entries of the map.
    ///
    /// The iterator is weakly consistent: it never returns an entry twice and returns every
    /// entry that was in the map during the whole iteration. Entries inserted or removed
    /// during the iteration may or may not be returned.
    pub fn iter(&self) -> Iter<K, V, S>
    {
        let pin = epoch::pin();
        Iter::new(self.clone(), self.current_table(&pin).capacity())
    }

    /// Returns an iterator over all keys of the map. See [`PlugMap::iter`].
    pub fn keys(&self) -> impl Iterator<Item = Guard<K>> + use<K, V, S>
    {
        self.iter().map(|(key, _)| key)
    }

    /// Returns an iterator over all values of the map. See [`PlugMap::iter`].
    pub fn values(&self) -> impl Iterator<Item = Guard<V>> + use<K, V, S>
    {
        self.iter().map(|(_, value)| value)
    }

    /// Collects all entries whose bucket index in a table of `modulus` buckets is `class`.
    ///
    /// Used by the iterator: entries of one bucket of the table that existed when the
    /// iteration started are always in the buckets `class + n * modulus` of newer tables.
    pub(crate) fn collect_class(
        &self,
        class: usize,
        modulus: usize,
        out: &mut Vec<(Guard<K>, Guard<V>)>,
    )
    {
        let pin = epoch::pin();
        Self::collect_in(self.current_table(&pin), class, modulus, out, &pin);
    }

    fn collect_in(
        table: &Table<K, V>,
        class: usize,
        modulus: usize,
        out: &mut Vec<(Guard<K>, Guard<V>)>,
        pin: &Pin,
    )
    {
        for index in (class..table.capacity()).step_by(modulus)
        {
            let head = table.bucket_at(index).head.load(Ordering::Acquire, pin);

            if head.tag() == MOVED
            {
                // SAFETY: a moved bucket was observed
                let next = unsafe { table.next(pin) };
                Self::collect_in(next, index, table.capacity(), out, pin);
                continue;
            }

            let mut current = head;
            while let Some(node) = unsafe { current.as_ref() }
            {
                out.push((node.key.clone(), node.value.clone()));
                current = node.next.load(Ordering::Acquire, pin);
            }
        }
    }
}


impl<K, V> PlugMap<K, V, RandomState>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
{
    /// Creates an empty map
    pub fn new() -> Self
    {
        Self::new_with_hasher(Self::DEFAULT_SIZE, RandomState::new())
    }

    /// Creates an empty map that can hold at least `capacity` entries without growing.
    pub fn with_capacity(capacity: usize) -> Self
    {
        Self::with_capacity_and_hasher(capacity, RandomState::new())
    }
}


impl<K, V, S> Clone for PlugMap<K, V, S>
{
    /// Creates another handle to the same map
    fn clone(&self) -> Self
    {
        Self {
            inner: self.inner.clone(),
        }
    }
}


impl<K, V> Default for PlugMap<K, V, RandomState>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
{
    fn default() -> Self
    {
        Self::new()
    }
}


impl<K, V, S> IntoIterator for &PlugMap<K, V, S>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
    S: BuildHasher,
{
    type Item = (Guard<K>, Guard<V>);
    type IntoIter = Iter<K, V, S>;

    fn into_iter(self) -> Self::IntoIter
    {
        self.iter()
    }
}


impl<K, V, S> IntoIterator for PlugMap<K, V, S>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
    S: BuildHasher,
{
    type Item = (Guard<K>, Guard<V>);
    type IntoIter = Iter<K, V, S>;

    fn into_iter(self) -> Self::IntoIter
    {
        self.iter()
    }
}


impl<K, V, S> std::fmt::Debug for PlugMap<K, V, S>
where
    K: Hash + Eq + Send + Sync + std::fmt::Debug + 'static,
    V: Send + Sync + std::fmt::Debug + 'static,
    S: BuildHasher,
{
    /// Shows a snapshot of the entries (in no particular order)
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_map().entries(self.iter()).finish()
    }
}


impl<K, V, S> Drop for Inner<K, V, S>
{
    fn drop(&mut self)
    {
        // The last handle is gone, so no other thread can access the map anymore.
        // A resize can not be in progress either (it runs while holding a handle).
        unsafe {
            let pin = epoch::unprotected();
            let table = self.table.load(Ordering::Acquire, pin);

            for bucket in table.deref().buckets()
            {
                let mut current = bucket.head.load(Ordering::Acquire, pin).with_tag(0);

                // Iterative, so long lists can not overflow the stack
                while !current.is_null()
                {
                    let node = current.into_owned();
                    current = node.next.load(Ordering::Acquire, pin);
                    drop(node);
                }
            }

            drop(table.into_owned());
        }
    }
}
