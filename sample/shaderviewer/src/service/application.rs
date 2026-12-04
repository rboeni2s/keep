use crate::{service::ServiceEvent, window::WindowEvent};
use plug::prelude::*;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use winit::event_loop::EventLoopProxy;


#[derive(Debug, Clone, Copy)]
pub enum ApplicationEvent
{
    Start,
    Close,
    TickWindow,
}


/// Runs the main loop, which ticks the window and all services.
#[layer]
pub struct Application
{
    window_events: EventSubscriber<WindowEvent>,
    app_events: Layer<EventEmitter<ApplicationEvent>>,
    window_loop_proxy: Keep<Option<EventLoopProxy<ApplicationEvent>>>,
    should_quit: AtomicBool,
}


impl Application
{
    const FRAME_TIME: Duration = Duration::from_millis(16);

    /// Runs the main loop until [`Application::exit`] is called.
    ///
    /// Every frame dispatches [`ServiceEvent::Tick`] to the services of `reg`.
    ///
    /// # Errors
    ///
    /// Returns an error if the window event loop was closed.
    pub fn run(&self, reg: &Registry<ServiceEvent>) -> anyhow::Result<()>
    {
        let mut delta = 0.0;

        self.app_events.emit(ApplicationEvent::Start);

        while !self.should_quit.load(Ordering::Acquire)
        {
            let frame_start = Instant::now();

            if let Some(proxy) = &*self.window_loop_proxy.read()
            {
                proxy.send_event(ApplicationEvent::TickWindow)?;
            }

            for event in self.window_events.drain()
            {
                match *event
                {
                    WindowEvent::Close => self.exit(),
                    WindowEvent::Resize(..) | WindowEvent::Redraw => (),
                }
            }

            reg.dispatch(&ServiceEvent::Tick { delta });

            thread::sleep(Self::FRAME_TIME.saturating_sub(frame_start.elapsed()));
            delta = frame_start.elapsed().as_secs_f32();
        }

        Ok(())
    }

    /// Sets the proxy used to tick the window event loop.
    pub fn set_window_proxy(&self, proxy: EventLoopProxy<ApplicationEvent>)
    {
        self.window_loop_proxy.write(Some(proxy));
    }

    /// Stops the main loop. Only the first call emits [`ApplicationEvent::Close`].
    pub fn exit(&self)
    {
        if !self.should_quit.swap(true, Ordering::AcqRel)
        {
            self.app_events.emit(ApplicationEvent::Close);
        }
    }
}
