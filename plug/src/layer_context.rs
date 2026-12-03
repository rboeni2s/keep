use crate::{
    dispatch::{DispatchFn, NoDispatch},
    registry::Registry,
};
use keep::prelude::Guard;
use std::any::{TypeId, type_name};


type ConstructorFn<E, Err, Res> = Box<dyn Fn(&Registry<E, Err, Res>)>;


/// A layer (service) that can be constructed by a `Resolver`.
pub trait ConstructLayer<E = NoDispatch, Err = (), Res = ()>: Send + Sync + Sized + 'static
{
    /// Constructs the layer. All layers returned by `deps()` are already in `reg`.
    fn construct(reg: &Registry<E, Err, Res>) -> Self;

    /// The layers this layer depends on
    fn deps() -> Vec<LayerContext<E, Err, Res>>
    {
        vec![]
    }

    /// The function that handles events dispatched by the registry (`Registry::dispatch`).
    ///
    /// By default a layer does not take part in dispatching. To receive events return
    /// e.g. `Some(Self::layer_dispatch)` for a layer that implements `LayerDispatch`.
    fn dispatcher() -> Option<DispatchFn<Self, E, Err, Res>>
    {
        None
    }
}


/// Helper functions for all [`ConstructLayer`] implementations.
pub trait ConstructLayerEx<E, Err, Res>: ConstructLayer<E, Err, Res>
{
    fn ctx() -> LayerContext<E, Err, Res>
    where
        E: 'static,
        Err: 'static,
        Res: 'static,
    {
        LayerContext::new::<Self>()
    }

    fn type_context() -> TypeId
    {
        TypeId::of::<Self>()
    }
}

impl<T, E, Err, Res> ConstructLayerEx<E, Err, Res> for T where T: ConstructLayer<E, Err, Res> {}


/// Describes how to construct a layer and which layers it depends on.
pub struct LayerContext<E = NoDispatch, Err = (), Res = ()>
{
    type_id: TypeId,
    name: &'static str,

    /// Evaluated lazily: evaluating it eagerly would recurse forever on dependency cycles
    deps: fn() -> Vec<Self>,
    constructor: Guard<ConstructorFn<E, Err, Res>>,
}


impl<E, Err, Res> Clone for LayerContext<E, Err, Res>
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


impl<E, Err, Res> LayerContext<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    pub fn new<T: ConstructLayer<E, Err, Res>>() -> Self
    {
        let constructor: ConstructorFn<E, Err, Res> = Box::new(|reg: &Registry<E, Err, Res>| {
            reg.insert_with_dispatcher(T::construct(reg), T::dispatcher());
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


impl<E, Err, Res> LayerContext<E, Err, Res>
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
