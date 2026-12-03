#![allow(dead_code)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};


pub struct Drops(Arc<AtomicUsize>);
impl Drops
{
    pub fn can_access(&self) -> ()
    {
        ()
    }
}

impl Drop for Drops
{
    fn drop(&mut self)
    {
        self.0.fetch_sub(1, Ordering::Release);
    }
}


#[derive(Default)]
pub struct DropChecker(Arc<AtomicUsize>);
impl DropChecker
{
    pub fn new() -> Self
    {
        Self::default()
    }

    pub fn drops(&self) -> Drops
    {
        self.0.fetch_add(1, Ordering::Release);
        Drops(self.0.clone())
    }

    pub fn check(&self) -> usize
    {
        self.0.load(Ordering::Acquire)
    }

    /// Drives the delayed reclamation until `expected` values are alive (or gives up).
    pub fn eventually(&self, expected: usize) -> usize
    {
        for _ in 0..100_000
        {
            if self.check() == expected
            {
                break;
            }

            keep::flush();
            std::thread::yield_now();
        }

        self.check()
    }
}
