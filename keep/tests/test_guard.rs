mod helper;


use std::thread;

use crate::helper::Drops;
use helper::DropChecker;
use keep::guard::Guard;


#[test]
fn guard_drops()
{
    let drop_checker = DropChecker::new();
    let guard = Guard::new(drop_checker.drops());

    assert_eq!((), guard.can_access());
    assert_eq!(1, drop_checker.check());

    drop(guard);

    assert_eq!(0, drop_checker.check());
}


#[test]
fn guard_cloning()
{
    let drop_checker = DropChecker::new();
    let guard_a = Guard::new(drop_checker.drops());
    let guard_b = guard_a.clone();

    assert_eq!(1, drop_checker.check());
    drop(guard_a);
    assert_eq!(1, drop_checker.check());
    drop(guard_b);
    assert_eq!(0, drop_checker.check());
}


#[test]
fn guard_t_from_box_t()
{
    let drop_checker = DropChecker::new();
    let drops = Box::new(drop_checker.drops());
    let guard = Guard::<Drops>::new(drops);

    assert_eq!((), guard.can_access());
    assert_eq!(1, drop_checker.check());
    drop(guard);
    assert_eq!(0, drop_checker.check());
}


#[test]
fn mt_guard()
{
    let drop_checker = DropChecker::new();

    let guard_a = Guard::new(drop_checker.drops());
    let guard_b = guard_a.clone();

    let _bg_thread_scope = thread::scope(|scope| {
        scope.spawn(|| {
            assert_eq!((), guard_b.can_access());
            drop(guard_b);
        });

        scope.spawn(|| {
            assert_eq!((), guard_a.can_access());
            drop(guard_a);
        });
    });

    assert_eq!(0, drop_checker.check());
}


#[test]
fn guard_compares_values()
{
    use std::collections::HashSet;

    let a = Guard::new(String::from("Gwen"));
    let b = Guard::new(String::from("Gwen"));

    assert_eq!(a, b);
    assert!(!a.ptr_eq(&b));
    assert!(a.ptr_eq(&a.clone()));
    assert!(Guard::new(1) < Guard::new(2));
    assert_eq!("Gwen", a.to_string());

    // Guards can be used as keys and looked up by the guarded value
    let set = HashSet::from([a]);
    assert!(set.contains(&String::from("Gwen")));
}


#[test]
fn weak_guards()
{
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Count(Arc<AtomicUsize>);
    impl Drop for Count
    {
        fn drop(&mut self)
        {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let guard = Guard::new(Count(drops.clone()));
    let weak = guard.downgrade();
    let weak2 = weak.clone();

    assert!(weak.upgrade().unwrap().ptr_eq(&guard));

    // The last strong guard drops the value, even though weak guards still exist
    drop(guard);
    assert_eq!(1, drops.load(Ordering::SeqCst));
    assert!(weak.upgrade().is_none());
    assert!(weak2.upgrade().is_none());
}


#[test]
fn concurrent_upgrade_and_drop()
{
    for _ in 0..1000
    {
        let guard = Guard::new(String::from("Gwen"));
        let weak = guard.downgrade();

        std::thread::scope(|s| {
            for _ in 0..4
            {
                let weak = weak.clone();
                s.spawn(move || {
                    for _ in 0..100
                    {
                        if let Some(g) = weak.upgrade()
                        {
                            assert_eq!("Gwen", *g);
                        }
                    }
                });
            }

            drop(guard);
        });

        assert!(weak.upgrade().is_none());
    }
}
