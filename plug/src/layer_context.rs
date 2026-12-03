use crate::{
    dispatch::{DispatchFn, NoDispatch},
    registry::Registry,
};
use keep::prelude::Guard;
use std::any::{TypeId, type_name};


type ConstructorFn<E, Err, Res> = Box<dyn Fn(&Registry<E, Err, Res>)>;


/// A layer (service) that can be constructed by a [`RegistryBuilder`](crate::builder::RegistryBuilder).
///
/// Usually implemented by the [`layer`](crate::prelude::layer) macro. A manual implementation:
///
/// ```
/// use plug::prelude::*;
///
/// struct Db;
///
/// impl ConstructLayer for Db
/// {
///     fn construct(_reg: &Registry) -> Self
///     {
///         Db
///     }
/// }
///
/// struct Users
/// {
///     db: Layer<Db>,
/// }
///
/// impl ConstructLayer for Users
/// {
///     fn construct(reg: &Registry) -> Self
///     {
///         // `Db` is a dependency, so it was constructed before
///         Users { db: reg.require() }
///     }
///
///     fn deps() -> Vec<LayerInfo>
///     {
///         vec![Db::info()]
///     }
/// }
///
/// let reg = Registry::builder().with::<Users>().build().unwrap();
/// assert!(reg.contains::<Db>());
/// ```
///
/// The type parameters are the types of the registry the layer is constructed in
/// (see [`Registry`]). A layer that works in every registry implements
/// `ConstructLayer<E, Err, Res>` for all `E`, `Err` and `Res`.
pub trait ConstructLayer<E = NoDispatch, Err = (), Res = ()>:
    Send + Sync + Sized + 'static
{
    /// Constructs the layer. All layers returned by `deps()` are already in `reg`.
    fn construct(reg: &Registry<E, Err, Res>) -> Self;

    /// The layers this layer depends on
    fn deps() -> Vec<LayerInfo<E, Err, Res>>
    {
        vec![]
    }

    /// The function that handles events dispatched by the registry (`Registry::dispatch`).
    ///
    /// By default a layer does not take part in dispatching. To receive events return
    /// e.g. `Some(Self::dispatch)` for a layer that implements `Dispatch`.
    fn dispatcher() -> Option<DispatchFn<Self, E, Err, Res>>
    {
        None
    }

    /// Called when the registry shuts down (see `Registry::shutdown`).
    ///
    /// Layers are shut down in reverse dependency order: when this is called,
    /// all layers depending on this layer were already shut down.
    fn on_shutdown(&self) {}
}


/// Helper functions for all [`ConstructLayer`] implementations.
pub trait ConstructLayerEx<E, Err, Res>: ConstructLayer<E, Err, Res>
{
    /// Returns the [`LayerInfo`] of this layer, e.g. to list it in another layer's `deps()`.
    fn info() -> LayerInfo<E, Err, Res>
    where
        E: 'static,
        Err: 'static,
        Res: 'static,
    {
        LayerInfo::new::<Self>()
    }
}

impl<T, E, Err, Res> ConstructLayerEx<E, Err, Res> for T where T: ConstructLayer<E, Err, Res> {}


/// Describes how to construct a layer and which layers it depends on.
pub struct LayerInfo<E = NoDispatch, Err = (), Res = ()>
{
    type_id: TypeId,
    name: &'static str,

    /// Evaluated lazily: evaluating it eagerly would recurse forever on dependency cycles
    deps: fn() -> Vec<Self>,
    constructor: Guard<ConstructorFn<E, Err, Res>>,
}


impl<E, Err, Res> Clone for LayerInfo<E, Err, Res>
{
    fn clone(&self) -> Self
    {
        Self {
            type_id: self.type_id,
            name: self.name,
            deps: self.deps,
            constructor: self.constructor.clone(),
        }
    }
}


impl<E, Err, Res> LayerInfo<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    /// Describes the layer `T`, same as `T::info()`
    pub fn new<T: ConstructLayer<E, Err, Res>>() -> Self
    {
        let constructor: ConstructorFn<E, Err, Res> = Box::new(|reg: &Registry<E, Err, Res>| {
            reg.insert_layer(
                T::construct(reg),
                T::dispatcher(),
                Some(<T as ConstructLayer<E, Err, Res>>::on_shutdown),
            );
        });

        Self {
            type_id: TypeId::of::<T>(),
            name: type_name::<T>(),
            deps: T::deps,
            constructor: Guard::new(constructor),
        }
    }

    pub(crate) fn insert_into_reg(&self, reg: &Registry<E, Err, Res>)
    {
        (self.constructor)(reg);
    }
}


impl<E, Err, Res> LayerInfo<E, Err, Res>
{
    pub(crate) fn deps(&self) -> Vec<Self>
    {
        (self.deps)()
    }

    pub(crate) fn id(&self) -> TypeId
    {
        self.type_id
    }

    /// The type name of the layer
    pub fn name(&self) -> &'static str
    {
        self.name
    }
}
