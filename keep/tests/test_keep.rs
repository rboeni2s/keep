mod helper;


use helper::DropChecker;
use keep::prelude::*;


#[test]
fn do_not_drop_current_value()
{
    let drop_checker = DropChecker::new();
    let keep = Keep::new(drop_checker.drops());
    let guard = keep.read();

    assert_eq!((), guard.can_access());
    assert_eq!(1, drop_checker.check());
    drop(guard);
    assert_eq!(1, drop_checker.check());
    drop(keep);
    assert_eq!(0, drop_checker.check());
}


#[test]
fn guard_survives_keep()
{
    let drop_checker = DropChecker::new();
    let keep = Keep::new(drop_checker.drops());
    let guard = keep.read();

    assert_eq!((), guard.can_access());
    assert_eq!(1, drop_checker.check());
    drop(keep);
    assert_eq!(1, drop_checker.check());
    assert_eq!((), guard.can_access());
    drop(guard);
    assert_eq!(0, drop_checker.check());
}


#[test]
fn unguarded_write_drops()
{
    let drop_checker = DropChecker::new();
    let dummy = DropChecker::new();
    let keep = Keep::new(drop_checker.drops());

    assert_eq!(1, drop_checker.check());
    keep.write(dummy.drops());

    // The replaced value is reclaimed with a delay
    assert_eq!(0, drop_checker.eventually(0));
}


#[test]
fn guarded_write_does_not_drop()
{
    let drop_checker = DropChecker::new();
    let dummy = DropChecker::new();
    let keep = Keep::new(drop_checker.drops());

    let guard = keep.read();

    assert_eq!(1, drop_checker.check());
    keep.write(dummy.drops());
    assert_eq!(1, drop_checker.check());
    assert_eq!((), guard.can_access());
    drop(guard);

    // The keep's own reference to the replaced value is released with a delay
    assert_eq!(0, drop_checker.eventually(0));
}


#[test]
fn update_retries_until_it_wins()
{
    let keep = Keep::new(0usize);

    std::thread::scope(|s| {
        for _ in 0..8
        {
            s.spawn(|| {
                for _ in 0..1000
                {
                    keep.update(|v| v + 1);
                }
            });
        }
    });

    assert_eq!(8000, *keep.read());
    assert_eq!(8000, *keep.update(|v| v * 2));
    assert_eq!(16000, *keep.read());
}


#[test]
fn keep_default_and_debug()
{
    let keep = Keep::<Vec<u8>>::default();
    keep.write(vec![39]);
    assert_eq!("Keep([39])", format!("{keep:?}"));
}
