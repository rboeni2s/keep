//! A virtual human presses the buttons of an mp3 player, connected through events.

use plug::prelude::*;


#[derive(Debug, Clone, Copy)]
enum PlayerButton
{
    Play,
    Next,
    Previous,
}


#[layer]
struct Mp3Player
{
    // Fields of type `EventSubscriber<E>` receive all `E` events.
    // `#[event(capacity = N)]` limits the number of queued events.
    buttons: EventSubscriber<PlayerButton>,
}


impl Mp3Player
{
    fn handle_buttons(&self)
    {
        // `recv` and `recv_timeout` would wait for events instead.
        for button in self.buttons.drain()
        {
            println!("{button:?} was pressed!");
        }
    }
}


#[layer]
struct VirtualHuman
{
    buttons: Layer<EventEmitter<PlayerButton>>,
}


impl VirtualHuman
{
    fn press(&self, button: PlayerButton)
    {
        // Every subscriber queues the event until it takes it.
        self.buttons.emit(button);
    }
}


fn main()
{
    let reg = registry![Mp3Player, VirtualHuman];

    let human = reg.require::<VirtualHuman>();
    human.press(PlayerButton::Play);
    human.press(PlayerButton::Next);
    human.press(PlayerButton::Previous);

    reg.require::<Mp3Player>().handle_buttons();
}
