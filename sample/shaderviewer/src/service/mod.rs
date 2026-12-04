pub mod application;
pub mod camera;
pub mod file_watcher;
pub mod renderer;


/// The events the application dispatches to the services.
#[derive(Debug, Clone, Copy)]
pub enum ServiceEvent
{
    /// Sent once per frame, `delta` is the duration of the last frame in seconds.
    Tick
    {
        delta: f32
    },
}
