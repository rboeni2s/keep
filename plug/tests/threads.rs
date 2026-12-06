use plug::prelude::*;
use std::{
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};


enum Job
{
    Add(usize),
    Slow,
}


#[layer]
struct Jobs
{
    emitter: Layer<EventEmitter<Job>>,
}


#[layer(start = Self::start, spawn = Self::run)]
struct Worker
{
    jobs: EventSubscriber<Job>,
    threads: Threads<Self>,
    registry: RegistryRef,
    sum: AtomicUsize,
    started_with_self: AtomicBool,
    run_ended: AtomicBool,
    slow_ended: AtomicBool,
}


impl Worker
{
    fn start(me: &Layer<Self>)
    {
        let found = me
            .registry
            .get::<Self>()
            .is_some_and(|found| found.ptr_eq(me));
        me.started_with_self.store(found, Ordering::Relaxed);
    }

    fn run(&self)
    {
        while let Some(job) = self.jobs.recv()
        {
            match &*job
            {
                Job::Add(n) =>
                {
                    let n = *n;
                    self.threads.spawn(move |me| {
                        me.sum.fetch_add(n, Ordering::Relaxed);
                    });
                }

                Job::Slow =>
                {
                    self.threads.spawn(|me| {
                        while !me.threads.is_stopping()
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }

                        me.slow_ended.store(true, Ordering::Relaxed);
                    });
                }
            }
        }

        self.run_ended.store(true, Ordering::Relaxed);
    }
}


#[test]
fn start_runs_after_the_layer_is_in_the_registry()
{
    let reg = registry![Worker];
    assert!(
        reg.require::<Worker>()
            .started_with_self
            .load(Ordering::Relaxed)
    );
}


#[test]
fn shutdown_closes_subscribers_and_joins_threads()
{
    let reg = registry![Jobs, Worker];
    let worker = reg.require::<Worker>();
    let jobs = reg.require::<Jobs>();

    jobs.emitter.emit(Job::Add(3));
    jobs.emitter.emit(Job::Slow);
    jobs.emitter.emit(Job::Add(9));

    // The emitter outlives the shutdown, so only closing the subscriber ends `run`.
    let emitter = jobs.emitter.clone();

    while worker.sum.load(Ordering::Relaxed) != 12
    {
        std::thread::sleep(Duration::from_millis(1));
    }

    reg.shutdown();

    assert!(worker.run_ended.load(Ordering::Relaxed));
    assert!(worker.slow_ended.load(Ordering::Relaxed));
    assert!(worker.threads.is_stopping());
    assert!(!worker.threads.spawn(|_| unreachable!()));
    drop(emitter);
}


#[test]
fn dropping_the_registry_joins_threads()
{
    let reg = registry![Jobs, Worker];
    let worker = reg.require::<Worker>();
    reg.require::<Jobs>().emitter.emit(Job::Slow);

    drop(reg);

    assert!(worker.run_ended.load(Ordering::Relaxed));
}


#[test]
fn threads_are_named_after_their_layer()
{
    #[layer]
    struct Named
    {
        threads: Threads<Self>,
    }

    let reg = registry![Named];
    let name = Arc::new(Mutex::new(None));

    let out = name.clone();
    assert!(reg.require::<Named>().threads.spawn(move |_| {
        *out.lock().unwrap() = std::thread::current().name().map(String::from);
    }));

    reg.shutdown();
    assert_eq!(Some("Named"), name.lock().unwrap().as_deref());
}


#[test]
fn registry_ref_spawns_for_any_layer()
{
    let reg: Registry = Registry::new();
    reg.insert(AtomicUsize::new(0));

    let weak = reg.downgrade();
    assert!(weak.spawn::<AtomicUsize, _>(|n| {
        n.fetch_add(1, Ordering::Relaxed);
    }));
    assert!(!weak.spawn::<String, _>(|_| {}));

    let counter = reg.require::<AtomicUsize>();
    reg.shutdown();
    assert_eq!(1, counter.load(Ordering::Relaxed));
}


#[test]
fn provided_values_are_cloned_or_shared()
{
    struct Window(&'static str);

    #[layer]
    struct Ui
    {
        #[provided]
        window: Layer<Window>,
        #[provided]
        title: String,
    }

    let reg: Registry = Registry::builder()
        .provide(Window("main"))
        .provide(String::from("Template"))
        .with::<Ui>()
        .build()
        .unwrap();

    let ui = reg.require::<Ui>();
    assert_eq!("main", ui.window.0);
    assert_eq!("Template", ui.title);
    assert!(ui.window.ptr_eq(&reg.require::<Window>()));
}


#[test]
#[should_panic(expected = "is not provided")]
fn missing_provided_values_panic()
{
    #[layer]
    struct NeedsTitle
    {
        #[provided]
        _title: String,
    }

    let _reg = registry![NeedsTitle];
}


#[test]
fn forward_emits_events()
{
    let emitter: Layer<EventEmitter<(u32, u32)>> = Layer::new(EventEmitter::new());
    let subscriber = emitter.subscribe();

    let callback = forward!(emitter, |a, b| (a, b));
    callback(3, 9);

    assert_eq!(Some((3, 9)), subscriber.pop().map(|e| *e));
}


#[test]
fn closed_subscribers_drop_queued_events()
{
    let emitter = EventEmitter::new();
    let subscriber = emitter.subscribe();

    emitter.emit(1);
    subscriber.close();
    emitter.emit(2);

    assert_eq!(None, subscriber.pop());
    assert_eq!(None, subscriber.recv());
    assert_eq!(0, emitter.subscriber_count());
}
