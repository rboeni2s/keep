use crate::service::{ServiceEvent, application::ApplicationEvent};
use plug::prelude::*;


/// Watches the shader files for changes. Not implemented yet.
#[layer(dispatch = ServiceEvent)]
pub struct Watcher
{
    app_events: EventSubscriber<ApplicationEvent>,
}


impl SimpleDispatch<ServiceEvent> for Watcher
{
    fn simple_dispatch(&self, event: &ServiceEvent)
    {
        match event
        {
            ServiceEvent::Tick { .. } =>
            {
                for _event in self.app_events.drain()
                {}
            }
        }
    }
}
