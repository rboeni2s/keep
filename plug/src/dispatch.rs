/// The default event type of a registry: a registry with this event type never dispatches.
///
/// `NoDispatch` has no values, so `Registry::dispatch` can not be called.
pub enum NoDispatch {}


/// Handles events dispatched by a registry (see `Registry::dispatch`).
///
/// A layer only receives events if it opts in: with `#[layer(dispatch = E)]`,
/// [`Registry::insert_dispatching`](crate::registry::Registry::insert_dispatching) or
/// [`ConstructLayer::dispatcher`](crate::layer_context::ConstructLayer::dispatcher).
/// For registries with `Err = ()` and `Res = ()`, implementing [`SimpleDispatch`] is enough.
pub trait Dispatch<E>
{
    /// The error type of the registry (`Registry<E, Err, Res>`)
    type Error;
    /// The response type of the registry (`Registry<E, Err, Res>`)
    type Response;
    /// Handles `event`. The result is part of the `Vec` returned by `Registry::dispatch`.
    fn dispatch(&self, event: &E) -> Result<Self::Response, Self::Error>;
}


/// A simplified [`Dispatch`] for registries with `Err = ()` and `Res = ()`.
pub trait SimpleDispatch<E>
{
    /// Handles `event`. Does nothing by default.
    fn simple_dispatch(&self, _event: &E) {}
}


impl<E, T: SimpleDispatch<E>> Dispatch<E> for T
{
    type Error = ();
    type Response = ();

    fn dispatch(&self, event: &E) -> Result<Self::Response, Self::Error>
    {
        self.simple_dispatch(event);
        Ok(())
    }
}


/// A function that handles the events of a `Registry<E, Err, Res>` for a layer of type `T`.
///
/// Any `Dispatch` implementation can be used as `DispatchFn` (`T::dispatch`),
/// as well as closures that do not capture anything.
pub type DispatchFn<T, E, Err, Res> = fn(&T, &E) -> Result<Res, Err>;
