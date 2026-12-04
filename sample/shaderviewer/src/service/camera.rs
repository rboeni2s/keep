use crate::{
    service::{ServiceEvent, renderer::Renderer},
    window::InputEvent,
};
use cgmath::{Point3, Vector3};
use plug::prelude::*;
use winit::keyboard::KeyCode;


/// Moves the camera of the renderer with the arrow and WASD keys.
#[layer(dispatch = ServiceEvent)]
pub struct Camera
{
    renderer: Layer<Renderer>,
    input_events: EventSubscriber<InputEvent>,

    #[value = Keep::new(Point3::new(0.0, 0.0, 2.0))]
    position: Keep<Point3<f32>>,

    #[value = Keep::new(Vector3::new(0.0, 0.0, 0.0))]
    drift_pos: Keep<Vector3<f32>>,

    #[value = Keep::new(Vector3::new(0.0, 0.0, 0.0))]
    drift_neg: Keep<Vector3<f32>>,
}


impl Camera
{
    pub const SPEED: f32 = 5.0;
    pub const MAX_DRIFT: f32 = 2.5;

    fn tick(&self, delta: f32)
    {
        let mut drift_pos = *self.drift_pos.read();
        let mut drift_neg = *self.drift_neg.read();

        for event in self.input_events.drain()
        {
            let (key, speed) = match *event
            {
                InputEvent::Pressed(key) => (key, Self::SPEED),
                InputEvent::Released(key) => (key, 0.0),
            };

            match key
            {
                KeyCode::KeyA | KeyCode::ArrowLeft => drift_pos.x = speed,
                KeyCode::KeyD | KeyCode::ArrowRight => drift_neg.x = speed,
                KeyCode::KeyW | KeyCode::ArrowUp => drift_neg.y = speed,
                KeyCode::KeyS | KeyCode::ArrowDown => drift_pos.y = speed,
                _ => (),
            }
        }

        let mut position = *self.position.read() + (drift_pos - drift_neg) * delta;
        position.x = position.x.clamp(-Self::MAX_DRIFT, Self::MAX_DRIFT);
        position.y = position.y.clamp(-Self::MAX_DRIFT, Self::MAX_DRIFT);

        self.drift_pos.write(drift_pos);
        self.drift_neg.write(drift_neg);
        self.position.write(position);
        self.renderer.set_camera_origin(position);
    }
}


impl SimpleDispatch<ServiceEvent> for Camera
{
    fn simple_dispatch(&self, event: &ServiceEvent)
    {
        match event
        {
            ServiceEvent::Tick { delta } => self.tick(*delta),
        }
    }
}
