//! `plugmap` provides [`PlugMap`], a concurrent hash map optimized for reading.
//!
//! * Reads (`get`, `contains_key`, iteration) never block and never take a lock.
//! * Writers lock a single bucket, so writes to different buckets run in parallel.
//! * Keys and values are stored as [`keep::Guard`]s: `get` returns a guard that stays valid
//!   even if the entry is replaced or removed afterwards.
//! * The map grows automatically, but never shrinks.
//!
//! ```
//! use plugmap::PlugMap;
//!
//! let users = PlugMap::new();
//! users.insert(1, String::from("Gwen"));
//!
//! let gwen = users.get(&1).unwrap();
//! users.insert(1, String::from("Fleur"));
//!
//! assert_eq!("Gwen", *gwen); // the old value is still valid
//! assert_eq!("Fleur", *users.get(&1).unwrap());
//!
//! // Clones of a map share the entries
//! let clone = users.clone();
//! std::thread::spawn(move || clone.insert(2, String::from("Chogath"))).join().unwrap();
//! assert_eq!(2, users.len());
//! ```


mod iter;
mod map;
mod table;


pub use iter::Iter;
pub use map::PlugMap;
