//! Tests for `PlugMap`.
//!
//! The concurrent tests are most effective under AddressSanitizer:
//!
//! ```bash
//! RUSTFLAGS="-Zsanitizer=address" cargo test -p plugmap --target x86_64-unknown-linux-gnu --test map
//! ```

use plugmap::PlugMap;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicIsize, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};


/// A value that tracks how many instances of it are alive
/// and detects being accessed after it was dropped.
#[derive(Debug)]
struct Tracked
{
    magic: u64,
    value: usize,
    live: Arc<AtomicIsize>,
}


impl Tracked
{
    const MAGIC: u64 = 0x5EED_CAFE_F00D_BEEF;

    fn new(value: usize, live: &Arc<AtomicIsize>) -> Self
    {
        live.fetch_add(1, Ordering::SeqCst);
        Self {
            magic: Self::MAGIC,
            value,
            live: live.clone(),
        }
    }

    fn get(&self) -> usize
    {
        assert_eq!(
            Self::MAGIC,
            self.magic,
            "accessed a value that was already freed"
        );
        self.value
    }
}


impl Drop for Tracked
{
    fn drop(&mut self)
    {
        self.get();
        self.magic = 0;
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}


/// Waits until all values were dropped (removed values are reclaimed with a delay)
fn assert_all_dropped(live: &AtomicIsize)
{
    for _ in 0..100_000
    {
        if live.load(Ordering::SeqCst) == 0
        {
            return;
        }

        keep::flush();
        thread::yield_now();
    }

    panic!(
        "{} values were never dropped (leak)",
        live.load(Ordering::SeqCst)
    );
}


#[test]
fn look_and_feel()
{
    let map = PlugMap::<usize, &str>::new();

    assert!(map.get(&39).is_none());
    assert!(map.is_empty());

    assert!(map.insert(39, "Briar").is_none());
    assert_eq!(Some("Briar"), map.get(&39).map(|v| *v));
    assert!(map.contains_key(&39));

    assert_eq!("Briar", *map.insert(39, "Miku").unwrap());
    assert_eq!(Some("Miku"), map.get(&39).map(|v| *v));
    assert_eq!(1, map.len());
}


#[test]
fn remove()
{
    let map = PlugMap::<u32, &str>::new();

    assert!(map.remove(&39).is_none());
    map.insert(39, "Briar");
    assert_eq!(Some("Briar"), map.remove(&39).map(|g| *g));
    assert!(map.remove(&39).is_none());
    assert!(map.get(&39).is_none());
    assert!(map.insert(39, "Other").is_none());
    assert_eq!(Some("Other"), map.remove(&39).map(|g| *g));
    assert!(map.remove(&39).is_none());
    assert!(map.is_empty());
}


#[test]
fn borrowed_keys()
{
    let map = PlugMap::<String, usize>::new();
    map.insert("Gwen".to_string(), 39);

    assert_eq!(Some(39), map.get("Gwen").map(|v| *v));
    assert!(map.contains_key("Gwen"));
    assert_eq!(Some(39), map.remove("Gwen").map(|v| *v));
}


#[test]
fn guards_survive_remove_and_replace()
{
    let map = PlugMap::<u32, String>::new();
    map.insert(1, "first".to_string());

    let first = map.get(&1).unwrap();
    map.insert(1, "second".to_string());
    let second = map.remove(&1).unwrap();

    assert_eq!("first", first.as_str());
    assert_eq!("second", second.as_str());
}


#[test]
fn many_entries_grow_the_map()
{
    const N: usize = 200_000;

    let map = PlugMap::new();
    let start = Instant::now();

    for i in 0..N
    {
        assert!(map.insert(i, i.to_string()).is_none());
    }

    assert_eq!(N, map.len());

    for i in 0..N
    {
        assert_eq!(i.to_string(), *map.get(&i).unwrap());
    }

    for i in (0..N).step_by(2)
    {
        assert_eq!(i.to_string(), *map.remove(&i).unwrap());
    }

    assert_eq!(N / 2, map.len());

    for i in 0..N
    {
        assert_eq!(i % 2 == 1, map.contains_key(&i), "key {i}");
    }

    // The old implementation needed ~12s for 40.000 entries. Generous bound for debug builds.
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "map is too slow: {:?}",
        start.elapsed()
    );
}


#[test]
fn with_capacity()
{
    let map = PlugMap::with_capacity(1000);

    for i in 0..1000
    {
        map.insert(i, i);
    }

    assert_eq!(1000, map.len());
}


#[test]
fn iteration()
{
    let map = PlugMap::new();

    for i in 0..1000
    {
        map.insert(i, i * 2);
    }

    let entries = map.iter().map(|(k, v)| (*k, *v)).collect::<HashMap<_, _>>();

    assert_eq!(1000, entries.len());
    assert!(entries.iter().all(|(k, v)| *v == k * 2));

    assert_eq!(1000, map.keys().map(|k| *k).collect::<HashSet<_>>().len());
    assert_eq!(
        (0..1000).map(|i| i * 2).sum::<usize>(),
        map.values().map(|v| *v).sum()
    );
    assert_eq!(1000, (&map).into_iter().count());
}


#[test]
fn clones_share_the_map()
{
    let map = PlugMap::new();
    let other = map.clone();

    map.insert(1, 1);
    assert_eq!(Some(1), other.get(&1).map(|v| *v));
}


#[test]
fn drop_frees_everything()
{
    let live = Arc::new(AtomicIsize::new(0));
    let map = PlugMap::new();

    for i in 0..10_000
    {
        map.insert(i, Tracked::new(i, &live));
    }

    // replaced and removed values
    for i in 0..5_000
    {
        map.insert(i, Tracked::new(i, &live));
        map.remove(&(i + 5_000));
    }

    drop(map);
    assert_all_dropped(&live);
}


/// Every thread works on its own key range (insert, update, remove) and checks that it always
/// reads its own writes, while reader threads look up a set of keys that are never removed.
/// The map grows several times during the test.
#[test]
fn concurrent_mixed_operations()
{
    const WRITERS: usize = 4;
    const READERS: usize = 4;
    const KEYS: usize = 20_000;
    const STABLE: usize = 1_000;

    let live = Arc::new(AtomicIsize::new(0));
    let map = PlugMap::new();

    // Keys that are never removed or changed: readers must always find them, even while growing
    for k in 0..STABLE
    {
        map.insert(usize::MAX - k, Tracked::new(k, &live));
    }

    let writers_done = AtomicUsize::new(0);

    let models = thread::scope(|s| {
        for _ in 0..READERS
        {
            let map = &map;
            let writers_done = &writers_done;

            s.spawn(move || {
                while writers_done.load(Ordering::Acquire) < WRITERS
                {
                    for k in 0..STABLE
                    {
                        let value = map.get(&(usize::MAX - k)).expect("stable key went missing");
                        assert_eq!(k, value.get());
                    }
                }
            });
        }

        let writers = (0..WRITERS)
            .map(|w| {
                let map = &map;
                let live = &live;
                let writers_done = &writers_done;

                s.spawn(move || {
                    let mut model = HashMap::new();

                    for i in 0..KEYS
                    {
                        let key = w * KEYS + i;

                        map.insert(key, Tracked::new(i, live));
                        model.insert(key, i);
                        assert_eq!(i, map.get(&key).unwrap().get());

                        // update every third key
                        if i % 3 == 0
                        {
                            let old = map.insert(key, Tracked::new(i + 1, live));
                            assert_eq!(i, old.unwrap().get());
                            model.insert(key, i + 1);
                        }

                        // remove every fifth key
                        if i % 5 == 0
                        {
                            let removed = map.remove(&key).expect("own key went missing");
                            assert_eq!(model.remove(&key).unwrap(), removed.get());
                            assert!(map.get(&key).is_none());
                        }
                    }

                    writers_done.fetch_add(1, Ordering::Release);
                    model
                })
            })
            .collect::<Vec<_>>();

        writers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });

    // Compare the final state with the merged models
    let expected = models.into_iter().flatten().collect::<HashMap<_, _>>();
    assert_eq!(expected.len() + STABLE, map.len());

    for (key, value) in &expected
    {
        assert_eq!(*value, map.get(key).unwrap().get());
    }

    let iterated = map
        .iter()
        .map(|(k, v)| (*k, v.get()))
        .collect::<HashMap<_, _>>();
    assert_eq!(map.len(), iterated.len());

    drop(iterated);
    drop(map);
    assert_all_dropped(&live);
}


/// Several threads insert into the same key range concurrently:
/// for every key exactly one insert must report "new".
#[test]
fn concurrent_inserts_of_same_keys()
{
    const THREADS: usize = 8;
    const KEYS: usize = 10_000;

    let map = PlugMap::new();
    let new_entries = AtomicUsize::new(0);

    thread::scope(|s| {
        for t in 0..THREADS
        {
            let map = &map;
            let new_entries = &new_entries;

            s.spawn(move || {
                for k in 0..KEYS
                {
                    if map.insert(k, t).is_none()
                    {
                        new_entries.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });

    assert_eq!(KEYS, new_entries.load(Ordering::Relaxed));
    assert_eq!(KEYS, map.len());
    assert_eq!(KEYS, map.iter().count());
}


/// Iterating while other threads insert: stable entries must each be returned exactly once.
#[test]
fn iteration_during_growth()
{
    const STABLE: usize = 500;

    let map = PlugMap::new();

    for k in 0..STABLE
    {
        map.insert(k, k);
    }

    let done = AtomicUsize::new(0);

    thread::scope(|s| {
        let map = &map;
        let done = &done;

        s.spawn(move || {
            for k in STABLE..STABLE + 100_000
            {
                map.insert(k, k);
            }

            done.store(1, Ordering::Release);
        });

        while done.load(Ordering::Acquire) == 0
        {
            let mut seen = HashSet::new();

            for (k, v) in map
            {
                assert_eq!(*k, *v);
                assert!(seen.insert(*k), "key {} returned twice", *k);
            }

            assert!(
                (0..STABLE).all(|k| seen.contains(&k)),
                "a stable key was not returned"
            );
        }
    });
}


#[test]
fn debug_shows_entries()
{
    let map = PlugMap::new();
    map.insert(1, "Gwen");
    assert_eq!(r#"{1: "Gwen"}"#, format!("{map:?}"));
}
