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
    assert_eq!(Config("a"), *reg.get_unchecked::<Config>());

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
    assert_eq!(Config("new"), *reg.get_unchecked::<Config>());
}


#[test]
#[should_panic(expected = "the layer `registry::Config` is not present in the registry")]
fn get_unchecked_names_the_missing_layer()
{
    let reg: Registry = Registry::new();
    reg.get_unchecked::<Config>();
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

    let held = reg.get_unchecked::<Big>();
    let replaced = reg.get_unchecked::<String>();
    reg.insert(String::from("replacement"));
    drop(reg);

    assert_eq!(1024, held.0.len());
    assert_eq!("other", replaced.as_str());
}


#[test]
fn only_dispatching_layers_receive_events()
{
    struct Counter(AtomicUsize);

    impl LayerDispatch<usize> for Counter
    {
        type Error = String;
        type Response = usize;

        fn layer_dispatch(&self, event: &usize) -> Result<usize, String>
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
            Loud(reg.get_unchecked())
        }

        fn deps() -> Vec<LayerContext<()>>
        {
            vec![Silent::ctx()]
        }

        fn dispatcher() -> Option<DispatchFn<Self, (), (), ()>>
        {
            Some(|_, _| {
                DISPATCHED.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }
    }

    let reg = Resolver::new().add_ctx::<Loud>().build_reg().unwrap();

    assert!(reg.contains::<Silent>());
    assert!(reg.get_unchecked::<Loud>().0.compare(&reg.get_unchecked::<Silent>()));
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
            Users(reg.get_unchecked())
        }

        fn deps() -> Vec<LayerContext>
        {
            vec![Db::ctx()]
        }
    }

    struct Posts(Layer<Db>, Layer<Users>);
    impl ConstructLayer for Posts
    {
        fn construct(reg: &Registry) -> Self
        {
            Posts(reg.get_unchecked(), reg.get_unchecked())
        }

        fn deps() -> Vec<LayerContext>
        {
            vec![Db::ctx(), Users::ctx()]
        }
    }

    let reg = Resolver::new()
        .add_ctx::<Posts>()
        .add_ctx::<Users>()
        .build_reg()
        .unwrap();

    let posts = reg.get_unchecked::<Posts>();
    assert_eq!(1, CONSTRUCTED.load(Ordering::SeqCst));
    assert!(posts.0.compare(&posts.1.0));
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

                fn deps() -> Vec<LayerContext>
                {
                    vec![$($dep::ctx()),*]
                }
            }
        };
    }

    layer!(A, B);
    layer!(B, A);
    layer!(C, A);
    layer!(D);

    let short = |name: &str| name.rsplit("::").next().unwrap().to_string();

    let err = Resolver::new()
        .add_ctx::<C>()
        .add_ctx::<D>()
        .build_reg()
        .err()
        .expect("a cycle must not resolve");

    let cycle = err.cycle().iter().map(|n| short(n)).collect::<Vec<_>>();
    assert!(
        cycle == ["A", "B", "A"] || cycle == ["B", "A", "B"],
        "unexpected cycle {cycle:?}"
    );

    let unresolved = err.unresolved().iter().map(|n| short(n)).collect::<Vec<_>>();
    assert_eq!(vec!["A", "B", "C"], unresolved);

    let message = err.to_string();
    assert!(message.starts_with("dependency cycle between layers: "), "{message}");
    assert!(message.contains("::A -> ") && message.contains("::B"), "{message}");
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

        fn deps() -> Vec<LayerContext>
        {
            vec![Selfish::ctx()]
        }
    }

    let err = Resolver::new().add_ctx::<Selfish>().build_reg().err().unwrap();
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
