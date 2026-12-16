//! Reachability of the calculator's own command (`calc.SwitchOperation`) and
//! conflict-freedom of the combined framework + navigation + calculator
//! binding table.

use kosmo_calc::{BINDINGS, SWITCH_OPERATION};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
};
use kosmo_sdk::kosmo_ui::{
    App, Binding, Command, Control, DrawContext, Event, FOCUS_NAV_BINDINGS, Input, JobPort, Key,
    Kind, MINIMAL_KEY_MAP, Message, Out, Runtime, Stamp, SurfaceId, View, check_table,
};

#[derive(Default)]
struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<u64, ()> {
        Err(())
    }

    fn cancel(&mut self, _: &u64) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DummyControl;

impl Control<ProbeApp> for DummyControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("probe")
    }

    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

#[derive(Default)]
struct ProbeApp {
    seen: Vec<Command>,
}

impl App for ProbeApp {
    type Message = Command;
    type Control = DummyControl;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(cmd) = message {
            self.seen.push(cmd);
        }
    }

    fn view(&self) -> View<DummyControl> {
        View::new(Key::new(0), DummyControl).region().focused()
    }

    fn bindings(&self) -> &'static [Binding] {
        BINDINGS
    }

    fn command(&self, command: &Command) -> Option<Command> {
        Some(*command)
    }
}

#[test]
fn calc_command_reachable_and_combined_table_conflict_free() {
    let mut combined = Vec::new();
    combined.extend_from_slice(MINIMAL_KEY_MAP);
    combined.extend_from_slice(FOCUS_NAV_BINDINGS);
    combined.extend_from_slice(BINDINGS);
    assert_eq!(check_table(&combined), Ok(()));

    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut app = ProbeApp::default();
    let mut rt = Runtime::new();

    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp });
    rt.round(&mut app, init).finish(&app);

    let key = |action| KeyEvent {
        usage: HidUsage::new(0x07, 0x07),
        meaning: KeyMeaning::Char('d'),
        mods: ModSet::from_bits(0x01), // Left Ctrl
        action,
        time: MonoTime::from_nanos(1),
        synthetic: false,
    };
    let mut inp = Input::new(MonoTime::from_nanos(1));
    inp.events.push(Event::Key {
        surface,
        stamp,
        event: key(KeyAction::Press),
    });
    inp.events.push(Event::Key {
        surface,
        stamp,
        event: key(KeyAction::Repeat),
    });
    rt.round(&mut app, inp).finish(&app);
    assert_eq!(app.seen.len(), 1);
    assert_eq!(app.seen[0].id, SWITCH_OPERATION);
}
