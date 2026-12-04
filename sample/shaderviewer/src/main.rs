#[macro_use]
extern crate log;

use plug::prelude::*;
use shaderviewer::{
    service::{
        ServiceEvent,
        application::{Application, ApplicationEvent},
        camera::Camera,
        file_watcher::Watcher,
        renderer::Renderer,
    },
    window::WindowHandler,
};
use std::thread;
use winit::event_loop::{ControlFlow, EventLoop};


fn main()
{
    if let Err(e) = run()
    {
        error!("Fatal Application Error: {e}");
    }
}


fn run() -> anyhow::Result<()>
{
    if let Err(e) = plug::logger::init()
    {
        eprintln!("Failed to initialize logger: {e}");
    }

    let reg = registry![<ServiceEvent> Application, Watcher, Renderer, Camera];
    let app = reg.require::<Application>();

    let mut window_handler = WindowHandler::new(reg.require(), reg.require(), reg.require());

    let event_loop: EventLoop<ApplicationEvent> = EventLoop::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    app.set_window_proxy(event_loop.create_proxy());

    let proxy = event_loop.create_proxy();
    let ctrlc_app = app.clone();
    if let Err(e) = ctrlc::set_handler(move || {
        let _ = proxy.send_event(ApplicationEvent::Close);
        ctrlc_app.exit();
    })
    {
        error!("Failed to set Ctrl-C handler: {e}");
    }

    let proxy = event_loop.create_proxy();
    let app_reg = reg.clone();
    let application_thread = thread::spawn(move || {
        info!("Starting Application Thread");
        let result = app.run(&app_reg);
        let _ = proxy.send_event(ApplicationEvent::Close);
        info!("Exiting Application Thread");
        result
    });

    info!("Starting Window Thread");
    let _ = event_loop.run_app(&mut window_handler);
    info!("Exiting Window Thread");

    // The window may close first, e.g. if the renderer failed, so the application has to stop too.
    reg.require::<Application>().exit();

    match application_thread.join()
    {
        Ok(Ok(())) => (),
        Ok(Err(e)) => error!("Fatal Application Error: {e}"),
        Err(e) => error!("Fatal Application Error: {e:?}"),
    }

    Ok(())
}
