use crate::{
    dispatch::{DispatchFn, NoDispatch},
    registry::Registry,
};
use keep::prelude::Guard;
use std::any::{TypeId, type_name};


type ConstructorFn<E, Err, Res> = Box<dyn Fn(&Registry<E, Err, Res>)>;


/// A layer that a [`RegistryBuilder`] can construct.
///
/// Usually implemented by the [`layer`] macro. The type parameters are the types of the
/// [`Registry`] the layer is constructed in. A layer that works in every registry implements
/// `ConstructLayer<E, Err, Res>` for all `E`, `Err` and `Res`.
///
/// # Examples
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
/// [`RegistryBuilder`]: crate::builder::RegistryBuilder
/// [`layer`]: crate::prelude::layer
pub trait ConstructLayer<E = NoDispatch, Err = (), Res = ()>:
    Send + Sync + Sized + 'static
{
    /// Constructs the layer. All layers returned by `deps` are already in `reg`.
    fn construct(reg: &Registry<E, Err, Res>) -> Self;

    /// Returns the layers this layer depends on.
    fn deps() -> Vec<LayerInfo<E, Err, Res>>
    {
        vec![]
    }

    /// Returns the function that handles the events of `Registry::dispatch`.
    ///
    /// By default a layer does not receive events. A layer implementing [`Dispatch`] opts in
    /// by returning `Some(Self::dispatch)`.
    ///
    /// [`Dispatch`]: crate::dispatch::Dispatch
    fn dispatcher() -> Option<DispatchFn<Self, E, Err, Res>>
    {
        None
    }

    /// Runs when the registry shuts down, after all layers depending on this layer shut down.
    fn on_shutdown(&self) {}
}


/// Provides helper functions for all [`ConstructLayer`] implementations.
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


/// Describes how a layer is constructed and which layers it depends on.
pub struct LayerInfo<E = NoDispatch, Err = (), Res = ()>
{
    type_id: TypeId,
    name: &'static str,

    /// Evaluated lazily, because evaluating it eagerly recurses forever on dependency cycles.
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
    /// Describes the layer `T`, same as `T::info()`.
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

    /// Returns the type name of the layer.
    pub fn name(&self) -> &'static str
    {
        self.name
    }
}
