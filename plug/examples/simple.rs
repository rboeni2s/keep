//! Two layers, a fake database and a user service, used by two threads at once.

use plug::prelude::*;
use std::{thread, time::Duration};


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct UserId(usize);


struct User
{
    name: String,
}


/// Emulates a database with a hash map.
#[layer]
struct FakeDb
{
    // Fields without attribute are initialized with `Default::default()`.
    users: PlugMap<UserId, User>,
}


impl FakeDb
{
    fn insert_user(&self, id: UserId, user: User)
    {
        self.users.insert(id, user);
    }

    fn fetch_user(&self, id: UserId) -> Option<Guard<User>>
    {
        self.users.get(&id)
    }
}


/// Registers users and looks them up.
#[layer]
struct UserService
{
    // Fields of type `Layer<T>` are dependencies, which the registry constructs first.
    db: Layer<FakeDb>,

    #[value = Keep::new(0)]
    next_id: Keep<usize>,
}


impl UserService
{
    fn register_user(&self, name: &str) -> UserId
    {
        let id = UserId(*self.next_id.update(|id| id + 1));

        self.db.insert_user(
            id,
            User {
                name: name.to_string(),
            },
        );
        id
    }

    fn username(&self, id: UserId) -> Option<String>
    {
        let user = self.db.fetch_user(id)?;
        Some(user.name.clone())
    }
}


fn main()
{
    // `FakeDb` is constructed as well, because `UserService` depends on it.
    let registry = registry![UserService];

    let reg = registry.clone();
    let waiter = thread::spawn(move || wait_for_user(reg));

    let reg = registry.clone();
    let registrar = thread::spawn(move || register_users(reg));

    waiter.join().unwrap();
    registrar.join().unwrap();

    println!("Both workers are finished!");
}


fn wait_for_user(reg: Registry)
{
    println!("A: Waiting for user 'Test' to be registered");

    let users = reg.require::<UserService>();

    loop
    {
        if users.username(UserId(2)).as_deref() == Some("Test")
        {
            println!("A: The user 'Test' was registered with id 2");
            return;
        }

        thread::sleep(Duration::from_millis(200));
    }
}


fn register_users(reg: Registry)
{
    for i in (1..=4).rev()
    {
        println!("B: Zzz... {i}");
        thread::sleep(Duration::from_secs(1));
    }

    println!("B: Registering the users NotTest, tseT and Test");

    let users = reg.require::<UserService>();
    users.register_user("NotTest");
    users.register_user("tseT");
    users.register_user("Test");
}
