use crate::dispatch::{LayerDispatch, NoDispatch};
use keep::Guard;
use plugmap::PlugMap;
use std::any::TypeId;


pub type Layer<T> = Guard<Box<T>>;


/// How layers are stored inside of the registry
pub(crate) type DynLayer<E, Err, Res> =
    Box<dyn LayerDispatch<E, Error = Err, Response = Res> + Send + Sync>;


pub struct Registry<E = NoDispatch, Err = (), Res = ()>
{
    map: PlugMap<TypeId, DynLayer<E, Err, Res>>,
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

    pub fn insert<T>(&self, layer: T)
    where
        T: LayerDispatch<E, Error = Err, Response = Res> + Send + Sync + 'static,
    {
        let layer: DynLayer<E, Err, Res> = Box::new(layer);
        self.map.insert(TypeId::of::<T>(), layer);
    }

    pub fn get<T>(&self) -> Option<Layer<T>>
    where
        T: LayerDispatch<E, Error = Err, Response = Res> + 'static,
    {
        // TODO: This transmute relies on the memory layout of `Box<dyn ..>` and frees
        //       the layer with a wrong layout if a `Layer<T>` outlives its registry entry.
        //       Replace it with a proper downcast.
        self.map.get(&TypeId::of::<T>()).map(|f| unsafe {
            std::mem::transmute::<Guard<DynLayer<E, Err, Res>>, Guard<Box<T>>>(f)
        })
    }

    pub fn get_unchecked<T>(&self) -> Layer<T>
    where
        T: LayerDispatch<E, Error = Err, Response = Res> + 'static,
    {
        self.get::<T>().expect("Layer was not present in map")
    }

    /// Inserts a boxed layer into the registry
    ///
    /// # Safety
    /// The caller must ensure that `type_id` matches the actual TypeId of the
    /// boxed type of `layer`.
    pub unsafe fn insert_by(
        &self,
        layer: DynLayer<E, Err, Res>,
        type_id: TypeId,
    )
    {
        self.map.insert(type_id, layer);
    }

    pub fn dispatch(&self, event: &E) -> Vec<Result<Res, Err>>
    {
        let mut results = vec![];

        for layer in &self.map
        {
            results.push(layer.as_ref().as_ref().layer_dispatch(event));
        }

        results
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
