//! `plug` splits the backend of an application into small, independent layers (services).
//!
//! A *layer* is any `Send + Sync + 'static` type. Layers are stored in a [`Registry`], one per
//! type, and can depend on each other. The registry constructs every layer after its
//! dependencies, hands out shared handles ([`Layer<T>`]) to them and shuts them down in reverse
//! order. Everything can be used from many threads at once.
//!
//! This crate re-exports [`keep`] and [`plugmap`], so depending on `plug` is enough.
//! Everything needed is in the [`prelude`].
//!
//! # Layers
//!
//! The [`layer`](prelude::layer) macro turns a struct into a layer. What a field is initialized
//! with depends on its type:
//!
//! | Field | Initialized with |
//! |---|---|
//! | `Layer<T>` | the layer `T`, which becomes a dependency |
//! | `EventSubscriber<E>` | a subscription to `EventEmitter<E>` (see [Events](#events)) |
//! | `RegistryRef` | a weak handle to the registry (see [Looking up layers at runtime](#looking-up-layers-at-runtime)) |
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
//! // Builds `Users` and its dependency `Db`
//! let reg = registry![Users];
//!
//! let id = reg.require::<Users>().register("Gwen");
//! assert_eq!("Gwen", *reg.require::<Db>().users.get(&id).unwrap());
//! ```
//!
//! * [`registry!`](prelude::registry) panics on dependency cycles.
//!   [`Registry::builder`] returns a [`ResolveError`](prelude::ResolveError) instead.
//! * Layers can also be inserted directly ([`Registry::insert`]) or implement
//!   [`ConstructLayer`](prelude::ConstructLayer) by hand.
//! * [`Registry::get`] returns `None` for missing layers, [`Registry::require`] panics.
//! * Cloning a registry (or a `Layer<T>`) creates another handle to the same registry (layer).
//!
//! # Lifecycle
//!
//! `#[layer(init = path)]` calls `path(&mut layer)` right after the layer was constructed,
//! `#[layer(shutdown = path)]` calls `path(&layer)` when the registry shuts down.
//! Layers shut down in reverse dependency order, so a layer's dependencies are still running in
//! its shutdown hook. This happens when the last handle to the registry is dropped or
//! [`Registry::shutdown`] is called.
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
//!         println!("closing the connection");
//!     }
//! }
//!
//! let reg = registry![Db];
//! assert!(reg.require::<Db>().connected);
//! drop(reg); // prints "closing the connection"
//! ```
//!
//! # Dispatching
//!
//! A `Registry<E, Err, Res>` can send events of type `E` to its layers with [`Registry::dispatch`],
//! which returns the `Result<Res, Err>` of every layer that receives the event. A layer receives
//! events only if it opts in with `#[layer(dispatch = E)]` and implements
//! [`Dispatch<E>`](prelude::Dispatch) (or [`SimpleDispatch<E>`](prelude::SimpleDispatch) if
//! `Err` and `Res` are `()`). Layers without `dispatch` work in registries of any event type.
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
//! // The registry types are given in angle brackets: `<E>` or `<E, Err, Res>`
//! let reg = registry![<Command, (), &'static str> Pong];
//! assert_eq!(vec![Ok("pong")], reg.dispatch(&Command::Ping));
//! ```
//!
//! # Events
//!
//! [`EventEmitter<E>`](prelude::EventEmitter) is a layer that sends events of type `E` to all of
//! its subscribers. Unlike dispatching, events are queued and every subscriber takes them
//! whenever it wants: with `pop`, `drain`, or by waiting with `recv` / `recv_timeout`.
//! Every subscriber queues up to 1024 events (`#[event(capacity = N)]` changes that), and drops
//! its oldest event if the queue is full.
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
//! A layer that needs other layers that are not its dependencies (because they are optional or
//! would form a dependency cycle) can store a [`RegistryRef`](prelude::RegistryRef). It is a weak
//! handle, so storing it in a layer does not keep the registry alive.
//!
//! ```
//! use plug::prelude::*;
//!
//! #[layer]
//! struct Metrics
//! {
//!     registry: RegistryRef,
//! }
//!
//! impl Metrics
//! {
//!     fn layer_count(&self) -> usize
//!     {
//!         [
//!             self.registry.contains::<Metrics>(),
//!             self.registry.contains::<String>(),
//!         ]
//!         .into_iter()
//!         .filter(|found| *found)
//!         .count()
//!     }
//! }
//!
//! let reg = registry![Metrics];
//! assert_eq!(1, reg.require::<Metrics>().layer_count());
//!
//! reg.insert(String::from("optional layer"));
//! assert_eq!(2, reg.require::<Metrics>().layer_count());
//! ```
//!
//! # Features
//!
//! * `macro` (default): the `layer` and `registry` macros.
//! * `logger`: a small logger setup, see the `logger` module.
//!
//! [`Registry`]: registry::Registry
//! [`Layer<T>`]: registry::Layer
//! [`Registry::builder`]: registry::Registry::builder
//! [`Registry::insert`]: registry::Registry::insert
//! [`Registry::get`]: registry::Registry::get
//! [`Registry::require`]: registry::Registry::require
//! [`Registry::shutdown`]: registry::Registry::shutdown
//! [`Registry::dispatch`]: registry::Registry::dispatch

// Lets the `layer` and `registry` macros refer to `::plug` inside of this crate, too.
extern crate self as plug;

/// Building registries from layers and their dependencies
pub mod builder;
/// Sending events to layers through the registry
pub mod dispatch;
/// Queued events between layers ([`EventEmitter`](event::EventEmitter), [`EventSubscriber`](event::EventSubscriber))
pub mod event;
/// Constructing layers ([`ConstructLayer`](layer_context::ConstructLayer))
pub mod layer_context;
/// The [`Registry`](registry::Registry) storing the layers
pub mod registry;

#[cfg(feature = "logger")]
pub mod logger;


pub use keep;
pub use plugmap;

#[cfg(feature = "macro")]
pub use proc_layer;

/// Compiles the examples in the README as doctests
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct ReadmeDoctests;


/// Everything needed to use `plug`: `use plug::prelude::*;`
pub mod prelude
{
    pub use crate::builder::{RegistryBuilder, ResolveError};
    pub use crate::dispatch::{Dispatch, DispatchFn, NoDispatch, SimpleDispatch};
    pub use crate::event::{EventEmitter, EventSubscriber};
    pub use crate::layer_context::{ConstructLayer, ConstructLayerEx, LayerInfo};
    pub use crate::registry::{Layer, Registry, RegistryRef};
    pub use keep::prelude::{Guard, Keep, WeakGuard};
    pub use plugmap::PlugMap;

    #[cfg(feature = "macro")]
    pub use proc_layer::{layer, registry};
}


/// Items used by the code the `layer` and `registry` macros generate. Not part of the public API.
#[doc(hidden)]
pub mod __private
{
    pub use crate::{
        dispatch::{Dispatch, DispatchFn, NoDispatch},
        event::{EventEmitter, EventSubscriber},
        layer_context::{ConstructLayer, ConstructLayerEx, LayerInfo},
        registry::{Layer, Registry},
    };
    pub use std::{default::Default, panic, vec::Vec};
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
        print!("\n");
        let reg = Registry::new();
        reg.insert_dispatching(Cat("Fleur"));
        reg.require::<Cat>().meow();
        assert_eq!(vec![Ok(())], reg.dispatch(&"Sleep".to_string()));
    }

    #[test]
    fn multiple_threads()
    {
        print!("\n");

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
            // .with::<A>() // Don't need to add A as it is a dependency of B
            .build()
            .expect("deps did not resolve");

        assert_eq!("Test", reg.require::<B>().data());
    }

    #[test]
    fn no_dispatch_reg()
    {
        let reg: Registry = Registry::new();
        reg.insert(String::from("Test"));
        // reg.dispatch(..); // this can never work, because a value of NoDispatch cannot be constructed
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

        print!("\n");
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

        print!("\n");
        assert!(reg.contains::<Chogath>());
        assert_eq!(1, reg.dispatch(&Action::Fight).len());
    }
}
