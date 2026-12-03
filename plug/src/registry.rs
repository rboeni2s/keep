use crate::dispatch::{DispatchFn, LayerDispatch, NoDispatch};
use keep::Guard;
use plugmap::PlugMap;
use std::any::{Any, TypeId, type_name};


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
}


/// Stores one layer (service) per type.
///
/// * Layers are looked up by their type (`get::<T>()`).
/// * Layers can optionally receive events of type `E` through [`Registry::dispatch`].
///
/// Cloning a registry creates another handle to the *same* registry.
pub struct Registry<E = NoDispatch, Err = (), Res = ()>
{
    map: PlugMap<TypeId, Entry<E, Err, Res>>,
}


impl<E, Err, Res> Clone for Registry<E, Err, Res>
{
    fn clone(&self) -> Self
    {
        Self {
            map: self.map.clone(),
        }
    }
}


impl<E, Err, Res> Registry<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    pub fn new() -> Self
    {
        Self {
            map: PlugMap::new(),
        }
    }

    /// Inserts `layer`. The layer does not receive dispatched events.
    ///
    /// Returns the layer of the same type that was replaced, if there was one.
    pub fn insert<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        self.insert_with_dispatcher(layer, None)
    }

    /// Inserts `layer`, which receives dispatched events through its `LayerDispatch` implementation.
    ///
    /// Returns the layer of the same type that was replaced, if there was one.
    pub fn insert_dispatching<T>(&self, layer: T) -> Option<Layer<T>>
    where
        T: LayerDispatch<E, Error = Err, Response = Res> + Send + Sync + 'static,
    {
        self.insert_with_dispatcher(layer, Some(T::layer_dispatch))
    }

    /// Inserts `layer`. If `dispatcher` is `Some`, it is called with the layer for every dispatched event.
    ///
    /// Returns the layer of the same type that was replaced, if there was one.
    pub fn insert_with_dispatcher<T>(
        &self,
        layer: T,
        dispatcher: Option<DispatchFn<T, E, Err, Res>>,
    ) -> Option<Layer<T>>
    where
        T: Send + Sync + 'static,
    {
        let layer = Layer::new(layer);

        let dispatch = dispatcher.map(|dispatcher| {
            let layer = layer.clone();
            Box::new(move |event: &E| dispatcher(&layer, event)) as ErasedDispatch<E, Err, Res>
        });

        let entry = Entry {
            layer: Box::new(layer),
            dispatch,
        };

        self.map
            .insert(TypeId::of::<T>(), entry)
            .map(|old| Self::downcast(&old))
    }

    /// Returns the layer of type `T`, or `None` if the registry does not contain such a layer.
    pub fn get<T: 'static>(&self) -> Option<Layer<T>>
    {
        self.map
            .get(&TypeId::of::<T>())
            .map(|entry| Self::downcast(&entry))
    }

    /// Returns the layer of type `T`.
    ///
    /// # Panics
    /// Panics if the registry does not contain a layer of type `T`.
    pub fn get_unchecked<T: 'static>(&self) -> Layer<T>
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
        self.map.contains_key(&TypeId::of::<T>())
    }

    /// Sends `event` to all layers that take part in dispatching and returns their results.
    ///
    /// The order of the results is unspecified.
    pub fn dispatch(&self, event: &E) -> Vec<Result<Res, Err>>
    {
        self.map
            .values()
            .filter_map(|entry| entry.dispatch.as_ref().map(|dispatch| dispatch(event)))
            .collect()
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
