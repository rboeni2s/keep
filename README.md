# plug: split an application backend into layers

`plug` helps to split the backend of an application into small, independent *layers*
(services) that depend on each other. Layers are plain structs. A registry constructs
them in dependency order, shares them between threads and shuts them down again.

The toolkit consists of three crates:

| Crate | Content |
|---|---|
| [`plug`](plug) | Layers, the registry, dispatching and events. Re-exports the other two crates. |
| [`keep`](keep) | `Guard<T>` (a reference counted handle like `Arc<T>`) and `Keep<T>` (a value that many threads can read and replace without locks). |
| [`plugmap`](plugmap) | `PlugMap<K, V>`, a concurrent hash map optimized for reading. |

## Example

```rust
use plug::prelude::*;

/// A "database" layer. Fields without attribute are initialized with `Default::default()`.
#[layer]
struct Db
{
    users: PlugMap<u32, String>,
}

/// A layer depending on `Db`: fields of type `Layer<T>` are dependencies.
#[layer]
struct Users
{
    db: Layer<Db>,

    #[value = Keep::new(1)]
    next_id: Keep<u32>,
}

impl Users
{
    fn register(&self, name: &str) -> u32
    {
        let id = *self.next_id.update(|id| id + 1);
        self.db.users.insert(id, name.to_string());
        id
    }

    fn name(&self, id: u32) -> Option<String>
    {
        self.db.users.get(&id).map(|name| name.to_string())
    }
}

fn main()
{
    // Constructs `Db` and then `Users`
    let registry = registry![Users];

    // Registries and layers can be shared between threads
    let reg = registry.clone();
    let id = std::thread::spawn(move || reg.require::<Users>().register("Gwen"))
        .join()
        .unwrap();

    assert_eq!(Some("Gwen".to_string()), registry.require::<Users>().name(id));
}
```

## What layers can do

The role of a field in a `#[layer]` struct is determined by its type:

| Field | Initialized with |
|---|---|
| `Layer<T>` | the layer `T`, which becomes a dependency |
| `EventSubscriber<E>` | a subscription to the `EventEmitter<E>` layer, `#[event(capacity = N)]` sets the queue size |
| `RegistryRef` | a weak handle to the registry, to look up other layers at runtime |
| `#[value = expr]` | `expr`, which can use `reg`, dependencies and fields declared before it |
| anything else | `Default::default()` |

Arguments of `#[layer(..)]`:

* `dispatch = E` (and optionally `error = Err`, `response = Res`): the layer receives the
  events of a `Registry<E, Err, Res>` through its `Dispatch<E>` implementation.
* `init = Self::start`: called with `&mut self` after construction.
* `shutdown = Self::stop`: called when the registry shuts down. Layers shut down in reverse
  dependency order.

Without the macros, layers implement `ConstructLayer` and registries are built with
`Registry::builder().with::<Users>().build()`, which reports dependency cycles as an error
instead of panicking.

The crate documentation (`cargo doc -p plug --open`) explains everything in detail.
Runnable examples are in [`plug/examples`](plug/examples):

```bash
cargo run -p plug --example simple
cargo run -p plug --example events
```

## Features of `plug`

* `macro` (default): the `layer` and `registry!` macros
* `logger`: a small `fern` based logger setup (`plug::logger::init()`)

## Requirements

Builds on stable Rust (edition 2024).
