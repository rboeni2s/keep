use plug::prelude::*;
use std::time::Duration;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};


fn drain<E: Copy>(sub: &EventSubscriber<E>) -> Vec<E>
{
    std::iter::from_fn(|| sub.pop().map(|e| *e)).collect()
}


#[test]
fn every_subscriber_receives_every_event_in_order()
{
    let emitter = EventEmitter::<usize>::new();
    let subscribers = (0..100).map(|_| emitter.subscribe()).collect::<Vec<_>>();

    for i in 0..1000
    {
        emitter.emit(i);
    }

    let expected = (0..1000).collect::<Vec<_>>();

    for sub in &subscribers
    {
        assert_eq!(1000, sub.len());
        assert_eq!(expected, drain(sub));
        assert!(sub.is_empty());
    }
}


#[test]
fn only_events_after_subscribe_are_received()
{
    let emitter = EventEmitter::<u32>::new();
    emitter.emit(1);

    let sub = emitter.subscribe();
    emitter.emit(2);

    assert_eq!(vec![2], drain(&sub));
}


#[test]
fn dropped_subscribers_unsubscribe()
{
    struct Counted(Arc<AtomicUsize>);
    impl Drop for Counted
    {
        fn drop(&mut self)
        {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let live = Arc::new(AtomicUsize::new(0));
    let emitter = EventEmitter::<Counted>::new();
    let keep_sub = emitter.subscribe();
    let drop_sub = emitter.subscribe();
    assert_eq!(2, emitter.subscriber_count());

    for _ in 0..10
    {
        live.fetch_add(1, Ordering::SeqCst);
        emitter.emit(Counted(live.clone()));
    }

    // Queued events of a dropped subscriber are released right away
    drop(drop_sub);
    assert_eq!(1, emitter.subscriber_count());
    assert_eq!(10, live.load(Ordering::SeqCst));

    while keep_sub.pop().is_some()
    {}
    assert_eq!(0, live.load(Ordering::SeqCst));

    // Emitting after the drop must not queue events for the dropped subscriber
    live.fetch_add(1, Ordering::SeqCst);
    emitter.emit(Counted(live.clone()));
    assert_eq!(1, keep_sub.len());
}


/// Several threads emit concurrently while another thread consumes.
/// No event may get lost and the events of each emitter must arrive in order.
#[test]
fn concurrent_emitters_lose_nothing()
{
    const EMITTERS: usize = 4;
    const EVENTS: usize = 20_000;

    let emitter = Arc::new(EventEmitter::<(usize, usize)>::new());

    // Large enough for every event, so nothing has to be dropped even if the consumer falls behind
    let sub = Arc::new(emitter.subscribe_with_capacity(EMITTERS * EVENTS));
    let done = Arc::new(AtomicUsize::new(0));

    let consumer = {
        let sub = sub.clone();
        let done = done.clone();

        thread::spawn(move || {
            let mut next = [0usize; EMITTERS];
            let mut received = 0;

            loop
            {
                let finished = done.load(Ordering::Acquire) == EMITTERS;

                while let Some(event) = sub.pop()
                {
                    let (emitter, seq) = *event;
                    assert_eq!(
                        next[emitter], seq,
                        "events of emitter {emitter} out of order"
                    );
                    next[emitter] += 1;
                    received += 1;
                }

                if finished
                {
                    return received;
                }
            }
        })
    };

    let emitters = (0..EMITTERS)
        .map(|id| {
            let emitter = emitter.clone();
            let done = done.clone();

            thread::spawn(move || {
                for seq in 0..EVENTS
                {
                    emitter.emit((id, seq));
                }

                done.fetch_add(1, Ordering::Release);
            })
        })
        .collect::<Vec<_>>();

    for e in emitters
    {
        e.join().unwrap();
    }

    assert_eq!(EMITTERS * EVENTS, consumer.join().unwrap());
    assert_eq!(0, sub.take_missed());
}


/// Subscribing and unsubscribing while events are emitted concurrently.
#[test]
fn concurrent_subscribe_and_emit()
{
    let emitter = Arc::new(EventEmitter::<usize>::new());
    let stable = emitter.subscribe_with_capacity(4 * 2_000);

    thread::scope(|s| {
        for _ in 0..4
        {
            let emitter = &emitter;

            s.spawn(move || {
                for _ in 0..2_000
                {
                    let sub = emitter.subscribe();
                    emitter.emit(1);

                    // A subscriber receives at least its own event
                    assert!(drain(&sub).len() >= 1);
                }
            });
        }
    });

    assert_eq!(1, emitter.subscriber_count());
    assert_eq!(4 * 2_000, drain(&stable).len());
}


/// Subscriptions work in registries with custom event, `Err` and `Res` types,
/// without having to implement anything for `EventEmitter`.
#[cfg(feature = "macro")]
#[test]
fn layer_with_subscription_in_custom_registry()
{
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Ping(u32);

    struct CountPings;

    #[layer(dispatch = CountPings, error = String, response = u32)]
    struct Listener
    {
        pings: EventSubscriber<Ping>,

        #[event(capacity = 2)]
        few_pings: EventSubscriber<Ping>,
    }

    impl Dispatch<CountPings> for Listener
    {
        type Error = String;
        type Response = u32;

        fn dispatch(&self, _event: &CountPings) -> Result<u32, String>
        {
            Ok(self.pings.len() as u32)
        }
    }

    let reg = registry![<CountPings, String, u32> Listener];
    let emitter = reg.require::<EventEmitter<Ping>>();
    emitter.emit(Ping(39));
    emitter.emit(Ping(40));
    emitter.emit(Ping(41));

    // Only the listener takes part in dispatching, the emitter does not
    assert_eq!(vec![Ok(3)], reg.dispatch(&CountPings));

    let listener = reg.require::<Listener>();
    assert_eq!(Some(Ping(39)), listener.pings.pop().map(|p| *p));
    assert_eq!(2, listener.few_pings.capacity());
    assert_eq!(1, listener.few_pings.take_missed());
}


#[test]
fn recv_waits_for_events()
{
    let emitter = EventEmitter::<usize>::new();
    let sub = emitter.subscribe();

    thread::scope(|s| {
        let receiver = s.spawn(|| (0..1000).map(|_| *sub.recv().unwrap()).collect::<Vec<_>>());

        for i in 0..1000
        {
            emitter.emit(i);

            if i % 100 == 0
            {
                thread::sleep(Duration::from_millis(1));
            }
        }

        assert_eq!((0..1000).collect::<Vec<_>>(), receiver.join().unwrap());
    });
}


#[test]
fn recv_timeout_returns_none_without_events()
{
    let emitter = EventEmitter::<u8>::new();
    let sub = emitter.subscribe();

    let start = std::time::Instant::now();
    assert_eq!(None, sub.recv_timeout(Duration::from_millis(20)));
    assert!(start.elapsed() >= Duration::from_millis(20));

    emitter.emit(39);
    assert_eq!(
        Some(39),
        sub.recv_timeout(Duration::from_secs(10)).map(|e| *e)
    );
}


#[test]
fn recv_returns_none_once_the_emitter_is_gone()
{
    let emitter = EventEmitter::<u8>::new();
    let sub = emitter.subscribe();
    emitter.emit(1);

    thread::scope(|s| {
        let receiver = s.spawn(|| {
            let mut received = Vec::new();

            while let Some(event) = sub.recv()
            {
                received.push(*event);
            }

            received
        });

        thread::sleep(Duration::from_millis(20));
        emitter.emit(2);
        drop(emitter);

        // Queued events are still delivered, then `recv` stops blocking
        assert_eq!(vec![1, 2], receiver.join().unwrap());
    });

    assert!(!sub.is_connected());
}


#[test]
fn drain_takes_queued_events()
{
    let emitter = EventEmitter::<u8>::new();
    let sub = emitter.subscribe();

    for i in 0..5
    {
        emitter.emit(i);
    }

    assert_eq!(
        vec![0, 1, 2, 3, 4],
        sub.drain().map(|e| *e).collect::<Vec<_>>()
    );
    assert!(sub.is_empty());
}


#[test]
fn default_capacity()
{
    let emitter = EventEmitter::<u8>::new();
    assert_eq!(
        plug::event::DEFAULT_CAPACITY,
        emitter.subscribe().capacity()
    );
    assert_eq!(1024, plug::event::DEFAULT_CAPACITY);
}


#[test]
#[should_panic]
fn zero_capacity_panics()
{
    EventEmitter::<u8>::new().subscribe_with_capacity(0);
}


#[test]
fn full_queue_drops_oldest_events()
{
    let emitter = EventEmitter::<u32>::new();
    let small = emitter.subscribe_with_capacity(4);
    let large = emitter.subscribe();

    for i in 0..10
    {
        emitter.emit(i);
    }

    assert_eq!(4, small.len());
    assert_eq!(6, small.take_missed());
    assert_eq!(0, small.take_missed(), "take_missed() must reset the count");
    assert_eq!(vec![6, 7, 8, 9], drain(&small));

    // Other subscribers are not affected by a full queue
    assert_eq!((0..10).collect::<Vec<_>>(), drain(&large));
    assert_eq!(0, large.take_missed());
}


/// With a small queue and concurrent emitters every event is either received or
/// counted as missed, and the events of each emitter still arrive in order.
#[test]
fn concurrent_overflow_is_accounted()
{
    const EMITTERS: usize = 4;
    const EVENTS: usize = 20_000;

    let emitter = Arc::new(EventEmitter::<(usize, usize)>::new());
    let sub = Arc::new(emitter.subscribe_with_capacity(16));
    let done = Arc::new(AtomicUsize::new(0));

    let consumer = {
        let sub = sub.clone();
        let done = done.clone();

        thread::spawn(move || {
            let mut last: [Option<usize>; EMITTERS] = [None; EMITTERS];
            let mut received = 0;

            loop
            {
                let finished = done.load(Ordering::Acquire) == EMITTERS;

                while let Some(event) = sub.pop()
                {
                    let (emitter, seq) = *event;
                    assert!(
                        last[emitter] < Some(seq),
                        "events of emitter {emitter} out of order"
                    );
                    last[emitter] = Some(seq);
                    received += 1;
                }

                if finished
                {
                    return received;
                }
            }
        })
    };

    thread::scope(|s| {
        for id in 0..EMITTERS
        {
            let emitter = &emitter;
            let done = &done;

            s.spawn(move || {
                for seq in 0..EVENTS
                {
                    emitter.emit((id, seq));
                }

                done.fetch_add(1, Ordering::Release);
            });
        }
    });

    let received = consumer.join().unwrap();
    assert_eq!(EMITTERS * EVENTS, received + sub.take_missed());
}
