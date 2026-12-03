/// The default event type of a registry: a registry with this event type never dispatches.
///
/// `NoDispatch` has no values, so `Registry::dispatch` can not be called.
pub enum NoDispatch {}


/// Handles events dispatched by a registry (see `Registry::dispatch`).
pub trait LayerDispatch<E>
{
    type Error;
    type Response;
    fn layer_dispatch(&self, event: &E) -> Result<Self::Response, Self::Error>;
}


/// A simplified [`LayerDispatch`] for registries with `Err = ()` and `Res = ()`.
pub trait SimpleDispatch<E>
{
    fn simple_dispatch(&self, _event: &E) {}
}


impl<E, T: SimpleDispatch<E>> LayerDispatch<E> for T
{
    type Error = ();
    type Response = ();

    fn layer_dispatch(&self, event: &E) -> Result<Self::Response, Self::Error>
    {
        self.simple_dispatch(event);
        Ok(())
    }
}


/// A function that handles the events of a `Registry<E, Err, Res>` for a layer of type `T`.
///
/// Any `LayerDispatch` implementation can be used as `DispatchFn` (`T::layer_dispatch`),
/// as well as closures that do not capture anything.
pub type DispatchFn<T, E, Err, Res> = fn(&T, &E) -> Result<Res, Err>;
