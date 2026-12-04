use crate::{service::ServiceEvent, window::WindowEvent};
use plug::prelude::*;
use winit::window::Window as PlatformWindow;


mod buffer;
mod camera;
mod pipeline;
mod state;
mod texture;
use state::RenderState;


/// Renders the shader into the window once it was initialized with [`Renderer::init_from_window`].
#[layer(dispatch = ServiceEvent)]
pub struct Renderer
{
    window_events: EventSubscriber<WindowEvent>,
    state: Keep<Option<RenderState>>,
}


impl SimpleDispatch<ServiceEvent> for Renderer
{
    fn simple_dispatch(&self, event: &ServiceEvent)
    {
        match event
        {
            ServiceEvent::Tick { .. } => self.tick(),
        }
    }
}


impl Renderer
{
    /// Creates the render state for `window`.
    ///
    /// # Errors
    ///
    /// Returns an error if no suitable graphics adapter or device is found.
    pub fn init_from_window(&self, window: Guard<PlatformWindow>) -> anyhow::Result<()>
    {
        let render_state = pollster::block_on(RenderState::new(window))?;
        self.state.write(Some(render_state));
        Ok(())
    }

    fn tick(&self)
    {
        let state = self.state.read();
        let Some(state) = &*state
        else
        {
            return;
        };

        let mut resize_done = false;
        let mut frame_done = false;

        for event in self.window_events.drain()
        {
            match *event
            {
                WindowEvent::Resize(width, height) if !resize_done =>
                {
                    let _ = state.resize(width, height);
                    resize_done = true;
                }

                WindowEvent::Redraw if !frame_done =>
                {
                    let _ = state.render();
                    frame_done = true;
                }

                WindowEvent::Resize(..) | WindowEvent::Redraw | WindowEvent::Close => (),
            }
        }
    }

    /// Moves the camera to `origin`.
    pub fn set_camera_origin(&self, origin: cgmath::Point3<f32>)
    {
        if let Some(state) = &*self.state.read()
        {
            state.set_camera_origin(origin);
        }
    }
}
