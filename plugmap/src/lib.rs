//! `plugmap` provides [`PlugMap`], a concurrent hash map optimized for reading.


mod iter;
mod map;
mod table;


pub use iter::Iter;
pub use map::PlugMap;
