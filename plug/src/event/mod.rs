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


/// The number of events a subscriber queues if no capacity is given.
pub const DEFAULT_CAPACITY: usize = 1024;


struct Queue<E>
{
    /// Drops its oldest event when full.
    events: ArrayQueue<Guard<E>>,
    missed: AtomicUsize,

    /// Set when the subscriber is dropped. The emitter skips and eventually removes closed queues.
    closed: AtomicBool,

    /// Set when the emitter is dropped.
    disconnected: AtomicBool,

    /// The number of threads blocked in `wait`. Emitters only take `lock` if it is non-zero.
    waiters: AtomicUsize,
    lock: Mutex<()>,
    signal: Condvar,
}


impl<E> Queue<E>
{
    #[inline]
    fn is_closed(&self) -> bool
    {
        self.closed.load(Ordering::Acquire)
    }

    fn wake(&self)
    {
        // Pairs with the fence in `wait`: either the waiter sees the change or we see the waiter.
        fence(Ordering::SeqCst);

        if self.waiters.load(Ordering::Relaxed) > 0
        {
            // Taking the lock ensures the waiter is not between checking and waiting.
            let _lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.signal.notify_all();
        }
    }

    /// Waits for an event until `deadline` and returns `None` on timeout or disconnect.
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
            if self.is_closed()
            {
                break None;
            }

            if let Some(event) = self.events.pop()
            {
                break Some(event);
            }

            if self.disconnected.load(Ordering::Acquire)
            {
                break self.events.pop();
            }

            let Some(deadline) = deadline
            else
            {
                lock = self.signal.wait(lock).unwrap_or_else(|e| e.into_inner());
                continue;
            };

            let now = Instant::now();
            if now >= deadline
            {
                break None;
            }

            let (next, _) = self
                .signal
                .wait_timeout(lock, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            lock = next;
        };

        drop(lock);
        self.waiters.fetch_sub(1, Ordering::Relaxed);
        event
    }
}


/// Sends events of type `E` to all of its subscribers.
///
/// * Every subscriber receives every event emitted after it subscribed.
/// * Events emitted by one thread arrive in the order they were emitted.
/// * Every subscriber queues up to its capacity of events, [`DEFAULT_CAPACITY`] by default.
///   A full queue drops its oldest event and counts it, see [`EventSubscriber::take_missed`].
///
/// An emitter is a layer of any registry. Layers emit events by depending on it.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// let emitter = EventEmitter::new();
/// let subscriber = emitter.subscribe();
///
/// emitter.emit("Gwen");
/// assert_eq!(Some("Gwen"), subscriber.pop().map(|e| *e));
/// ```
pub struct EventEmitter<E>
{
    /// Copy-on-write, because subscribing is rare and emitting is frequent.
    subscribers: Keep<Vec<Guard<Queue<E>>>>,
}


impl<E> EventEmitter<E>
where
    E: Send + Sync + 'static,
{
    /// Creates an emitter without subscribers.
    pub fn new() -> Self
    {
        Self {
            subscribers: Keep::new(Vec::new()),
        }
    }

    /// Subscribes with a queue of [`DEFAULT_CAPACITY`] events.
    ///
    /// The subscriber receives all events emitted after this call. Dropping it unsubscribes.
    pub fn subscribe(&self) -> EventSubscriber<E>
    {
        self.subscribe_with_capacity(DEFAULT_CAPACITY)
    }

    /// Subscribes with a queue of `capacity` events.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    pub fn subscribe_with_capacity(&self, capacity: usize) -> EventSubscriber<E>
    {
        assert!(
            capacity > 0,
            "an event subscriber needs a capacity of at least 1"
        );

        let queue = Guard::new(Queue {
            events: ArrayQueue::new(capacity),
            missed: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            disconnected: AtomicBool::new(false),
            waiters: AtomicUsize::new(0),
            lock: Mutex::new(()),
            signal: Condvar::new(),
        });

        self.subscribers.update(|subscribers| {
            let mut open = Vec::new();
            for subscriber in subscribers
            {
                if !subscriber.is_closed()
                {
                    open.push(subscriber.clone());
                }
            }

            open.push(queue.clone());
            open
        });

        EventSubscriber { queue }
    }

    /// Sends `event` to all subscribers.
    pub fn emit(&self, event: E)
    {
        let event = Guard::new(event);
        let mut found_closed = false;

        for queue in self.subscribers.read().iter()
        {
            if queue.is_closed()
            {
                found_closed = true;
                continue;
            }

            if queue.events.force_push(event.clone()).is_some()
            {
                queue.missed.fetch_add(1, Ordering::Relaxed);
            }

            queue.wake();
        }

        if found_closed
        {
            self.subscribers.update(|subscribers| {
                let mut open = Vec::new();
                for subscriber in subscribers
                {
                    if !subscriber.is_closed()
                    {
                        open.push(subscriber.clone());
                    }
                }

                open
            });
        }
    }

    /// Returns the number of subscribers.
    pub fn subscriber_count(&self) -> usize
    {
        let mut count = 0;

        for queue in self.subscribers.read().iter()
        {
            if !queue.is_closed()
            {
                count += 1;
            }
        }

        count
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
    fn drop(&mut self)
    {
        for queue in self.subscribers.read().iter()
        {
            queue.disconnected.store(true, Ordering::Release);
            queue.wake();
        }
    }
}


/// Receives the events of an [`EventEmitter<E>`].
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
        if self.queue.is_closed()
        {
            return None;
        }

        self.queue.events.pop()
    }

    /// Waits for an event and takes it.
    ///
    /// Returns `None` once the emitter was dropped and all queued events were taken, or once the
    /// subscriber was closed.
    ///
    /// # Examples
    ///
    /// ```
    /// use plug::prelude::*;
    ///
    /// let emitter = EventEmitter::new();
    /// let subscriber = emitter.subscribe();
    ///
    /// std::thread::spawn(move || emitter.emit(39));
    ///
    /// assert_eq!(Some(39), subscriber.recv().map(|e| *e));
    /// assert_eq!(None, subscriber.recv());
    /// ```
    pub fn recv(&self) -> Option<Guard<E>>
    {
        self.queue.wait(None)
    }

    /// Waits up to `timeout` for an event and takes it.
    ///
    /// Returns `None` on timeout, or if the emitter was dropped and no event is queued.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Guard<E>>
    {
        self.queue.wait(Some(Instant::now() + timeout))
    }

    /// Returns an iterator that takes all queued events without waiting.
    pub fn drain(&self) -> impl Iterator<Item = Guard<E>> + '_
    {
        std::iter::from_fn(|| self.pop())
    }

    /// Unsubscribes, drops all queued events and wakes all threads waiting in `recv`.
    ///
    /// Afterwards `recv` returns `None` without waiting. The `layer` macro closes the subscribers
    /// of a layer when the registry shuts down, which ends loops like
    /// `while let Some(event) = self.events.recv()` on other threads.
    ///
    /// # Examples
    ///
    /// ```
    /// use plug::prelude::*;
    ///
    /// let emitter = EventEmitter::<u32>::new();
    /// let subscriber = emitter.subscribe();
    ///
    /// subscriber.close();
    /// emitter.emit(39);
    ///
    /// assert_eq!(None, subscriber.recv());
    /// assert!(!subscriber.is_connected());
    /// ```
    pub fn close(&self)
    {
        self.queue.closed.store(true, Ordering::Release);
        self.queue.disconnected.store(true, Ordering::Release);

        while self.queue.events.pop().is_some()
        {}

        self.queue.wake();
    }

    /// Returns `false` once the emitter was dropped or the subscriber was closed.
    ///
    /// Queued events can still be taken if the emitter was dropped.
    pub fn is_connected(&self) -> bool
    {
        !self.queue.disconnected.load(Ordering::Acquire)
    }

    /// Returns `true` if no events are queued.
    pub fn is_empty(&self) -> bool
    {
        self.queue.events.is_empty()
    }

    /// Returns the number of queued events.
    pub fn len(&self) -> usize
    {
        self.queue.events.len()
    }

    /// Returns the maximum number of queued events.
    pub fn capacity(&self) -> usize
    {
        self.queue.events.capacity()
    }

    /// Returns and resets the number of events dropped because the queue was full.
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
        self.queue.closed.store(true, Ordering::Release);

        // Releases the events now instead of when the emitter removes the queue.
        while self.queue.events.pop().is_some()
        {}
    }
}


impl<E, D, Err, Res> ConstructLayer<D, Err, Res> for EventEmitter<E>
where
    E: Send + Sync + 'static,
{
    fn construct(_registry: &Registry<D, Err, Res>) -> Self
    {
        Self::new()
    }
}


/// Creates a closure that emits an event through an emitter, e.g. to forward UI callbacks.
///
/// `forward!(emitter, |args| event)` clones `emitter`, a `Layer<EventEmitter<E>>`, into a
/// closure that takes `args` and emits `event`. Any number of arguments works.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// enum Click
/// {
///     At(i32, i32),
///     Reset,
/// }
///
/// let emitter: Layer<EventEmitter<Click>> = Layer::new(EventEmitter::new());
/// let subscriber = emitter.subscribe();
///
/// let on_click = forward!(emitter, |x, y| Click::At(x, y));
/// let on_reset = forward!(emitter, || Click::Reset);
///
/// on_click(3, 9);
/// on_reset();
///
/// assert!(matches!(*subscriber.pop().unwrap(), Click::At(3, 9)));
/// assert!(matches!(*subscriber.pop().unwrap(), Click::Reset));
/// ```
#[macro_export]
macro_rules! forward {
    ($emitter:expr, || $event:expr) => {{
        let emitter = ::std::clone::Clone::clone(&$emitter);
        move || emitter.emit($event)
    }};
    ($emitter:expr, | $($arg:pat_param),* | $event:expr) => {{
        let emitter = ::std::clone::Clone::clone(&$emitter);
        move |$($arg),*| emitter.emit($event)
    }};
}
