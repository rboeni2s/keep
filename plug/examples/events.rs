use plug::prelude::*;


#[derive(Debug, Clone, Copy)]
enum PlayerBtn
{
    Play,
    Next,
    Previous,
}


/// Models a simple Mp3-Player
#[layer]
struct Mp3Player
{
    // Fields of type `EventSubscriber<E>` subscribe to all `E` events.
    // The number of queued events can be limited with `#[event(capacity = 16)]`.
    player_key_events: EventSubscriber<PlayerBtn>,
}


impl Mp3Player
{
    /// Will dispatch all events received by the event subscriber
    fn dispatch_events(&self)
    {
        // Dispatch all of the queued events...
        // (`recv()` and `recv_timeout()` would wait for events instead)
        for event in self.player_key_events.drain()
        {
            println!("{event:?} was pressed!");
        }
    }
}


/// Models a virtual human using the Mp3-Player
#[layer]
struct VirtualHuman
{
    // Get a handle to the event emitter for `PlayerBtn` events
    mp3_keys: Layer<EventEmitter<PlayerBtn>>,
}


impl VirtualHuman
{
    /// Sends a `PlayerBtn` event
    fn press_btn(&self, btn: PlayerBtn)
    {
        // Sends the event to all subscribers of `PlayerBtn` events.
        // All of the events will be queued by each of the subscribers until
        // they are dispatched.
        self.mp3_keys.emit(btn);
    }
}


fn main()
{
    // Build the service registry
    let reg = registry![Mp3Player, VirtualHuman];

    // Press a few buttons
    let human = reg.require::<VirtualHuman>();
    human.press_btn(PlayerBtn::Play);
    human.press_btn(PlayerBtn::Next);
    human.press_btn(PlayerBtn::Previous);

    // Now dispatch the events on the mp3 player
    reg.require::<Mp3Player>().dispatch_events();
}
