//! The GamePad's buttons: what each does in the game (as the player set them), and what they do in
//! screens and menus, which never changes.

use cafe_sys::vpad::{Button, Status};

/// What a button can be for, in the order the settings list them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Jump,
    Sneak,
    Sprint,
    Attack,
    Use,
    Pick,
    Drop,
    Swap,
    Inventory,
    Previous,
    Next,
    Chat,
    Players,
    Perspective,
    Quick,
}

/// Every action: its name in `config.txt`, what Java calls it, and its button.
pub const ACTIONS: [(Action, &str, &str, Button); 15] = [
    (Action::Jump, "jump", "Jump", Button::A),
    (Action::Sneak, "sneak", "Sneak", Button::B),
    (Action::Sprint, "sprint", "Sprint", Button::STICK_L),
    (Action::Attack, "attack", "Attack/Destroy", Button::ZR),
    (Action::Use, "use", "Use Item/Place Block", Button::ZL),
    (Action::Pick, "pick_block", "Pick Block", Button::LEFT),
    (Action::Drop, "drop", "Drop Selected Item", Button::DOWN),
    (Action::Swap, "swap_hands", "Swap Item With Off Hand", Button::Y),
    (Action::Inventory, "inventory", "Open/Close Inventory", Button::X),
    (Action::Previous, "previous_slot", "Previous Hotbar Slot", Button::L),
    (Action::Next, "next_slot", "Next Hotbar Slot", Button::R),
    (Action::Chat, "chat", "Open Chat", Button::MINUS),
    (Action::Players, "players", "List Players", Button::UP),
    (Action::Perspective, "perspective", "Toggle Perspective", Button::STICK_R),
    (Action::Quick, "quick_actions", "Quick Actions", Button::RIGHT),
];

/// The buttons that can be given something to do (+ is always the game menu), as `config.txt` writes
/// them and as they are drawn.
pub const BUTTONS: [(Button, &str, &str); 15] = [
    (Button::A, "a", "A"),
    (Button::B, "b", "B"),
    (Button::X, "x", "X"),
    (Button::Y, "y", "Y"),
    (Button::L, "l", "L"),
    (Button::R, "r", "R"),
    (Button::ZL, "zl", "ZL"),
    (Button::ZR, "zr", "ZR"),
    (Button::MINUS, "minus", "-"),
    (Button::UP, "up", "D-Pad Up"),
    (Button::DOWN, "down", "D-Pad Down"),
    (Button::LEFT, "left", "D-Pad Left"),
    (Button::RIGHT, "right", "D-Pad Right"),
    (Button::STICK_L, "stick_l", "Left Stick"),
    (Button::STICK_R, "stick_r", "Right Stick"),
];

pub fn name(b: Button) -> &'static str {
    BUTTONS.iter().find(|n| n.0 == b).map_or("Not Bound", |n| n.2)
}

/// Which button does what; none does nothing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Binds(pub [Button; ACTIONS.len()]);

impl Default for Binds {
    fn default() -> Binds {
        Binds(ACTIONS.map(|a| a.3))
    }
}

impl Binds {
    pub fn of(&self, a: Action) -> Button {
        self.0[a as usize]
    }

    /// Gives an action a button; what had it before gets the other's.
    pub fn set(&mut self, action: usize, to: Button) {
        let old = self.0[action];
        for b in &mut self.0 {
            if *b == to {
                *b = old;
            }
        }
        self.0[action] = to;
    }
}

/// The controls as read this frame; the game's presses are kept until a tick uses them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Controls {
    pub move_x: f32,
    pub move_y: f32,
    pub look_x: f32,
    pub look_y: f32,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub attack: bool,
    pub use_item: bool,
    /// Shows the players while held.
    pub list: bool,
    /// Held: after a while, the whole stack goes.
    pub drop: bool,
    pub jump_pressed: bool,
    pub sneak_pressed: bool,
    pub sprint_pressed: bool,
    pub attack_pressed: bool,
    pub drop_pressed: bool,
    pub swap_pressed: bool,
    pub pick_pressed: bool,
    pub prev_slot: bool,
    pub next_slot: bool,
    /// Used the frame they happen.
    pub perspective: bool,
    pub quick: bool,
    pub inventory: bool,
    pub chat: bool,
    pub menu: bool,
    /// The buttons themselves, just pressed, for screens and menus.
    pub a: bool,
    pub b: bool,
    pub x: bool,
    pub y: bool,
    pub l: bool,
    pub r: bool,
    pub zl: bool,
    pub zr: bool,
    pub plus: bool,
    pub minus: bool,
    /// Steps of the D-pad (and in menus the left stick): pressed, and again while held.
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// Whatever was just pressed, for setting the buttons.
    pub pressed: Option<Button>,
    /// The sticks as they are, whatever they are set to do.
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    /// Where the GamePad's screen is touched, in GUI pixels, and whether that just began.
    pub finger: Option<(f32, f32)>,
    pub touch: Option<(f32, f32)>,
}

impl Controls {
    /// `stale`: buttons that have to be let go before they do anything again.
    pub fn from_gamepad(s: &Status, stale: u32, binds: &Binds, swap_sticks: bool) -> Controls {
        let held = |a: Action| binds.of(a).0 & !stale != 0 && s.hold.contains(binds.of(a));
        let hit = |a: Action| binds.of(a).0 != 0 && s.trigger.contains(binds.of(a));
        let raw = |b: Button| s.trigger.contains(b);
        let (left, right) = ((s.left_stick.x, s.left_stick.y), (s.right_stick.x, s.right_stick.y));
        let (walk, look) = if swap_sticks { (right, left) } else { (left, right) };
        Controls {
            move_x: walk.0,
            move_y: walk.1,
            look_x: look.0,
            look_y: look.1,
            jump: held(Action::Jump),
            sneak: held(Action::Sneak),
            sprint: held(Action::Sprint),
            attack: held(Action::Attack),
            use_item: held(Action::Use),
            list: held(Action::Players),
            drop: held(Action::Drop),
            jump_pressed: hit(Action::Jump),
            sneak_pressed: hit(Action::Sneak),
            sprint_pressed: hit(Action::Sprint),
            attack_pressed: hit(Action::Attack),
            drop_pressed: hit(Action::Drop),
            swap_pressed: hit(Action::Swap),
            pick_pressed: hit(Action::Pick),
            prev_slot: hit(Action::Previous),
            next_slot: hit(Action::Next),
            perspective: hit(Action::Perspective),
            quick: hit(Action::Quick),
            inventory: hit(Action::Inventory),
            chat: hit(Action::Chat),
            menu: raw(Button::PLUS),
            a: raw(Button::A),
            b: raw(Button::B),
            x: raw(Button::X),
            y: raw(Button::Y),
            l: raw(Button::L),
            r: raw(Button::R),
            zl: raw(Button::ZL),
            zr: raw(Button::ZR),
            plus: raw(Button::PLUS),
            minus: raw(Button::MINUS),
            up: raw(Button::UP),
            down: raw(Button::DOWN),
            left: raw(Button::LEFT),
            right: raw(Button::RIGHT),
            pressed: BUTTONS.iter().map(|b| b.0).find(|b| s.trigger.contains(*b)),
            left_stick: left,
            right_stick: right,
            finger: None,
            touch: None,
        }
    }

    /// Nothing held or pressed, for playing on behind an open screen.
    pub fn idle() -> Controls {
        Controls::default()
    }

    /// Adds this frame's presses to ones not yet used by a tick.
    pub fn merge(&mut self, now: Controls) {
        let old = std::mem::replace(self, now);
        self.jump_pressed |= old.jump_pressed;
        self.sneak_pressed |= old.sneak_pressed;
        self.sprint_pressed |= old.sprint_pressed;
        self.attack_pressed |= old.attack_pressed;
        self.drop_pressed |= old.drop_pressed;
        self.swap_pressed |= old.swap_pressed;
        self.pick_pressed |= old.pick_pressed;
        self.prev_slot |= old.prev_slot;
        self.next_slot |= old.next_slot;
    }

    /// A tick has used the presses.
    pub fn used(&mut self) {
        (self.jump_pressed, self.sneak_pressed, self.sprint_pressed, self.attack_pressed) = (false, false, false, false);
        (self.drop_pressed, self.swap_pressed, self.pick_pressed, self.prev_slot, self.next_slot) = (false, false, false, false, false);
    }
}
