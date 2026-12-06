use crate::{
    builder::RegistryBuilder,
    dispatch::{Dispatch, DispatchFn, NoDispatch},
    thread::{ThreadSet, thread_name},
};
use keep::{Guard, WeakGuard};
use plugmap::PlugMap;
use std::{
    any::{Any, TypeId, type_name},
    sync::{Arc, Mutex, MutexGuard},
};


/// A shared handle to a layer stored in a [`Registry`].
pub type Layer<T> = Guard<T>;


type ErasedDispatch<E, Err, Res> = Box<dyn Fn(&E) -> Result<Res, Err> + Send + Sync>;


struct Entry<E, Err, Res>
{
    /// Always the `Layer<T>` of the type the entry is stored under.
    layer: Box<dyn Any + Send + Sync>,
    dispatch: Option<ErasedDispatch<E, Err, Res>>,
    shutdown: Option<Box<dyn Fn() + Send + Sync>>,
    threads: ThreadSet,
}


/// Stores one layer per type.
///
/// * Layers are looked up by their type with [`Registry::get`] and [`Registry::require`].
/// * Layers can receive events of type `E` through [`Registry::dispatch`].
/// * Layers shut down in reverse insertion order, see [`Registry::shutdown`]. A registry built by
///   [`Registry::builder`] inserts every layer after its dependencies.
/// * Layers can run threads that are joined when they shut down, see [`Registry::spawn`].
///
/// Clones of a registry share the same layers.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// let reg: Registry = Registry::new();
/// reg.insert(String::from("config"));
///
/// assert_eq!("config", *reg.require::<String>());
/// assert!(reg.get::<u32>().is_none());
/// ```
pub struct Registry<E = NoDispatch, Err = (), Res = ()>
{
    inner: Guard<Inner<E, Err, Res>>,
}


struct Inner<E, Err, Res>
{
    map: PlugMap<TypeId, Entry<E, Err, Res>>,
    order: Mutex<Vec<TypeId>>,

    /// `Inner::shutdown`, stored so that `Drop`, which lacks the `'static` bounds, can call it.
    shutdown: fn(&Inner<E, Err, Res>, Removal),
}


#[derive(Clone, Copy)]
enum Removal
{
    RemoveLayers,
    KeepLayers,
}


impl<E, Err, Res> Clone for Registry<E, Err, Res>
{
    fn clone(&self) -> Self
    {
        Self {
            inner: self.inner.clone(),
        }
    }
}


impl<E, Err, Res> Registry<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    /// Creates an empty registry.
    pub fn new() -> Self
    {
        Self {
            inner: Guard::new(Inner {
                map: PlugMap::new(),
                order: Mutex::new(Vec::new()),
                shutdown: Inner::shutdown,
            }),
        }
    }

    /// Returns a [`RegistryRef`], a weak handle to this registry.
    pub fn downgrade(&self) -> RegistryRef
    {
        RegistryRef {
            registry: Some(Arc::new(self.inner.downgrade())),
        }
    }

    /// Returns a [`RegistryBuilder`] that constructs layers together with their dependencies.
    pub fn builder() -> RegistryBuilder<E, Err, Res>
    {
        RegistryBuilder::new()
    }

    /// Inserts `layer` without dispatching and returns the replaced layer of the same type.
    ///
    /// Layers depending on the replaced layer keep using it.
    pub fn insert<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        self.insert_layer(layer, None, None)
    }

    /// Inserts `layer`, which receives dispatched events through its [`Dispatch`] implementation.
    ///
    /// Returns the replaced layer of the same type.
    pub fn insert_dispatching<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: Dispatch<E, Error = Err, Response = Res> + Send + Sync + 'static,
    {
        self.insert_layer(layer, Some(T::dispatch), None)
    }

    /// Inserts `layer`, which receives dispatched events through `dispatcher` if it is `Some`.
    ///
    /// Returns the replaced layer of the same type.
    pub fn insert_with_dispatcher<T>(
        &self,
        layer: T,
        dispatcher: Option<DispatchFn<T, E, Err, Res>>,
    ) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        self.insert_layer(layer, dispatcher, None)
    }

    pub(crate) fn insert_layer<T>(
        &self,
        layer: T,
        dispatcher: Option<DispatchFn<T, E, Err, Res>>,
        on_shutdown: Option<fn(&T)>,
    ) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        let layer = Layer::new(layer);

        let dispatch = dispatcher.map(|dispatcher| {
            let layer = layer.clone();
            Box::new(move |event: &E| dispatcher(&layer, event)) as ErasedDispatch<E, Err, Res>
        });

        let shutdown = on_shutdown.map(|on_shutdown| {
            let layer = layer.clone();
            Box::new(move || on_shutdown(&layer)) as Box<dyn Fn() + Send + Sync>
        });

        let entry = Entry {
            layer: Box::new(layer),
            dispatch,
            shutdown,
            threads: ThreadSet::default(),
        };

        let type_id = TypeId::of::<T>();
        let mut order = self.inner.lock_order();
        let old = self.inner.map.insert(type_id, entry);

        if old.is_none()
        {
            order.push(type_id);
        }

        old.map(|old| Inner::downcast(&old))
    }

    /// Returns the layer of type `T`, or `None` if the registry does not contain it.
    pub fn get<T: 'static>(&self) -> Option<Layer<T>>
    {
        let entry = self.inner.map.get(&TypeId::of::<T>())?;
        Some(Inner::downcast(&entry))
    }

    /// Returns the layer of type `T`.
    ///
    /// # Panics
    ///
    /// Panics if the registry does not contain a layer of type `T`.
    pub fn require<T: 'static>(&self) -> Layer<T>
    {
        let Some(layer) = self.get()
        else
        {
            panic!(
                "the layer `{}` is not present in the registry",
                type_name::<T>()
            );
        };

        layer
    }

    /// Returns `true` if the registry contains a layer of type `T`.
    pub fn contains<T: 'static>(&self) -> bool
    {
        self.inner.map.contains_key(&TypeId::of::<T>())
    }

    /// Calls `f` with the layer of type `T` on a new thread, which is joined when `T` shuts down.
    ///
    /// Returns `false` and does not call `f` if the registry does not contain `T` or `T` already
    /// shuts down. See [`Threads`] for the details of shutting down.
    ///
    /// [`Threads`]: crate::thread::Threads
    pub fn spawn<T, F>(&self, f: F) -> bool
    where
        T: Send + Sync + 'static,
        F: FnOnce(&Layer<T>) + Send + 'static,
    {
        let Some(entry) = self.inner.map.get(&TypeId::of::<T>())
        else
        {
            return false;
        };

        spawn_in_entry(&*entry.layer, &entry.threads, f)
    }

    /// Returns the number of layers.
    pub fn len(&self) -> usize
    {
        self.inner.map.len()
    }

    /// Returns `true` if the registry contains no layers.
    pub fn is_empty(&self) -> bool
    {
        self.inner.map.is_empty()
    }

    /// Sends `event` to all dispatching layers and returns their results in no particular order.
    pub fn dispatch(&self, event: &E) -> Vec<Result<Res, Err>>
    {
        let mut results = Vec::new();

        for entry in self.inner.map.values()
        {
            if let Some(dispatch) = &entry.dispatch
            {
                results.push(dispatch(event));
            }
        }

        results
    }

    /// Calls the shutdown hooks of all layers in reverse insertion order and removes the layers.
    ///
    /// The threads of a layer are joined after its shutdown hook and before its dependencies shut
    /// down. Threads spawned by a layer must end on their own, see [`Threads`].
    ///
    /// Removed layers are released with a short delay, like values replaced in a [`Keep<T>`].
    /// Dependencies are never dropped before the layers depending on them.
    ///
    /// The hooks run only once. Dropping the last handle to the registry runs them as well, so
    /// calling this is only necessary if layers keep the registry alive.
    ///
    /// [`Keep<T>`]: keep::Keep
    /// [`Threads`]: crate::thread::Threads
    pub fn shutdown(&self)
    {
        self.inner.shutdown(Removal::RemoveLayers);
    }
}


impl<E, Err, Res> Inner<E, Err, Res>
{
    fn lock_order(&self) -> MutexGuard<'_, Vec<TypeId>>
    {
        self.order.lock().unwrap_or_else(|e| e.into_inner())
    }
}


impl<E, Err, Res> Inner<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    fn shutdown(&self, removal: Removal)
    {
        let order = std::mem::take(&mut *self.lock_order());

        for type_id in order.into_iter().rev()
        {
            let entry = match removal
            {
                Removal::RemoveLayers => self.map.remove(&type_id),
                Removal::KeepLayers => self.map.get(&type_id),
            };

            let Some(entry) = entry.as_deref()
            else
            {
                continue;
            };

            entry.threads.stop();

            if let Some(on_shutdown) = &entry.shutdown
            {
                on_shutdown();
            }

            entry.threads.join();
        }
    }

    fn downcast<T: 'static>(entry: &Entry<E, Err, Res>) -> Layer<T>
    {
        entry
            .layer
            .downcast_ref::<Layer<T>>()
            .expect("registry entry does not match the type it is stored under")
            .clone()
    }
}


impl<E, Err, Res> Drop for Inner<E, Err, Res>
{
    fn drop(&mut self)
    {
        // Dropping the map frees the layers immediately, unlike the delayed release of `remove`.
        (self.shutdown)(self, Removal::KeepLayers);
    }
}


impl<E, Err, Resp> Default for Registry<E, Err, Resp>
where
    E: 'static,
    Err: 'static,
    Resp: 'static,
{
    fn default() -> Self
    {
        Self::new()
    }
}


/// Spawns `f` with the `Layer<T>` stored in `layer` on a thread of `threads`.
fn spawn_in_entry<T, F>(layer: &(dyn Any + Send + Sync), threads: &ThreadSet, f: F) -> bool
where
    T: Send + Sync + 'static,
    F: FnOnce(&Layer<T>) + Send + 'static,
{
    let layer = layer
        .downcast_ref::<Layer<T>>()
        .expect("registry entry does not match the type it is stored under")
        .clone();

    threads.spawn(thread_name::<T>(), move || f(&layer))
}


/// Type erased access to the layers of a registry.
trait Lookup: Send + Sync
{
    /// Calls `f` with the `Layer<T>` stored under `type_id` and its threads, if there is one.
    ///
    /// Returns `false` if the registry was dropped.
    fn with_layer(
        &self,
        type_id: TypeId,
        f: &mut dyn FnMut(&(dyn Any + Send + Sync), &ThreadSet),
    ) -> bool;

    fn is_alive(&self) -> bool;
}


impl<E, Err, Res> Lookup for WeakGuard<Inner<E, Err, Res>>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    fn with_layer(
        &self,
        type_id: TypeId,
        f: &mut dyn FnMut(&(dyn Any + Send + Sync), &ThreadSet),
    ) -> bool
    {
        let Some(inner) = self.upgrade()
        else
        {
            return false;
        };

        if let Some(entry) = inner.map.get(&type_id)
        {
            f(&*entry.layer, &entry.threads);
        }

        true
    }

    fn is_alive(&self) -> bool
    {
        self.upgrade().is_some()
    }
}


/// A weak handle to a registry that lets layers look up other layers at runtime.
///
/// It does not keep the registry alive, so layers can store it without creating a reference
/// cycle. Once the last [`Registry`] handle is dropped, lookups find nothing, which is already
/// the case while the shutdown hooks run. A `RegistryRef` works with registries of any event
/// type, but can not dispatch.
///
/// Prefer [`Layer<T>`] fields for layers that are always needed. `RegistryRef` is meant for
/// layers that are optional or would form a dependency cycle.
///
/// Created by [`Registry::downgrade`]. The `layer` macro fills fields of this type.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// let reg: Registry = Registry::new();
/// let weak = reg.downgrade();
///
/// reg.insert(39u32);
/// assert_eq!(Some(39), weak.get::<u32>().map(|n| *n));
///
/// drop(reg);
/// assert!(!weak.is_alive());
/// ```
#[derive(Clone, Default)]
pub struct RegistryRef
{
    /// `None` if the handle never belonged to a registry.
    registry: Option<Arc<dyn Lookup>>,
}


impl RegistryRef
{
    /// Returns the layer of type `T`, or `None` if it does not exist or the registry was dropped.
    pub fn get<T: 'static>(&self) -> Option<Layer<T>>
    {
        let mut layer = None;
        self.lookup::<T>(&mut layer);
        layer
    }

    /// Returns the layer of type `T`.
    ///
    /// # Panics
    ///
    /// Panics if the registry was dropped or does not contain a layer of type `T`.
    pub fn require<T: 'static>(&self) -> Layer<T>
    {
        let mut layer = None;

        if !self.lookup::<T>(&mut layer)
        {
            panic!(
                "can not get the layer `{}`, the registry was already dropped",
                type_name::<T>()
            );
        }

        let Some(layer) = layer
        else
        {
            panic!(
                "the layer `{}` is not present in the registry",
                type_name::<T>()
            );
        };

        layer
    }

    /// Returns `true` if the registry is alive and contains a layer of type `T`.
    pub fn contains<T: 'static>(&self) -> bool
    {
        self.get::<T>().is_some()
    }

    /// Calls `f` with the layer of type `T` on a new thread, which is joined when `T` shuts down.
    ///
    /// Returns `false` and does not call `f` if the registry was dropped, does not contain `T` or
    /// `T` already shuts down. [`Threads<T>`] does the same without naming `T` on every call.
    ///
    /// [`Threads<T>`]: crate::thread::Threads
    pub fn spawn<T, F>(&self, f: F) -> bool
    where
        T: Send + Sync + 'static,
        F: FnOnce(&Layer<T>) + Send + 'static,
    {
        let Some(registry) = &self.registry
        else
        {
            return false;
        };

        let mut f = Some(f);
        let mut spawned = false;

        registry.with_layer(TypeId::of::<T>(), &mut |layer, threads| {
            if let Some(f) = f.take()
            {
                spawned = spawn_in_entry(layer, threads, f);
            }
        });

        spawned
    }

    /// Returns `true` once the layer of type `T` shuts down, or if it is not in the registry.
    pub fn is_stopping<T: 'static>(&self) -> bool
    {
        let Some(registry) = &self.registry
        else
        {
            return true;
        };

        let mut stopping = true;
        registry.with_layer(TypeId::of::<T>(), &mut |_, threads| {
            stopping = threads.is_stopping();
        });

        stopping
    }

    /// Returns `false` once the registry was dropped.
    pub fn is_alive(&self) -> bool
    {
        self.registry
            .as_ref()
            .is_some_and(|registry| registry.is_alive())
    }

    /// Stores the layer of type `T` in `out` and returns `false` if the registry was dropped.
    fn lookup<T: 'static>(&self, out: &mut Option<Layer<T>>) -> bool
    {
        let Some(registry) = &self.registry
        else
        {
            return false;
        };

        registry.with_layer(TypeId::of::<T>(), &mut |layer, _| {
            let layer = layer
                .downcast_ref::<Layer<T>>()
                .expect("registry entry does not match the type it is stored under");

            *out = Some(layer.clone());
        })
    }
}


impl std::fmt::Debug for RegistryRef
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_struct("RegistryRef")
            .field("alive", &self.is_alive())
            .finish()
    }
}
