use crate::prelude::{ConstructLayer, LayerDispatch, Registry};
use crossbeam_queue::SegQueue;
use keep::prelude::*;
use std::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering},
};


/// The event queue of a single subscriber.
struct Queue<E>
{
    events: SegQueue<Guard<E>>,

    /// Set once the subscriber was dropped. Closed queues are no longer
    /// filled and are removed from the emitter's subscriber list.
    closed: AtomicBool,
}


impl<E> Queue<E>
{
    #[inline]
    fn is_closed(&self) -> bool
    {
        self.closed.load(Ordering::Acquire)
    }
}


/// Sends events of type `E` to all of its subscribers.
///
/// * Every subscriber receives every event emitted after its `subscribe()` call returned.
/// * Events emitted by one thread are received in the order they were emitted.
/// * There is no limit on the number of subscribers or queued events. Events are queued until the
///   subscriber pops them (or is dropped), so a subscriber that never pops will grow indefinitely.
///
/// The `Err` and `Res` parameters only exist so that an emitter can be stored in a
/// `Registry<_, Err, Res>`, they do not affect the emitter itself.
pub struct EventEmitter<E, Err = (), Res = ()>
{
    /// Copy-on-write list of all subscriber queues.
    /// Subscribing is rare and emitting is frequent, so `emit` only has to read a snapshot.
    subscribers: Keep<Vec<Guard<Queue<E>>>>,
    _phantom: PhantomData<fn() -> (Err, Res)>,
}


impl<E, Err, Res> EventEmitter<E, Err, Res>
where
    E: Send + Sync + 'static,
{
    /// Creates a new emitter without any subscribers
    pub fn new() -> Self
    {
        Self {
            subscribers: Keep::new(Vec::new()),
            _phantom: PhantomData,
        }
    }

    /// Subscribes to this emitter.
    ///
    /// The returned subscriber receives all events emitted after this call returned.
    /// Dropping the subscriber unsubscribes it.
    pub fn subscribe(&self) -> Guard<EventSubscriber<E>>
    {
        let queue = Guard::new(Queue {
            events: SegQueue::new(),
            closed: AtomicBool::new(false),
        });

        self.update_subscribers(|subscribers| {
            subscribers
                .iter()
                .filter(|q| !q.is_closed())
                .cloned()
                .chain([queue.clone()])
                .collect()
        });

        Guard::new(EventSubscriber { queue })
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

            queue.events.push(event.clone());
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
        self.update_subscribers(|subscribers| {
            subscribers
                .iter()
                .filter(|q| !q.is_closed())
                .cloned()
                .collect()
        });
    }

    /// Atomically replaces the subscriber list with `f(current list)`
    fn update_subscribers(&self, f: impl Fn(&Vec<Guard<Queue<E>>>) -> Vec<Guard<Queue<E>>>)
    {
        let mut current = self.subscribers.read();

        while let Err(actual) = self.subscribers.cas(&current, f(&current))
        {
            current = actual;
        }
    }
}


impl<E, Err, Res> Default for EventEmitter<E, Err, Res>
where
    E: Send + Sync + 'static,
{
    fn default() -> Self
    {
        Self::new()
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
}


impl<E> Drop for EventSubscriber<E>
{
    fn drop(&mut self)
    {
        // Stop receiving events, the emitter removes this queue from its list lazily.
        self.queue.closed.store(true, Ordering::Release);

        // Release queued events right away instead of waiting for the emitter to drop the queue.
        while self.queue.events.pop().is_some() {}
    }
}


impl<E, D, Err, Res> ConstructLayer<D, Err, Res> for EventEmitter<E, Err, Res>
where
    E: Send + Sync + 'static,
    D: 'static,
    Err: 'static,
    Res: 'static,
    EventEmitter<E, Err, Res>: LayerDispatch<D, Error = Err, Response = Res>,
{
    fn construct(_registry: &Registry<D, Err, Res>) -> Self
    {
        Self::new()
    }
}
