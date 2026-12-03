//! Provides [`PlugMap`], a concurrent hash map optimized for reading.
//!
//! * Reads never block and never take a lock.
//! * Writers lock a single bucket, so writes to different buckets run in parallel.
//! * Keys and values are stored as [`Guard`]s, which stay valid after the entry was replaced
//!   or removed.
//! * The map grows automatically, but never shrinks.
//!
//! # Examples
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
//! assert_eq!("Gwen", *gwen);
//! assert_eq!("Fleur", *users.get(&1).unwrap());
//!
//! let clone = users.clone();
//! std::thread::spawn(move || clone.insert(2, String::from("Chogath"))).join().unwrap();
//! assert_eq!(2, users.len());
//! ```
//!
//! [`Guard`]: keep::Guard


mod iter;
mod map;
mod table;


pub use iter::Iter;
pub use map::PlugMap;
