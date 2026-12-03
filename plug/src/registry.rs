use crate::{
    builder::RegistryBuilder,
    dispatch::{Dispatch, DispatchFn, NoDispatch},
};
use keep::{Guard, WeakGuard};
use plugmap::PlugMap;
use std::{
    any::{Any, TypeId, type_name},
    sync::{Arc, Mutex},
};


/// A handle to a layer stored in a registry
pub type Layer<T> = Guard<T>;


/// A type erased dispatch function bound to a specific layer
type ErasedDispatch<E, Err, Res> = Box<dyn Fn(&E) -> Result<Res, Err> + Send + Sync>;


/// A layer stored in the registry
struct Entry<E, Err, Res>
{
    /// Always a `Layer<T>` where `T` is the type the entry is stored under
    layer: Box<dyn Any + Send + Sync>,

    /// `None` if the layer does not take part in dispatching
    dispatch: Option<ErasedDispatch<E, Err, Res>>,

    /// Called when the layer is shut down
    shutdown: Option<Box<dyn Fn() + Send + Sync>>,
}


/// Stores one layer (service) per type.
///
/// * Layers are looked up by their type (`get::<T>()`, `require::<T>()`).
/// * Layers can optionally receive events of type `E` through [`Registry::dispatch`].
/// * Layers are shut down in the reverse order they were inserted in (see [`Registry::shutdown`]).
///   A registry built by [`Registry::builder`] inserts layers after their dependencies,
///   so every layer is shut down before the layers it depends on.
///
/// Cloning a registry creates another handle to the *same* registry.
pub struct Registry<E = NoDispatch, Err = (), Res = ()>
{
    inner: Guard<Inner<E, Err, Res>>,
}


struct Inner<E, Err, Res>
{
    map: PlugMap<TypeId, Entry<E, Err, Res>>,

    /// The types of all layers in insertion order
    order: Mutex<Vec<TypeId>>,

    /// `Inner::shutdown`. Stored as function pointer so that `Drop` (which can not
    /// have the `'static` bounds `shutdown` needs) can call it.
    shutdown: fn(&Inner<E, Err, Res>, bool),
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
    /// Creates an empty registry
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

    /// Returns a weak handle to this registry that layers can store to look up other layers.
    ///
    /// See [`RegistryRef`].
    pub fn downgrade(&self) -> RegistryRef
    {
        RegistryRef {
            registry: Some(Arc::new(self.inner.downgrade())),
        }
    }

    /// Returns a builder that constructs layers together with their dependencies.
    pub fn builder() -> RegistryBuilder<E, Err, Res>
    {
        RegistryBuilder::new()
    }

    /// Inserts `layer`. The layer does not receive dispatched events.
    ///
    /// Returns the layer of the same type that was replaced, if there was one.
    /// Layers that depend on the replaced layer keep using the replaced one.
    pub fn insert<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        self.insert_layer(layer, None, None)
    }

    /// Inserts `layer`, which receives dispatched events through its `Dispatch` implementation.
    ///
    /// See [`Registry::insert`].
    pub fn insert_dispatching<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: Dispatch<E, Error = Err, Response = Res> + Send + Sync + 'static,
    {
        self.insert_layer(layer, Some(T::dispatch), None)
    }

    /// Inserts `layer`. If `dispatcher` is `Some`, it is called with the layer for every dispatched event.
    ///
    /// See [`Registry::insert`].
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

    /// Returns the layer of type `T`, or `None` if the registry does not contain such a layer.
    pub fn get<T: 'static>(&self) -> Option<Layer<T>>
    {
        self.inner
            .map
            .get(&TypeId::of::<T>())
            .map(|entry| Inner::downcast(&entry))
    }

    /// Returns the layer of type `T`.
    ///
    /// # Panics
    /// Panics if the registry does not contain a layer of type `T`.
    pub fn require<T: 'static>(&self) -> Layer<T>
    {
        self.get().unwrap_or_else(|| {
            panic!(
                "the layer `{}` is not present in the registry",
                type_name::<T>()
            )
        })
    }

    /// Returns true if the registry contains a layer of type `T`
    pub fn contains<T: 'static>(&self) -> bool
    {
        self.inner.map.contains_key(&TypeId::of::<T>())
    }

    /// Returns the number of layers in the registry
    pub fn len(&self) -> usize
    {
        self.inner.map.len()
    }

    /// Returns true if the registry contains no layers
    pub fn is_empty(&self) -> bool
    {
        self.inner.map.is_empty()
    }

    /// Sends `event` to all layers that take part in dispatching and returns their results.
    ///
    /// The order of the results is unspecified.
    pub fn dispatch(&self, event: &E) -> Vec<Result<Res, Err>>
    {
        self.inner
            .map
            .values()
            .filter_map(|entry| entry.dispatch.as_ref().map(|dispatch| dispatch(event)))
            .collect()
    }

    /// Shuts down all layers in the reverse order they were inserted in and removes them.
    ///
    /// Every layer's shutdown hook (`ConstructLayer::on_shutdown`) is called, then the layers are
    /// removed from the registry. Like values replaced in a `Keep`, removed layers are released
    /// with a short delay (see `keep::flush`). A layer is dropped once nothing holds a `Layer<T>`
    /// to it anymore, so dependencies are never dropped before the layers depending on them.
    ///
    /// The shutdown hooks are called automatically when the last handle to the registry is dropped.
    /// Calling `shutdown` explicitly is necessary if layers hold handles to the registry itself.
    /// The hooks are called only once.
    pub fn shutdown(&self)
    {
        self.inner.shutdown(true);
    }
}


impl<E, Err, Res> Inner<E, Err, Res>
{
    fn lock_order(&self) -> std::sync::MutexGuard<'_, Vec<TypeId>>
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
    /// Calls the shutdown hooks in reverse insertion order and removes the layers if `remove` is set
    fn shutdown(&self, remove: bool)
    {
        let order = std::mem::take(&mut *self.lock_order());

        for type_id in order.into_iter().rev()
        {
            let entry = match remove
            {
                true => self.map.remove(&type_id),
                false => self.map.get(&type_id),
            };

            if let Some(on_shutdown) = entry.as_ref().and_then(|e| e.shutdown.as_ref())
            {
                on_shutdown();
            }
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
        // Nobody can access the map anymore, so it frees the layers immediately when it is dropped
        // (instead of the delayed release of `remove`).
        (self.shutdown)(self, false);
    }
}


/// Type erased access to a registry's layers, implemented for `WeakGuard<Inner<..>>`.
trait Lookup: Send + Sync
{
    /// Calls `f` with the entry's `Layer<T>` (as `dyn Any`) if the layer exists.
    ///
    /// Returns false if the registry was already dropped.
    fn with_layer(&self, type_id: TypeId, f: &mut dyn FnMut(&dyn Any)) -> bool;
}


impl<E, Err, Res> Lookup for WeakGuard<Inner<E, Err, Res>>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    fn with_layer(&self, type_id: TypeId, f: &mut dyn FnMut(&dyn Any)) -> bool
    {
        let Some(inner) = self.upgrade()
        else
        {
            return false;
        };

        if let Some(entry) = inner.map.get(&type_id)
        {
            f(&*entry.layer);
        }

        true
    }
}


/// A weak handle to a registry, for layers that need to look up other layers at runtime.
///
/// * Created by [`Registry::downgrade`]. The `layer` macro fills fields of type `RegistryRef`
///   automatically.
/// * Does not keep the registry alive, so a layer can store it without creating a reference
///   cycle. Once the last `Registry` handle is gone, lookups return `None`
///   (this is already the case while the shutdown hooks run).
/// * Works with registries of any event type. It only looks up layers and can not dispatch.
///
/// Prefer `Layer<T>` fields for layers that are always needed: those are dependencies and are
/// guaranteed to exist. `RegistryRef` is for layers that are optional, are looked up lazily, or
/// would form a dependency cycle.
#[derive(Clone)]
pub struct RegistryRef
{
    /// `None` for a handle that never belonged to a registry (see `Default`)
    registry: Option<Arc<dyn Lookup>>,
}


impl RegistryRef
{
    /// Returns the layer of type `T`, or `None` if the registry does not contain such a layer
    /// or was already dropped.
    pub fn get<T: 'static>(&self) -> Option<Layer<T>>
    {
        let mut layer = None;
        self.lookup::<T>(&mut layer);
        layer
    }

    /// Returns the layer of type `T`.
    ///
    /// # Panics
    /// Panics if the registry does not contain a layer of type `T` or was already dropped.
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

        layer.unwrap_or_else(|| {
            panic!(
                "the layer `{}` is not present in the registry",
                type_name::<T>()
            )
        })
    }

    /// Returns true if the registry is still alive and contains a layer of type `T`
    pub fn contains<T: 'static>(&self) -> bool
    {
        let mut found = false;

        if let Some(registry) = &self.registry
        {
            registry.with_layer(TypeId::of::<T>(), &mut |_| found = true);
        }

        found
    }

    /// Returns false once the registry was dropped
    pub fn is_alive(&self) -> bool
    {
        self.registry
            .as_ref()
            .is_some_and(|registry| registry.with_layer(TypeId::of::<()>(), &mut |_| {}))
    }

    /// Stores the layer of type `T` in `out`. Returns false if the registry is gone.
    fn lookup<T: 'static>(&self, out: &mut Option<Layer<T>>) -> bool
    {
        let Some(registry) = &self.registry
        else
        {
            return false;
        };

        registry.with_layer(TypeId::of::<T>(), &mut |layer| {
            *out = Some(
                layer
                    .downcast_ref::<Layer<T>>()
                    .expect("registry entry does not match the type it is stored under")
                    .clone(),
            );
        })
    }
}


impl Default for RegistryRef
{
    /// A handle that does not belong to any registry (it behaves like one of a dropped registry)
    fn default() -> Self
    {
        Self { registry: None }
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
