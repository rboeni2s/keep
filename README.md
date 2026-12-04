# plug

`plug` splits the backend of an application into small, independent layers. Layers are plain
structs. A registry constructs them in dependency order, shares them between threads and shuts
them down again.

| Crate | Content |
|---|---|
| [`plug`](plug) | Layers, the registry, dispatching and events. Re-exports the other two crates. |
| [`keep`](keep) | `Guard<T>`, a reference counted handle like `Arc<T>`, and `Keep<T>`, a value that threads read and replace without locks. |
| [`plugmap`](plugmap) | `PlugMap<K, V>`, a concurrent hash map optimized for reading. |

## Example

```rust
use plug::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct UserId(u32);

#[layer]
struct Db
{
    users: PlugMap<UserId, String>,
}

#[layer]
struct Users
{
    db: Layer<Db>,

    #[value = Keep::new(0)]
    next_id: Keep<u32>,
}

impl Users
{
    fn register(&self, name: &str) -> UserId
    {
        let id = UserId(*self.next_id.update(|id| id + 1));
        self.db.users.insert(id, name.to_string());
        id
    }

    fn name(&self, id: UserId) -> Option<String>
    {
        let name = self.db.users.get(&id)?;
        Some(name.to_string())
    }
}

fn main()
{
    let registry = registry![Users];

    let reg = registry.clone();
    let id = std::thread::spawn(move || reg.require::<Users>().register("Gwen"))
        .join()
        .unwrap();

    assert_eq!(Some("Gwen".to_string()), registry.require::<Users>().name(id));
}
```

`registry![Users]` constructs `Db` first, because `Users` depends on it.

## Layers

The type of a field in a `#[layer]` struct determines what it is initialized with:

| Field | Initialized with |
|---|---|
| `Layer<T>` | the layer `T`, which becomes a dependency |
| `EventSubscriber<E>` | a subscription to the `EventEmitter<E>` layer, `#[event(capacity = N)]` sets the queue size |
| `RegistryRef` | a weak handle to the registry, to look up other layers at runtime |
| `Threads<Self>` | spawns threads with a handle to the layer, joined when the layer shuts down |
| `#[provided]` | a value passed to `RegistryBuilder::provide`, e.g. a handle to the UI |
| `#[value = expr]` | `expr`, which can use `reg`, dependencies and the fields declared before it |
| anything else | `Default::default()` |

Arguments of `#[layer(..)]`:

- `dispatch = E` makes the layer receive the events of a `Registry<E>` through its `Dispatch<E>`
  implementation. `error = Err` and `response = Res` set the other registry types.
- `init = Self::setup` runs after construction, before the layer is in the registry.
- `start = Self::start` runs once the registry is built, with a `&Layer<Self>`.
- `spawn = Self::run` runs on a thread of the layer after `start`.
- `shutdown = Self::stop` runs when the registry shuts down, in reverse dependency order. The
  `EventSubscriber` fields of the layer are closed before and its threads joined after it.

Without the macros, layers implement `ConstructLayer` and registries are built with
`Registry::builder().with::<Users>().build()`, which returns an error on dependency cycles
instead of panicking.

## Documentation and examples

`cargo doc -p plug --open` shows the full documentation. The examples run with:

```bash
cargo run -p plug --example simple
cargo run -p plug --example events
```

## Features of `plug`

- `macro` (default) enables the `layer` and `registry!` macros.
- `logger` enables a small `fern` based logger setup in `plug::logger`.

## Requirements

`plug` builds on stable Rust with edition 2024.
