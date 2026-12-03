use crate::{layer_context::ConstructLayer, registry::Registry};
use crossbeam_queue::ArrayQueue;
use keep::prelude::*;
use std::{
    sync::{
        Condvar,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering, fence},
    },
    time::{Duration, Instant},
};


/// The number of events a subscriber can queue if no capacity is given (see [`EventEmitter::subscribe`]).
pub const DEFAULT_CAPACITY: usize = 1024;


/// The event queue of a single subscriber.
struct Queue<E>
{
    /// Bounded queue, when it is full the oldest event is dropped.
    events: ArrayQueue<Guard<E>>,

    /// Number of events dropped because the queue was full.
    missed: AtomicUsize,

    /// Set once the subscriber was dropped. Closed queues are no longer
    /// filled and are removed from the emitter's subscriber list.
    closed: AtomicBool,

    /// Set once the emitter was dropped, no more events will arrive.
    disconnected: AtomicBool,

    /// Number of threads blocked in `recv`. Emitters only notify if this is non-zero,
    /// so emitting stays lock free as long as nobody waits.
    waiters: AtomicUsize,
    lock: Mutex<()>,
    signal: Condvar,
}


impl<E> Queue<E>
{
    fn new(capacity: usize) -> Self
    {
        Self {
            events: ArrayQueue::new(capacity),
            missed: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            disconnected: AtomicBool::new(false),
            waiters: AtomicUsize::new(0),
            lock: Mutex::new(()),
            signal: Condvar::new(),
        }
    }

    #[inline]
    fn is_closed(&self) -> bool
    {
        self.closed.load(Ordering::Acquire)
    }

    /// Pushes `event`, dropping the oldest event if the queue is full
    fn push(&self, event: Guard<E>)
    {
        if self.events.force_push(event).is_some()
        {
            self.missed.fetch_add(1, Ordering::Relaxed);
        }

        self.wake();
    }

    /// Wakes all threads waiting in `recv`.
    fn wake(&self)
    {
        // Pairs with the fence in `wait`: either the waiter sees the new event / disconnect,
        // or this thread sees the waiter and notifies it.
        fence(Ordering::SeqCst);

        if self.waiters.load(Ordering::Relaxed) > 0
        {
            // Taking the lock ensures the waiter is either not yet checking the queue
            // or already waiting on the condvar, so the notification can not get lost.
            let _lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.signal.notify_all();
        }
    }

    /// Waits for an event until `deadline` (forever if `None`).
    ///
    /// Returns `None` if the deadline passed or the emitter was dropped and the queue is empty.
    fn wait(&self, deadline: Option<Instant>) -> Option<Guard<E>>
    {
        if let Some(event) = self.events.pop()
        {
            return Some(event);
        }

        self.waiters.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::SeqCst);

        let mut lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());

        let event = loop
        {
            if let Some(event) = self.events.pop()
            {
                break Some(event);
            }

            if self.disconnected.load(Ordering::Acquire)
            {
                break self.events.pop();
            }

            match deadline
            {
                None => lock = self.signal.wait(lock).unwrap_or_else(|e| e.into_inner()),

                Some(deadline) =>
                {
                    let now = Instant::now();

                    if now >= deadline
                    {
                        break None;
                    }

                    lock = self
                        .signal
                        .wait_timeout(lock, deadline - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        };

        drop(lock);
        self.waiters.fetch_sub(1, Ordering::Relaxed);
        event
    }
}


/// Sends events of type `E` to all of its subscribers.
///
/// * Every subscriber receives every event emitted after its `subscribe()` call returned.
/// * Events emitted by one thread are received in the order they were emitted.
/// * There is no limit on the number of subscribers.
/// * Each subscriber queues a limited number of events (its capacity, [`DEFAULT_CAPACITY`] by default).
///   If a subscriber's queue is full, its oldest event is dropped to make room for the new one and
///   the subscriber's missed counter is increased (see [`EventSubscriber::take_missed`]).
///
/// An emitter can be part of any registry. Layers emit events by depending on it (`Layer<EventEmitter<E>>`).
pub struct EventEmitter<E>
{
    /// Copy-on-write list of all subscriber queues.
    /// Subscribing is rare and emitting is frequent, so `emit` only has to read a snapshot.
    subscribers: Keep<Vec<Guard<Queue<E>>>>,
}


impl<E> EventEmitter<E>
where
    E: Send + Sync + 'static,
{
    /// Creates a new emitter without any subscribers
    pub fn new() -> Self
    {
        Self {
            subscribers: Keep::new(Vec::new()),
        }
    }

    /// Subscribes to this emitter.
    ///
    /// The returned subscriber receives all events emitted after this call returned
    /// and can queue up to [`DEFAULT_CAPACITY`] events.
    /// Dropping the subscriber unsubscribes it.
    pub fn subscribe(&self) -> EventSubscriber<E>
    {
        self.subscribe_with_capacity(DEFAULT_CAPACITY)
    }

    /// Subscribes to this emitter with a queue that can hold up to `capacity` events.
    ///
    /// See [`EventEmitter::subscribe`].
    ///
    /// # Panics
    /// Panics if `capacity` is zero.
    pub fn subscribe_with_capacity(&self, capacity: usize) -> EventSubscriber<E>
    {
        assert!(
            capacity > 0,
            "an event subscriber needs a capacity of at least 1"
        );

        let queue = Guard::new(Queue::new(capacity));

        self.subscribers.update(|subscribers| {
            subscribers
                .iter()
                .filter(|q| !q.is_closed())
                .cloned()
                .chain([queue.clone()])
                .collect::<Vec<_>>()
        });

        EventSubscriber { queue }
    }

    /// Sends `event` to all subscribers
    pub fn emit(&self, event: E)
    {
        let event = Guard::new(event);
        let subscribers = self.subscribers.read();
        let mut found_closed = false;

        for queue in subscribers.iter()
        {
            if queue.is_closed()
            {
                found_closed = true;
                continue;
            }

            queue.push(event.clone());
        }

        if found_closed
        {
            self.remove_closed();
        }
    }

    /// Returns the number of active subscribers
    pub fn subscriber_count(&self) -> usize
    {
        self.subscribers
            .read()
            .iter()
            .filter(|q| !q.is_closed())
            .count()
    }

    /// Removes subscribers that were dropped from the subscriber list
    fn remove_closed(&self)
    {
        self.subscribers.update(|subscribers| {
            subscribers
                .iter()
                .filter(|q| !q.is_closed())
                .cloned()
                .collect::<Vec<_>>()
        });
    }
}


impl<E> Default for EventEmitter<E>
where
    E: Send + Sync + 'static,
{
    fn default() -> Self
    {
        Self::new()
    }
}


impl<E> Drop for EventEmitter<E>
{
    /// Disconnects all subscribers, waking threads blocked in `recv`.
    fn drop(&mut self)
    {
        for queue in self.subscribers.read().iter()
        {
            queue.disconnected.store(true, Ordering::Release);
            queue.wake();
        }
    }
}


/// Receives the events of an `EventEmitter<E>`.
///
/// Created by [`EventEmitter::subscribe`]. Dropping the subscriber unsubscribes it.
pub struct EventSubscriber<E>
{
    queue: Guard<Queue<E>>,
}


impl<E> EventSubscriber<E>
{
    /// Takes the oldest queued event, or returns `None` if no event is queued.
    pub fn pop(&self) -> Option<Guard<E>>
    {
        self.queue.events.pop()
    }

    /// Waits until an event arrives and returns it.
    ///
    /// Returns `None` once the emitter was dropped and all queued events were taken.
    pub fn recv(&self) -> Option<Guard<E>>
    {
        self.queue.wait(None)
    }

    /// Waits up to `timeout` for an event.
    ///
    /// Returns `None` if no event arrived in time or the emitter was dropped and the queue is empty.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Guard<E>>
    {
        self.queue.wait(Some(Instant::now() + timeout))
    }

    /// Returns an iterator that takes all currently queued events (without waiting).
    pub fn drain(&self) -> impl Iterator<Item = Guard<E>> + '_
    {
        std::iter::from_fn(|| self.pop())
    }

    /// Returns false once the emitter was dropped. Already queued events can still be taken.
    pub fn is_connected(&self) -> bool
    {
        !self.queue.disconnected.load(Ordering::Acquire)
    }

    /// Returns true if no events are queued
    pub fn is_empty(&self) -> bool
    {
        self.queue.events.is_empty()
    }

    /// Returns the number of queued events
    pub fn len(&self) -> usize
    {
        self.queue.events.len()
    }

    /// Returns the maximum number of events this subscriber can queue
    pub fn capacity(&self) -> usize
    {
        self.queue.events.capacity()
    }

    /// Returns the number of events that were dropped since the last call,
    /// because they did not fit into the queue, and resets the count.
    ///
    /// A non-zero value means this subscriber does not take its events fast enough.
    pub fn take_missed(&self) -> usize
    {
        self.queue.missed.swap(0, Ordering::Relaxed)
    }
}


impl<E> Drop for EventSubscriber<E>
{
    fn drop(&mut self)
    {
        // Stop receiving events, the emitter removes this queue from its list lazily.
        self.queue.closed.store(true, Ordering::Release);

        // Release queued events right away instead of waiting for the emitter to drop the queue.
        while self.queue.events.pop().is_some()
        {}
    }
}


/// An emitter can be part of any registry. It does not take part in dispatching.
impl<E, D, Err, Res> ConstructLayer<D, Err, Res> for EventEmitter<E>
where
    E: Send + Sync + 'static,
{
    fn construct(_registry: &Registry<D, Err, Res>) -> Self
    {
        Self::new()
    }
}
