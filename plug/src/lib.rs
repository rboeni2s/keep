//! Splits the backend of an application into small, independent layers.
//!
//! A layer is any `Send + Sync + 'static` type. A [`Registry`] stores one layer per type,
//! constructs every layer after its dependencies, hands out shared [`Layer<T>`] handles and
//! shuts the layers down in reverse order. Everything works from many threads at once.
//!
//! This crate re-exports [`keep`] and [`plugmap`], and the [`prelude`] contains everything needed.
//!
//! # Layers
//!
//! The [`layer`](prelude::layer) macro turns a struct into a layer. The type of a field
//! determines what it is initialized with:
//!
//! | Field | Initialized with |
//! |---|---|
//! | `Layer<T>` | the layer `T`, which becomes a dependency |
//! | `EventSubscriber<E>` | a subscription to `EventEmitter<E>`, see [Events](#events) |
//! | `RegistryRef` | a weak handle to the registry, see [Looking up layers at runtime](#looking-up-layers-at-runtime) |
//! | `#[value = expr]` | `expr`, which can use `reg`, dependencies and fields declared before it |
//! | anything else | `Default::default()` |
//!
//! ```
//! use plug::prelude::*;
//!
//! #[layer]
//! struct Db
//! {
//!     users: PlugMap<u32, String>,
//! }
//!
//! #[layer]
//! struct Users
//! {
//!     db: Layer<Db>,
//!
//!     #[value = Keep::new(1)]
//!     next_id: Keep<u32>,
//! }
//!
//! impl Users
//! {
//!     fn register(&self, name: &str) -> u32
//!     {
//!         let id = *self.next_id.update(|id| id + 1);
//!         self.db.users.insert(id, name.to_string());
//!         id
//!     }
//! }
//!
//! let reg = registry![Users];
//!
//! let id = reg.require::<Users>().register("Gwen");
//! assert_eq!("Gwen", *reg.require::<Db>().users.get(&id).unwrap());
//! ```
//!
//! * [`registry!`](prelude::registry) builds the given layers and their dependencies and panics
//!   on dependency cycles. [`Registry::builder`] returns a [`ResolveError`](prelude::ResolveError)
//!   instead.
//! * Layers can also be inserted with [`Registry::insert`] or implement
//!   [`ConstructLayer`](prelude::ConstructLayer) by hand.
//! * [`Registry::get`] returns `None` for missing layers, [`Registry::require`] panics.
//! * Clones of a registry or a `Layer<T>` share the same registry or layer.
//!
//! # Lifecycle
//!
//! * `#[layer(init = path)]` calls `path(&mut layer)` right after construction, before the layer
//!   is in the registry.
//! * `#[layer(start = path)]` calls `path(&Layer<Self>)` once the registry is built, so the layer
//!   can already be cloned into threads and look up other layers.
//! * `#[layer(spawn = path)]` runs `path(&Layer<Self>)` on a thread of the layer after `start`.
//! * `#[layer(shutdown = path)]` calls `path(&layer)` when the registry shuts down. That happens
//!   when the last handle to the registry is dropped or on [`Registry::shutdown`].
//!
//! Layers shut down in reverse dependency order, so the dependencies of a layer still run in its
//! shutdown hook. A layer shuts down in three steps: its [`Threads`](prelude::Threads) start to
//! report `is_stopping`, its `EventSubscriber` fields are closed and its shutdown hook runs, and
//! finally its threads are joined.
//!
//! ```
//! use plug::prelude::*;
//!
//! struct Job(u32);
//!
//! #[layer(spawn = Self::run)]
//! struct Worker
//! {
//!     jobs: EventSubscriber<Job>,
//!     threads: Threads<Self>,
//! }
//!
//! impl Worker
//! {
//!     fn run(&self)
//!     {
//!         // Ends once the registry shuts down and closes `jobs`.
//!         while let Some(job) = self.jobs.recv()
//!         {
//!             let n = job.0;
//!             self.threads.spawn(move |me| println!("{n} on its own thread"));
//!         }
//!     }
//! }
//!
//! let reg = registry![Worker];
//! reg.require::<EventEmitter<Job>>().emit(Job(39));
//! reg.shutdown();
//! ```
//!
//! Values created outside of the registry, like handles to the UI, are passed to
//! [`RegistryBuilder::provide`](prelude::RegistryBuilder::provide) and received by fields marked
//! with `#[provided]`.
//!
//! ```
//! use plug::prelude::*;
//!
//! #[layer(init = Self::connect, shutdown = Self::disconnect)]
//! struct Db
//! {
//!     connected: bool,
//! }
//!
//! impl Db
//! {
//!     fn connect(&mut self)
//!     {
//!         self.connected = true;
//!     }
//!
//!     fn disconnect(&self)
//!     {
//!         println!("disconnected");
//!     }
//! }
//!
//! let reg = registry![Db];
//! assert!(reg.require::<Db>().connected);
//! drop(reg);
//! ```
//!
//! # Dispatching
//!
//! [`Registry::dispatch`] sends an event of type `E` to the layers of a `Registry<E, Err, Res>`
//! and returns the `Result<Res, Err>` of every layer that received it. Layers opt in with
//! `#[layer(dispatch = E)]` and implement [`Dispatch<E>`](prelude::Dispatch), or
//! [`SimpleDispatch<E>`](prelude::SimpleDispatch) if `Err` and `Res` are `()`. Layers without
//! `dispatch` work in registries of any event type. `registry!` takes the registry types in
//! angle brackets.
//!
//! ```
//! use plug::prelude::*;
//!
//! enum Command
//! {
//!     Ping,
//! }
//!
//! #[layer(dispatch = Command, response = &'static str)]
//! struct Pong;
//!
//! impl Dispatch<Command> for Pong
//! {
//!     type Error = ();
//!     type Response = &'static str;
//!
//!     fn dispatch(&self, event: &Command) -> Result<&'static str, ()>
//!     {
//!         match event
//!         {
//!             Command::Ping => Ok("pong"),
//!         }
//!     }
//! }
//!
//! let reg = registry![<Command, (), &'static str> Pong];
//! assert_eq!(vec![Ok("pong")], reg.dispatch(&Command::Ping));
//! ```
//!
//! # Events
//!
//! [`EventEmitter<E>`](prelude::EventEmitter) is a layer that sends events of type `E` to all of
//! its subscribers. Unlike dispatched events they are queued, and every subscriber takes them
//! when it wants to with `pop`, `drain`, `recv` or `recv_timeout`. A subscriber queues up to 1024
//! events, or the number set with `#[event(capacity = N)]`, and drops its oldest event when full.
//!
//! ```
//! use plug::prelude::*;
//!
//! #[derive(Debug, PartialEq)]
//! struct Login(&'static str);
//!
//! #[layer]
//! struct Auth
//! {
//!     logins: Layer<EventEmitter<Login>>,
//! }
//!
//! #[layer]
//! struct Audit
//! {
//!     #[event(capacity = 64)]
//!     logins: EventSubscriber<Login>,
//! }
//!
//! let reg = registry![Auth, Audit];
//! reg.require::<Auth>().logins.emit(Login("Gwen"));
//!
//! let audit = reg.require::<Audit>();
//! assert_eq!(Login("Gwen"), *audit.logins.recv().unwrap());
//! ```
//!
//! # Looking up layers at runtime
//!
//! Layers that need layers which are optional or would form a dependency cycle store a
//! [`RegistryRef`](prelude::RegistryRef). It is a weak handle that does not keep the registry alive.
//!
//! ```
//! use plug::prelude::*;
//!
//! struct Cache(Vec<u32>);
//!
//! #[layer]
//! struct Stats
//! {
//!     registry: RegistryRef,
//! }
//!
//! impl Stats
//! {
//!     fn cached(&self) -> usize
//!     {
//!         let Some(cache) = self.registry.get::<Cache>()
//!         else
//!         {
//!             return 0;
//!         };
//!
//!         cache.0.len()
//!     }
//! }
//!
//! let reg = registry![Stats];
//! assert_eq!(0, reg.require::<Stats>().cached());
//!
//! reg.insert(Cache(vec![1, 2]));
//! assert_eq!(2, reg.require::<Stats>().cached());
//! ```
//!
//! # Features
//!
//! * `macro` (default) enables the `layer` and `registry` macros.
//! * `logger` enables a small logger setup in the `logger` module.
//!
//! [`Registry`]: registry::Registry
//! [`Layer<T>`]: registry::Layer
//! [`Registry::builder`]: registry::Registry::builder
//! [`Registry::insert`]: registry::Registry::insert
//! [`Registry::get`]: registry::Registry::get
//! [`Registry::require`]: registry::Registry::require
//! [`Registry::shutdown`]: registry::Registry::shutdown
//! [`Registry::dispatch`]: registry::Registry::dispatch

// Lets the code generated by the macros refer to `::plug` inside of this crate.
extern crate self as plug;

/// Builds registries from layers and their dependencies.
pub mod builder;
/// Sends events to layers through the registry.
pub mod dispatch;
/// Queues events between layers.
pub mod event;
/// Describes how layers are constructed.
pub mod layer_context;
/// Stores the layers.
pub mod registry;
/// Runs threads of layers.
pub mod thread;

#[cfg(feature = "logger")]
pub mod logger;


pub use keep;
pub use plugmap;

#[cfg(feature = "macro")]
pub use proc_layer;

/// Compiles the examples of the README as doctests.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct ReadmeDoctests;


/// Contains everything needed to use `plug`.
pub mod prelude
{
    pub use crate::builder::{RegistryBuilder, ResolveError};
    pub use crate::dispatch::{Dispatch, DispatchFn, NoDispatch, SimpleDispatch};
    pub use crate::event::{EventEmitter, EventSubscriber};
    pub use crate::layer_context::{ConstructLayer, ConstructLayerEx, LayerInfo};
    pub use crate::forward;
    pub use crate::registry::{Layer, Registry, RegistryRef};
    pub use crate::thread::Threads;
    pub use keep::prelude::{Guard, Keep, WeakGuard};
    pub use plugmap::PlugMap;

    #[cfg(feature = "macro")]
    pub use proc_layer::{layer, registry};
}


/// Contains the items the generated code of the macros uses. Not part of the public API.
#[doc(hidden)]
pub mod __private
{
    pub use crate::{
        dispatch::{Dispatch, DispatchFn, NoDispatch},
        event::{EventEmitter, EventSubscriber},
        layer_context::{ConstructLayer, ConstructLayerEx, LayerInfo},
        registry::{Layer, Registry},
        thread::Threads,
    };
    pub use std::{default::Default, panic, vec::Vec};

    /// Returns the value provided with `RegistryBuilder::provide`, for `#[provided]` fields.
    pub fn provided<T: 'static, E: 'static, Err: 'static, Res: 'static>(
        reg: &Registry<E, Err, Res>,
    ) -> Layer<T>
    {
        let Some(value) = reg.get::<T>()
        else
        {
            panic!(
                "`{}` is not provided, add it with `RegistryBuilder::provide`",
                std::any::type_name::<T>()
            );
        };

        value
    }
}


#[cfg(test)]
mod tests
{
    use super::prelude::*;
    use std::{fmt::Display, thread};

    struct Cat(&'static str);
    impl Cat
    {
        fn meow(&self)
        {
            println!("{}: meow!", self.0);
        }
    }

    impl Drop for Cat
    {
        fn drop(&mut self)
        {
            println!("{}: Zzz...", self.0);
        }
    }

    impl SimpleDispatch<String> for Cat
    {
        fn simple_dispatch(&self, event: &String)
        {
            println!("{}: mission {}!!", self.0, event);
        }
    }

    #[test]
    fn look_and_feel()
    {
        println!();
        let reg = Registry::new();
        reg.insert_dispatching(Cat("Fleur"));
        reg.require::<Cat>().meow();
        assert_eq!(vec![Ok(())], reg.dispatch(&"Sleep".to_string()));
    }

    #[test]
    fn multiple_threads()
    {
        println!();

        let reg = Registry::<String>::new();
        let reg_clone = reg.clone();

        let t2 = thread::spawn(move || {
            loop
            {
                if let Some(layer) = reg.get::<Cat>()
                {
                    layer.meow();
                    break;
                }
            }
        });

        let t1 = thread::spawn(move || {
            reg_clone.insert_dispatching(Cat("Dimensional Fleur"));
            reg_clone.dispatch(&"Wormhole".into());
        });

        t1.join().unwrap();
        t2.join().unwrap();
    }

    #[test]
    fn builder()
    {
        struct A(&'static str);
        impl ConstructLayer for A
        {
            fn construct(_registry: &Registry) -> Self
            {
                Self("Test")
            }
        }

        struct B(Layer<A>);
        impl ConstructLayer for B
        {
            fn construct(registry: &Registry) -> Self
            {
                Self(registry.require())
            }

            fn deps() -> Vec<LayerInfo>
            {
                vec![A::info()]
            }
        }

        impl B
        {
            fn data(&self) -> &str
            {
                self.0.0
            }
        }

        let reg = Registry::builder()
            .with::<B>()
            .build()
            .expect("deps did not resolve");

        assert_eq!("Test", reg.require::<B>().data());
    }

    #[test]
    fn no_dispatch_reg()
    {
        let reg: Registry = Registry::new();
        reg.insert(String::from("Test"));
        assert_eq!("Test", &**reg.require::<String>())
    }

    #[test]
    fn dispatching_resolver()
    {
        struct A(&'static str);

        impl<T> SimpleDispatch<T> for A
        where
            T: Display,
        {
            fn simple_dispatch(&self, event: &T)
            {
                println!("{}: {}", self.0, event);
            }
        }

        impl<T: Display + 'static> ConstructLayer<T> for A
        {
            fn construct(_registry: &Registry<T, (), ()>) -> Self
            {
                Self("Gwen")
            }

            fn dispatcher() -> Option<DispatchFn<Self, T, (), ()>>
            {
                Some(<Self as Dispatch<T>>::dispatch)
            }
        }

        let reg = Registry::builder().with::<A>().build().unwrap();

        println!();
        assert_eq!(vec![Ok(())], reg.dispatch(&"Scissors out !!!"));
    }

    #[cfg(feature = "macro")]
    #[test]
    fn layer_macro()
    {
        enum Action
        {
            Fight,
        }

        // Works in any registry and does not take part in dispatching
        #[layer]
        struct Chogath
        {
            health: usize,
        }

        impl Chogath
        {
            fn attack(&self, dmg: usize)
            {
                println!("Chogath: uh... -{dmg}");
                println!("Chogath: now i am at {} health...", self.health);
            }
        }

        // Only Gwen takes part in dispatching
        #[layer(dispatch = Action)]
        struct Gwen
        {
            chogath: Layer<Chogath>,

            #[value = "Snip Snip!!"]
            voice_line: &'static str,

            #[value = 39]
            dmg: usize,
        }

        impl SimpleDispatch<Action> for Gwen
        {
            fn simple_dispatch(&self, event: &Action)
            {
                match event
                {
                    Action::Fight =>
                    {
                        println!("Gwen: {}", self.voice_line);
                        self.chogath.attack(self.dmg);
                    }
                }
            }
        }

        let reg = registry![<Action> Gwen];

        println!();
        assert!(reg.contains::<Chogath>());
        assert_eq!(1, reg.dispatch(&Action::Fight).len());
    }
}
