//! Stress tests for races between readers and writers of a `Keep<T>`.
//!
//! Reclamation bugs show up as crashes, corrupted or leaked values. AddressSanitizer
//! detects them much more reliably:
//!
//! ```bash
//! RUSTFLAGS="-Zsanitizer=address" cargo test -p keep --target x86_64-unknown-linux-gnu --test test_mt
//! ```

use keep::prelude::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicIsize, Ordering},
    },
    thread,
};


const ITERATIONS: usize = 20_000;
const THREADS: usize = 8;


/// Counts its live instances and detects being accessed after it was dropped.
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

    fn check(&self) -> usize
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
        self.check();
        self.magic = 0;
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}


/// Drives the delayed reclamation until all values were dropped and panics if they never are.
fn assert_all_reclaimed(live: &AtomicIsize)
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
        "{} values were never reclaimed (leak)",
        live.load(Ordering::SeqCst)
    );
}


#[test]
fn concurrent_read_write()
{
    let live = Arc::new(AtomicIsize::new(0));
    let keep = Keep::new(Tracked::new(0, &live));

    thread::scope(|s| {
        for t in 0..THREADS
        {
            let keep = &keep;
            let live = &live;

            s.spawn(move || {
                for i in 0..ITERATIONS
                {
                    if t % 2 == 0
                    {
                        keep.write(Tracked::new(i, live));
                    }
                    else
                    {
                        let guard = keep.read();
                        assert!(guard.check() < ITERATIONS);
                    }
                }
            });
        }
    });

    drop(keep);
    assert_all_reclaimed(&live);
}


#[test]
fn concurrent_swap()
{
    let live = Arc::new(AtomicIsize::new(0));
    let keep = Keep::new(Tracked::new(0, &live));

    thread::scope(|s| {
        for _ in 0..THREADS
        {
            let keep = &keep;
            let live = &live;

            s.spawn(move || {
                for i in 0..ITERATIONS
                {
                    let old = keep.swap(Tracked::new(i, live));
                    assert!(old.check() < ITERATIONS);
                    assert!(keep.read().check() < ITERATIONS);
                }
            });
        }
    });

    drop(keep);
    assert_all_reclaimed(&live);
}


/// Loses increments if `cas` is not linearizable.
#[test]
fn cas_counter_is_exact()
{
    let live = Arc::new(AtomicIsize::new(0));
    let keep = Keep::new(Tracked::new(0, &live));

    thread::scope(|s| {
        for _ in 0..THREADS
        {
            let keep = &keep;
            let live = &live;

            s.spawn(move || {
                for _ in 0..ITERATIONS
                {
                    let mut current = keep.read();

                    loop
                    {
                        let next = Tracked::new(current.check() + 1, live);

                        match keep.cas(&current, next)
                        {
                            Ok(old) =>
                            {
                                assert!(old.ptr_eq(&current));
                                break;
                            }
                            Err(actual) => current = actual,
                        }
                    }
                }
            });
        }
    });

    assert_eq!(THREADS * ITERATIONS, keep.read().check());
    drop(keep);
    assert_all_reclaimed(&live);
}


/// Writes are visible through all clones and clones can be dropped concurrently.
#[test]
fn shared_handles()
{
    let live = Arc::new(AtomicIsize::new(0));
    let keep = Keep::new(Tracked::new(0, &live));

    let handles = (0..THREADS)
        .map(|t| {
            let keep = keep.clone();
            let live = live.clone();

            thread::spawn(move || {
                for i in 0..ITERATIONS
                {
                    if i % 2 == t % 2
                    {
                        keep.write(Tracked::new(i, &live));
                    }
                    else
                    {
                        assert!(keep.read().check() < ITERATIONS);
                    }
                }
            })
        })
        .collect::<Vec<_>>();

    for handle in handles
    {
        handle.join().unwrap();
    }

    keep.write(Tracked::new(ITERATIONS + 1, &live));
    assert_eq!(ITERATIONS + 1, keep.read().check());

    drop(keep);
    assert_all_reclaimed(&live);
}


/// Guards stay valid after the value was replaced and the keep was dropped.
#[test]
fn guards_outlive_writes()
{
    let live = Arc::new(AtomicIsize::new(0));
    let keep = Keep::new(Tracked::new(0, &live));

    let guards = (0..ITERATIONS)
        .map(|i| {
            let guard = keep.read();
            keep.write(Tracked::new(i + 1, &live));
            guard
        })
        .collect::<Vec<_>>();

    drop(keep);

    thread::scope(|s| {
        for chunk in guards.chunks(ITERATIONS / THREADS)
        {
            s.spawn(move || {
                for guard in chunk
                {
                    assert!(guard.check() < ITERATIONS);
                }
            });
        }
    });

    drop(guards);
    assert_all_reclaimed(&live);
}
