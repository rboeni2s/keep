use crate::PlugMap;
use keep::prelude::*;
use std::hash::{BuildHasher, Hash};


/// An iterator over the entries of a [`PlugMap`], created by [`PlugMap::iter`].
///
/// The iterator does not lock the map and does not keep it pinned between calls to `next`.
pub struct Iter<K, V, S>
{
    map: PlugMap<K, V, S>,

    /// The number of buckets when the iteration started. The table only grows, so bucket `i`
    /// of that table corresponds to the buckets `i + n * modulus` of every newer table.
    modulus: usize,
    index: usize,
    buffer: Vec<(Guard<K>, Guard<V>)>,
}


impl<K, V, S> Iter<K, V, S>
{
    pub(crate) fn new(map: PlugMap<K, V, S>, modulus: usize) -> Self
    {
        Self {
            map,
            modulus,
            index: 0,
            buffer: Vec::new(),
        }
    }
}


impl<K, V, S> Iterator for Iter<K, V, S>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Send + Sync + 'static,
    S: BuildHasher,
{
    type Item = (Guard<K>, Guard<V>);

    fn next(&mut self) -> Option<Self::Item>
    {
        loop
        {
            if let Some(item) = self.buffer.pop()
            {
                return Some(item);
            }

            if self.index >= self.modulus
            {
                return None;
            }

            self.map
                .collect_class(self.index, self.modulus, &mut self.buffer);
            self.index += 1;
        }
    }
}
