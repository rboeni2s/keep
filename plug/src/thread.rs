use crate::registry::{Layer, RegistryRef};
use std::{
    marker::PhantomData,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};


/// The threads of one layer. Stored in the registry entry of the layer.
#[derive(Default)]
pub(crate) struct ThreadSet
{
    handles: Mutex<Vec<JoinHandle<()>>>,
    stopping: AtomicBool,
}


impl ThreadSet
{
    /// Spawns `f` on a new thread and returns `false` if the layer already stops.
    pub(crate) fn spawn(&self, name: &str, f: impl FnOnce() + Send + 'static) -> bool
    {
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());

        // Checked under the lock, so no thread is spawned after `join` took the handles.
        if self.stopping.load(Ordering::Acquire)
        {
            return false;
        }

        handles.retain(|handle| !handle.is_finished());

        let handle = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(f)
            .expect("failed to spawn a layer thread");

        handles.push(handle);
        true
    }

    pub(crate) fn is_stopping(&self) -> bool
    {
        self.stopping.load(Ordering::Acquire)
    }

    /// Makes `spawn` fail and `is_stopping` return `true`.
    pub(crate) fn stop(&self)
    {
        let _handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        self.stopping.store(true, Ordering::Release);
    }

    /// Waits for all threads, except the current one.
    pub(crate) fn join(&self)
    {
        let handles = std::mem::take(&mut *self.handles.lock().unwrap_or_else(|e| e.into_inner()));
        let current = std::thread::current().id();

        for handle in handles
        {
            // Joining the current thread would deadlock, e.g. if a layer thread shuts down the registry.
            if handle.thread().id() == current
            {
                continue;
            }

            // A panic was already reported by the panic hook of the thread.
            let _ = handle.join();
        }
    }
}


/// Returns the last segment of the type name of `T`, which names the threads of the layer `T`.
pub(crate) fn thread_name<T>() -> &'static str
{
    let name = std::any::type_name::<T>();
    let name = name.split('<').next().unwrap_or(name);
    name.rsplit("::").next().unwrap_or(name)
}


/// Spawns threads that the registry joins when the layer `T` shuts down.
///
/// Every spawned thread gets its own `Layer<T>` handle, so methods of the layer can run on other
/// threads without looking up the layer first. When the registry shuts down the layer `T`, it:
///
/// 1. Makes [`Threads::is_stopping`] return `true` and refuses to spawn new threads.
/// 2. Runs the shutdown hook of `T`, which also closes its `EventSubscriber` fields.
/// 3. Waits for all threads of `T`, before any dependency of `T` shuts down.
///
/// Threads must therefore end on their own once they see `is_stopping` or their subscriber
/// returns `None`. A thread blocked on anything else blocks the shutdown.
///
/// The `layer` macro fills fields of type `Threads<Self>`. `#[layer(spawn = Self::run)]` starts
/// `run` on such a thread after the registry was built, even without a `Threads` field.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
/// use std::sync::atomic::{AtomicU32, Ordering};
///
/// #[layer]
/// struct Counter
/// {
///     count: AtomicU32,
///     threads: Threads<Self>,
/// }
///
/// impl Counter
/// {
///     fn count_later(&self)
///     {
///         self.threads.spawn(|me| {
///             me.count.fetch_add(1, Ordering::Relaxed);
///         });
///     }
/// }
///
/// let reg = registry![Counter];
/// let counter = reg.require::<Counter>();
/// counter.count_later();
///
/// // Shutting down waits for the thread.
/// reg.shutdown();
/// assert_eq!(1, counter.count.load(Ordering::Relaxed));
/// ```
pub struct Threads<T>
{
    registry: RegistryRef,
    _layer: PhantomData<fn() -> T>,
}


impl<T> Threads<T>
where
    T: Send + Sync + 'static,
{
    /// Creates a handle that spawns threads for the layer `T` of `registry`.
    pub fn new(registry: RegistryRef) -> Self
    {
        Self {
            registry,
            _layer: PhantomData,
        }
    }

    /// Calls `f` with a handle to the layer on a new thread.
    ///
    /// Returns `false` and does not call `f` if the layer is not in the registry, stops, or the
    /// registry was dropped.
    pub fn spawn<F>(&self, f: F) -> bool
    where
        F: FnOnce(&Layer<T>) + Send + 'static,
    {
        self.registry.spawn::<T, F>(f)
    }

    /// Returns `true` once the layer shuts down, or if it is not in the registry.
    ///
    /// Long running threads should check it regularly and end once it returns `true`.
    pub fn is_stopping(&self) -> bool
    {
        self.registry.is_stopping::<T>()
    }
}


impl<T> Clone for Threads<T>
{
    fn clone(&self) -> Self
    {
        Self {
            registry: self.registry.clone(),
            _layer: PhantomData,
        }
    }
}


impl<T> std::fmt::Debug for Threads<T>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_struct("Threads")
            .field("layer", &std::any::type_name::<T>())
            .finish()
    }
}
