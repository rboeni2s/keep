/// The default event type of a [`Registry`], which never dispatches.
///
/// `NoDispatch` has no values, so [`Registry::dispatch`] can not be called.
///
/// [`Registry`]: crate::registry::Registry
/// [`Registry::dispatch`]: crate::registry::Registry::dispatch
pub enum NoDispatch {}


/// Handles the events dispatched by a [`Registry<E, Err, Res>`].
///
/// A layer only receives events if it opts in, e.g. with `#[layer(dispatch = E)]` or
/// [`Registry::insert_dispatching`]. Registries with `Err = ()` and `Res = ()` only need
/// [`SimpleDispatch`].
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// struct Health(u32);
///
/// impl Dispatch<u32> for Health
/// {
///     type Error = &'static str;
///     type Response = u32;
///
///     fn dispatch(&self, damage: &u32) -> Result<u32, &'static str>
///     {
///         self.0.checked_sub(*damage).ok_or("dead")
///     }
/// }
///
/// let reg: Registry<u32, &'static str, u32> = Registry::new();
/// reg.insert_dispatching(Health(100));
/// assert_eq!(vec![Ok(61)], reg.dispatch(&39));
/// ```
///
/// [`Registry<E, Err, Res>`]: crate::registry::Registry
/// [`Registry::insert_dispatching`]: crate::registry::Registry::insert_dispatching
pub trait Dispatch<E>
{
    /// The error type `Err` of the registry.
    type Error;
    /// The response type `Res` of the registry.
    type Response;
    /// Handles `event` and returns this layer's entry of the results of `Registry::dispatch`.
    fn dispatch(&self, event: &E) -> Result<Self::Response, Self::Error>;
}


/// A simpler [`Dispatch`] for registries with `Err = ()` and `Res = ()`.
pub trait SimpleDispatch<E>
{
    /// Handles `event`, does nothing by default.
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


/// A function handling the events of a `Registry<E, Err, Res>` for a layer of type `T`.
///
/// Every [`Dispatch`] implementation (`T::dispatch`) and every closure that captures nothing
/// is a `DispatchFn`.
pub type DispatchFn<T, E, Err, Res> = fn(&T, &E) -> Result<Res, Err>;
