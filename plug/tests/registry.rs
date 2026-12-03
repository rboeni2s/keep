use plug::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};


#[derive(Debug, PartialEq)]
struct Config(&'static str);


#[test]
fn any_type_can_be_a_layer()
{
    let reg: Registry<u32> = Registry::new();

    assert!(!reg.contains::<Config>());
    assert!(reg.get::<Config>().is_none());

    assert!(reg.insert(Config("a")).is_none());
    assert!(reg.contains::<Config>());
    assert_eq!(Config("a"), *reg.require::<Config>());

    // Layers that do not dispatch are skipped
    assert!(reg.dispatch(&39).is_empty());
}


#[test]
fn insert_returns_the_replaced_layer()
{
    let reg: Registry = Registry::new();

    reg.insert(Config("old"));
    let old = reg.insert(Config("new")).unwrap();

    assert_eq!(Config("old"), *old);
    assert_eq!(Config("new"), *reg.require::<Config>());
}


#[test]
#[should_panic(expected = "the layer `registry::Config` is not present in the registry")]
fn require_names_the_missing_layer()
{
    let reg: Registry = Registry::new();
    reg.require::<Config>();
}


/// Previously `get` transmuted the stored layer, which freed it with a wrong layout
/// when the last handle to it outlived the registry. Best run under AddressSanitizer.
#[test]
fn layers_outlive_the_registry()
{
    struct Big(Vec<u8>);

    let reg: Registry = Registry::new();
    reg.insert(Big(vec![39; 1024]));
    reg.insert(String::from("other"));

    let held = reg.require::<Big>();
    let replaced = reg.require::<String>();
    reg.insert(String::from("replacement"));
    drop(reg);

    assert_eq!(1024, held.0.len());
    assert_eq!("other", replaced.as_str());
}


#[test]
fn only_dispatching_layers_receive_events()
{
    struct Counter(AtomicUsize);

    impl Dispatch<usize> for Counter
    {
        type Error = String;
        type Response = usize;

        fn dispatch(&self, event: &usize) -> Result<usize, String>
        {
            Ok(self.0.fetch_add(*event, Ordering::SeqCst) + event)
        }
    }

    struct Rejecting;

    let reg = Registry::<usize, String, usize>::new();
    reg.insert_dispatching(Counter(AtomicUsize::new(0)));
    reg.insert(Config("does not dispatch"));

    // Any closure without captures can be used as dispatcher
    reg.insert_with_dispatcher(Rejecting, Some(|_, event| Err(format!("rejected {event}"))));

    let mut results = reg.dispatch(&5);
    results.sort();
    assert_eq!(vec![Ok(5), Err("rejected 5".to_string())], results);

    assert_eq!(10, reg.dispatch(&5).into_iter().flatten().sum::<usize>());
}


#[test]
fn constructed_layers_opt_into_dispatching()
{
    static DISPATCHED: AtomicUsize = AtomicUsize::new(0);

    struct Silent;
    impl ConstructLayer<()> for Silent
    {
        fn construct(_reg: &Registry<()>) -> Self
        {
            Silent
        }
    }

    struct Loud(Layer<Silent>);
    impl ConstructLayer<()> for Loud
    {
        fn construct(reg: &Registry<()>) -> Self
        {
            Loud(reg.require())
        }

        fn deps() -> Vec<LayerInfo<()>>
        {
            vec![Silent::info()]
        }

        fn dispatcher() -> Option<DispatchFn<Self, (), (), ()>>
        {
            Some(|_, _| {
                DISPATCHED.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }
    }

    let reg = Registry::builder().with::<Loud>().build().unwrap();

    assert!(reg.contains::<Silent>());
    assert!(reg.require::<Loud>().0.ptr_eq(&reg.require::<Silent>()));
    assert_eq!(1, reg.dispatch(&()).len());
    assert_eq!(1, DISPATCHED.load(Ordering::SeqCst));
}


/// Layers are constructed in dependency order and shared, not duplicated.
#[test]
fn shared_dependencies_are_constructed_once()
{
    static CONSTRUCTED: AtomicUsize = AtomicUsize::new(0);

    struct Db;
    impl ConstructLayer for Db
    {
        fn construct(_reg: &Registry) -> Self
        {
            CONSTRUCTED.fetch_add(1, Ordering::SeqCst);
            Db
        }
    }

    struct Users(Layer<Db>);
    impl ConstructLayer for Users
    {
        fn construct(reg: &Registry) -> Self
        {
            Users(reg.require())
        }

        fn deps() -> Vec<LayerInfo>
        {
            vec![Db::info()]
        }
    }

    struct Posts(Layer<Db>, Layer<Users>);
    impl ConstructLayer for Posts
    {
        fn construct(reg: &Registry) -> Self
        {
            Posts(reg.require(), reg.require())
        }

        fn deps() -> Vec<LayerInfo>
        {
            vec![Db::info(), Users::info()]
        }
    }

    let reg = Registry::builder()
        .with::<Posts>()
        .with::<Users>()
        .build()
        .unwrap();

    let posts = reg.require::<Posts>();
    assert_eq!(1, CONSTRUCTED.load(Ordering::SeqCst));
    assert!(posts.0.ptr_eq(&posts.1.0));
}


#[test]
fn resolver_reports_cycles()
{
    // A -> B -> A is a cycle, C depends on the cycle, D is fine on its own
    macro_rules! layer {
        ($name:ident $(, $dep:ident)*) => {
            struct $name;
            impl ConstructLayer for $name
            {
                fn construct(_reg: &Registry) -> Self
                {
                    $name
                }

                fn deps() -> Vec<LayerInfo>
                {
                    vec![$($dep::info()),*]
                }
            }
        };
    }

    layer!(A, B);
    layer!(B, A);
    layer!(C, A);
    layer!(D);

    let short = |name: &str| name.rsplit("::").next().unwrap().to_string();

    let err = Registry::builder()
        .with::<C>()
        .with::<D>()
        .build()
        .err()
        .expect("a cycle must not resolve");

    let cycle = err.cycle().iter().map(|n| short(n)).collect::<Vec<_>>();
    assert!(
        cycle == ["A", "B", "A"] || cycle == ["B", "A", "B"],
        "unexpected cycle {cycle:?}"
    );

    let unresolved = err
        .unresolved()
        .iter()
        .map(|n| short(n))
        .collect::<Vec<_>>();
    assert_eq!(vec!["A", "B", "C"], unresolved);

    let message = err.to_string();
    assert!(
        message.starts_with("dependency cycle between layers: "),
        "{message}"
    );
    assert!(
        message.contains("::A -> ") && message.contains("::B"),
        "{message}"
    );
}


#[test]
fn layer_depending_on_itself()
{
    struct Selfish;
    impl ConstructLayer for Selfish
    {
        fn construct(_reg: &Registry) -> Self
        {
            Selfish
        }

        fn deps() -> Vec<LayerInfo>
        {
            vec![Selfish::info()]
        }
    }

    let err = Registry::builder().with::<Selfish>().build().err().unwrap();
    assert_eq!(2, err.cycle().len());
}


#[test]
fn layers_are_dropped_with_the_registry()
{
    struct Tracked(Arc<AtomicUsize>);
    impl Drop for Tracked
    {
        fn drop(&mut self)
        {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let reg: Registry = Registry::new();
    reg.insert(Tracked(drops.clone()));

    let clone = reg.clone();
    drop(reg);
    assert_eq!(0, drops.load(Ordering::SeqCst));

    drop(clone);
    assert_eq!(1, drops.load(Ordering::SeqCst));
}


#[cfg(feature = "macro")]
mod lifecycle
{
    use plug::prelude::*;
    use std::sync::Mutex;

    static LOG: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn log(entry: &'static str)
    {
        LOG.lock().unwrap().push(entry);
    }

    #[layer(init = Self::start, shutdown = Self::stop)]
    pub struct Db
    {
        started: bool,
    }

    impl Db
    {
        fn start(&mut self)
        {
            self.started = true;
            log("start db");
        }

        fn stop(&self)
        {
            log("stop db");
        }
    }

    #[layer(shutdown = Self::stop)]
    pub struct Users
    {
        db: Layer<Db>,
    }

    impl Users
    {
        fn stop(&self)
        {
            assert!(self.db.started);
            log("stop users");
        }
    }

    /// Doc comments and other attributes are kept
    #[layer(init = Self::start, shutdown = Self::stop)]
    #[allow(dead_code)]
    pub struct Api
    {
        users: Layer<Users>,
        db: Layer<Db>,
    }

    impl Api
    {
        fn start(&mut self)
        {
            log("start api");
        }

        fn stop(&self)
        {
            log("stop api");
        }
    }

    /// Both tests use `LOG`, so they run in one test function
    #[test]
    fn hooks_run_in_dependency_order()
    {
        // Shutdown when the registry is dropped
        let reg = registry![Api];
        assert!(reg.require::<Db>().started);
        drop(reg);

        assert_eq!(
            vec!["start db", "start api", "stop api", "stop users", "stop db"],
            std::mem::take(&mut *LOG.lock().unwrap())
        );

        // Explicit shutdown removes the layers and runs the hooks only once
        let reg = registry![Api];
        reg.shutdown();
        assert!(reg.is_empty());
        reg.shutdown();
        drop(reg);

        assert_eq!(
            vec!["start db", "start api", "stop api", "stop users", "stop db"],
            *LOG.lock().unwrap()
        );
    }
}


mod registry_ref
{
    use plug::prelude::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Default)]
    pub struct Counter(AtomicUsize);

    impl ConstructLayer for Counter
    {
        fn construct(_reg: &Registry) -> Self
        {
            Self::default()
        }
    }

    #[test]
    fn layers_find_other_layers_through_the_weak_handle()
    {
        let reg: Registry<u8> = Registry::new();
        let weak = reg.downgrade();
        reg.insert(Counter::default());

        assert!(weak.is_alive());
        assert!(weak.contains::<Counter>());
        assert!(!weak.contains::<String>());
        weak.require::<Counter>().0.fetch_add(1, Ordering::SeqCst);
        assert_eq!(1, reg.require::<Counter>().0.load(Ordering::SeqCst));

        let counter = reg.require::<Counter>();
        drop(reg);

        // The weak handle does not keep the registry alive
        assert!(!weak.is_alive());
        assert!(weak.get::<Counter>().is_none());

        // Layers handed out before stay valid
        assert_eq!(1, counter.0.load(Ordering::SeqCst));
        assert!(!RegistryRef::default().is_alive());
    }

    #[test]
    #[should_panic(expected = "the registry was already dropped")]
    fn require_on_a_dropped_registry_panics()
    {
        let weak = Registry::<u8>::new().downgrade();
        weak.require::<Counter>();
    }

    /// A layer storing a `RegistryRef` does not keep the registry alive (no reference cycle)
    #[cfg(feature = "macro")]
    #[test]
    fn layer_with_registry_ref_is_dropped()
    {
        static DROPS: AtomicUsize = AtomicUsize::new(0);

        #[derive(Clone, Copy)]
        enum Tick
        {
            Tick,
        }

        #[layer(dispatch = Tick)]
        struct Ticker
        {
            registry: RegistryRef,
        }

        impl SimpleDispatch<Tick> for Ticker
        {
            fn simple_dispatch(&self, _event: &Tick)
            {
                // `Counter` is not a dependency, it is looked up lazily
                if let Some(counter) = self.registry.get::<Counter>()
                {
                    counter.0.fetch_add(1, Ordering::SeqCst);
                }
            }
        }

        impl Drop for Ticker
        {
            fn drop(&mut self)
            {
                DROPS.fetch_add(1, Ordering::SeqCst);
            }
        }

        let reg = registry![<Tick> Ticker];
        reg.dispatch(&Tick::Tick);
        reg.insert(Counter::default());
        reg.dispatch(&Tick::Tick);
        reg.dispatch(&Tick::Tick);
        assert_eq!(2, reg.require::<Counter>().0.load(Ordering::SeqCst));

        drop(reg);
        assert_eq!(1, DROPS.load(Ordering::SeqCst));
    }

    /// Lookups through a `RegistryRef` from many threads while the registry goes away
    #[test]
    fn concurrent_lookups_while_the_registry_is_dropped()
    {
        for _ in 0..200
        {
            let reg: Registry = Registry::new();
            reg.insert(Counter::default());
            let weak = reg.downgrade();
            let hits = Arc::new(AtomicUsize::new(0));

            std::thread::scope(|s| {
                for _ in 0..4
                {
                    let weak = weak.clone();
                    let hits = hits.clone();

                    s.spawn(move || {
                        while let Some(counter) = weak.get::<Counter>()
                        {
                            counter.0.fetch_add(1, Ordering::Relaxed);
                            hits.fetch_add(1, Ordering::Relaxed);
                        }
                    });
                }

                std::thread::yield_now();
                drop(reg);
            });

            assert!(!weak.is_alive());
        }
    }
}
