use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, KeyEvent, WindowEvent as PlatformWindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::KeyCode,
    window::{Window as PlatformWindow, WindowAttributes, WindowId},
};

use crate::service::{application::ApplicationEvent, renderer::Renderer};
use plug::prelude::*;


#[derive(Debug, Clone, Copy)]
pub enum WindowEvent
{
    Close,
    Resize(u32, u32),
    Redraw,
}


#[derive(Debug, Clone)]
pub enum InputEvent
{
    Pressed(KeyCode),
    Released(KeyCode),
}


/// Owns the window and translates its events into [`WindowEvent`]s and [`InputEvent`]s.
pub struct WindowHandler
{
    window: Option<Guard<PlatformWindow>>,
    latest_resize_event: Option<(u32, u32)>,
    window_event_emitter: Layer<EventEmitter<WindowEvent>>,
    input_event_emitter: Layer<EventEmitter<InputEvent>>,
    renderer: Layer<Renderer>,
}


impl WindowHandler
{
    /// Creates a handler that initializes `renderer` once the window exists.
    pub fn new(
        window_event_emitter: Layer<EventEmitter<WindowEvent>>,
        input_event_emitter: Layer<EventEmitter<InputEvent>>,
        renderer: Layer<Renderer>,
    ) -> Self
    {
        Self {
            window: None,
            latest_resize_event: None,
            window_event_emitter,
            input_event_emitter,
            renderer,
        }
    }
}


impl ApplicationHandler<ApplicationEvent> for WindowHandler
{
    fn resumed(&mut self, event_loop: &ActiveEventLoop)
    {
        let window_attributes = WindowAttributes::default()
            .with_inner_size(PhysicalSize::new(420, 420))
            .with_title("Shader Viewer");

        let window = match event_loop.create_window(window_attributes)
        {
            Ok(window) => Guard::new(window),
            Err(e) =>
            {
                error!("Window creation failed: {e}");
                self.window_event_emitter.emit(WindowEvent::Close);
                return;
            }
        };

        self.window = Some(window.clone());

        match self.renderer.init_from_window(window)
        {
            Ok(()) => info!("Renderer initialized"),
            Err(e) =>
            {
                error!("Failed to initialize renderer: {e}");
                self.window_event_emitter.emit(WindowEvent::Close);
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: PlatformWindowEvent,
    )
    {
        match event
        {
            PlatformWindowEvent::CloseRequested =>
            {
                info!("WindowClose requested");
                self.window_event_emitter.emit(WindowEvent::Close);
            }

            PlatformWindowEvent::RedrawRequested =>
            {
                self.window_event_emitter.emit(WindowEvent::Redraw);
            }

            PlatformWindowEvent::Resized(size) =>
            {
                self.latest_resize_event = Some((size.width, size.height))
            }

            PlatformWindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: winit::keyboard::PhysicalKey::Code(key),
                        state,
                        ..
                    },
                ..
            } =>
            {
                let event = match state
                {
                    ElementState::Pressed => InputEvent::Pressed(key),
                    ElementState::Released => InputEvent::Released(key),
                };

                self.input_event_emitter.emit(event);
            }

            _ => (),
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ApplicationEvent)
    {
        match event
        {
            ApplicationEvent::Close => event_loop.exit(),
            ApplicationEvent::Start => (),
            ApplicationEvent::TickWindow =>
            {
                let Some(window) = &self.window
                else
                {
                    return;
                };

                if let Some((width, height)) = self.latest_resize_event.take()
                {
                    self.window_event_emitter
                        .emit(WindowEvent::Resize(width, height));
                }

                window.request_redraw();
            }
        }
    }
}
