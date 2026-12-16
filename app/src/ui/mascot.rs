//! Shelly: a little lavender pixel octopus with big white eyes and a blue shell
//! on its head (the blue of Shellport), who lives in the free space at the bottom of the Hosts
//! page and plays with the person's real host cards above it. It looks up at a
//! card and pings it (a ring spreads over the card and a packet flies up to
//! it), reboots it (the card flickers red, then green), polishes it, plugs a
//! network cable into it, or steps back, takes aim with a bow and shoots an
//! arrow into it; the arrow stays in the card until Shelly comes back, calls
//! it out again and catches it. While it works on a card, that card glows.
//! Besides, it sits down at a laptop and types, drinks coffee, sleeps, has an
//! idea, shows its muscles and waves. It looks at the mouse pointer.
//!
//! It can be played with: a click makes it angry (it slaps its own head or
//! stamps its feet), five quick clicks make it dizzy (and it throws confetti
//! when it recovers). Hold the mouse button on it and it is carried around;
//! let it go over a host card and it stands there, afraid of the height, and
//! comes down with the jetpack or a parachute; let it go in the air and it
//! falls, screams and opens a parachute, or lands hard. A flick throws it.
//! Left alone for a few minutes it falls asleep and yawns when the person is
//! back; on December 20-26 it wears a Santa hat. When a connection fails it
//! turns up on that screen and works on the break with a wrench (`draw_repair`).
//!
//! It is calm when asked to be (`calm`: only quiet things, long pauses), draws
//! nothing and asks for no frames while the window is in the background, and
//! sleeps (two frames a second) when nobody is there.
//!
//! It is an original character, drawn here from rectangles, so it can be
//! swapped for another sprite by changing `BODY` and the colours.
//!
//! Cost: nothing is drawn unless the page has room for it; while it is
//! shown, the screen is redrawn about 25 times a second when it moves, 10
//! times a second when it rests and twice a second when it sleeps in the
//! deep (and not at all while the window is in the background).

use egui::emath::easing::cubic_out;
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Ui, Vec2};

use super::theme;

/// The body: shell on top (rows 0-2), body below (rows 3-7). 16 columns.
/// `b` shell outline, `B` shell, `l` highlight, `o` body, `d` shade.
pub const BODY: [&str; 8] = [
    ".....bbbbbb.....",
    "....bBllllBb....",
    "....bBlBBlBb....",
    "....oooooooo....",
    "...oooooooooo...",
    "..oooooooooooo..",
    "..oooooooooooo..",
    "..dddddddddddd..",
];

// Shelly's own colours: a lavender body, lighter tips, white eyes, the blue of Shellport as a hat
const BODY_C: Color32 = Color32::from_rgb(0xB4, 0x8C, 0xF2);
const BODY_D: Color32 = Color32::from_rgb(0x8A, 0x63, 0xD1);
const CLAW: Color32 = Color32::from_rgb(0xE3, 0xD3, 0xFF);
const CHEEK: Color32 = Color32::from_rgb(0xF2, 0x8D, 0xB6);
const EYE_WHITE: Color32 = Color32::from_rgb(0xF6, 0xF8, 0xFC);
const FLAME: Color32 = Color32::from_rgb(0xF2, 0x8C, 0x3A);
const EYE: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x2E);
const SHELL_EDGE: Color32 = Color32::from_rgb(0x25, 0x56, 0xB0);
const SHELL_LIGHT: Color32 = Color32::from_rgb(0x8F, 0xB8, 0xFF);
const SILVER: Color32 = Color32::from_rgb(0xC7, 0xCC, 0xD8);
const SILVER_D: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);
const BULB: Color32 = Color32::from_rgb(0xFF, 0xD1, 0x66);
const PINK: Color32 = Color32::from_rgb(0xE0, 0x6C, 0xB5);
const WOOD: Color32 = Color32::from_rgb(0xB0, 0x82, 0x4C);
const WOOD_D: Color32 = Color32::from_rgb(0x7A, 0x54, 0x2C);

/// One pixel of the sprite, in screen pixels.
const PX: f32 = 5.0;
/// When the arrow arrives, in seconds from the start of the shooting.
const HIT_AT: f64 = 1.35;
/// When the arrow comes free, in seconds from the start of pulling.
const FREE_AT: f64 = 1.3;
/// How long the freed arrow takes to fly back to Shelly's hand.
const BACK_TIME: f64 = 0.45;
/// Seconds without anything done by the person until it falls asleep for good.
const IDLE_SLEEP: f64 = 150.0;
/// Gravity while it falls (px/s²), and the speed above which a landing hurts.
const GRAVITY: f32 = 1500.0;
const HARD_LANDING: f32 = 520.0;
/// How high (px) a card has to be for it to be afraid.

/// A real host card on the page: which host, and where it is on the screen.
#[derive(Clone, Debug)]
pub struct CardSlot {
    pub id: String,
    pub rect: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum State {
    Idle,
    Walk,
    Type,
    Sleep,
    Idea,
    Flex,
    Wave,
    Hop,
    Dizzy,
    /// Under a card: pinging, rebooting or polishing it.
    Inspect,
    /// Taking aim with the bow and shooting an arrow into a card.
    Shoot,
    /// Calling the arrow out of the card again.
    Pull,
    /// A cup of coffee, with steam.
    Coffee,
    /// Plugging a network cable into a card.
    Cable,
    /// Flying with a jetpack.
    Jetpack,
    /// Headphones, and music notes in the air.
    Music,
    /// Reading a book, turning the pages.
    Read,
    /// Juggling three balls.
    Juggle,
    /// Dancing.
    Dance,
    /// Fishing in a little pond.
    Fish,
    /// Riding a skateboard to and fro.
    Skate,
    /// Looking through a telescope.
    Scope,
    /// Sunbathing in a deckchair.
    Sun,
    /// Standing under an umbrella in the rain.
    Rain,
    /// Sneezing.
    Sneeze,
    /// Chopping a plank in two.
    Karate,
    /// Flying a kite.
    Kite,
    /// Painting at an easel.
    Paint,
    /// Holding a balloon, then letting it go.
    Balloon,
    /// Blowing soap bubbles.
    Bubbles,
    /// Doing push-ups and counting.
    Pushups,
    /// Sticking a note on a card.
    Note,
    /// Flying a remote-controlled plane over the whole page.
    Plane,
    /// Angry after a click: slaps its own head, or stamps its feet.
    Angry,
    /// Held up by the mouse.
    Carried,
    /// Falling: screams, then a parachute opens, or it lands hard.
    Fall,
    /// On a high card: shakes, sweats, and will have to come down.
    Scared,
    /// Floating down under a parachute.
    Chute,
    /// Coming down from a card with the jetpack.
    JetDown,
    /// Petted: the pointer rests on it.
    Pet,
    /// Waking up: a big yawn.
    Yawn,
    /// Mending the place where a connection broke (the failure screen).
    Repair,
}

/// The things it does when asked to be calm.
fn quiet(s: State) -> bool {
    matches!(s, State::Walk | State::Type | State::Sleep | State::Idea | State::Wave | State::Coffee | State::Music | State::Read | State::Fish | State::Scope | State::Sun | State::Paint | State::Bubbles)
}

struct Bit {
    glyph: Option<&'static str>,
    born: f64,
    pos: Pos2,
    vel: Vec2,
    life: f32,
    color: Color32,
    size: f32,
}

/// An arrow sticking in a card: where in the card (0..1 each way) and the
/// direction from the card back toward whoever shot it.
#[derive(Clone, Debug)]
struct Stuck {
    id: String,
    frac: Vec2,
    dir: Vec2,
}

pub struct Mascot {
    state: State,
    since: f64,
    until: f64,
    x: f32,
    target: f32,
    rng: u64,
    clicks: Vec<f64>,
    last: f64,
    init: bool,
    next_blink: f64,
    blink_until: f64,
    next_bit: f64,
    bits: Vec<Bit>,
    confetti_pending: bool,
    /// For checks: starts in this state and stays in it.
    forced: Option<State>,
    /// The cards in view (this frame), and those noted while the page is drawn.
    cards: Vec<CardSlot>,
    building: Vec<CardSlot>,
    /// Where its feet stand on the screen (set while drawing).
    base_y: f32,
    /// The card being worked on (walking to it, or at it), and what is done
    /// to it: 0 ping, 1 reboot, 2 polish, 3 fetch the arrow, 4 shoot, 5 cable.
    visit: Option<String>,
    kind: u8,
    /// Where in the card the next arrow will land.
    aim_frac: Vec2,
    stuck: Option<Stuck>,
    /// An arrow flying back to the hand: where it was in the card and since when.
    returning: Option<(Pos2, f64)>,
    /// Which way it rides the skateboard, and which way it faces in the activities.
    skate_dir: f32,
    face: f32,
    /// The part of the page that shows the cards (for the plane).
    view: Rect,
    /// How high its feet are above the ground (carried, falling, on a card), in px.
    alt: f32,
    /// The card it stands on while it is up there, and where on it (from the card's middle).
    on_card: Option<String>,
    card_dx: f32,
    /// Speed while it falls (px/s; down is positive) and sideways.
    vy: f32,
    vx: f32,
    /// Whether the fall ends with a parachute.
    fall_chute: bool,
    /// The height a descent with the jetpack starts at.
    desc_from: f32,
    /// While it is carried: its (smoothed) speed, and where the pointer was.
    carry_v: Vec2,
    carry_last: Option<Pos2>,
    /// How often it was clicked on (the angry acts take turns), and until when it
    /// takes no more clicks (it had enough).
    angry_n: u32,
    sulk_until: f64,
    /// Since when the pointer has rested on it, and when it may be petted again.
    hover_since: Option<f64>,
    pet_next: f64,
    /// When the person last did anything, and whether it sleeps for good because of that.
    last_input: f64,
    deep_sleep: bool,
    /// It fell hard (shown as "ouch" while it recovers).
    hurt: bool,
    /// Quiet things only, and long pauses.
    pub calm: bool,
    /// Progress in the Konami code, and a party that waits to start.
    konami: usize,
    party: bool,
    /// What `Repair` works on (the break in the route).
    aim: Pos2,
    /// A hat for checks (0 none, 1 Santa, 2 party); otherwise it follows the date.
    hat: Option<u8>,
}

impl Default for Mascot {
    fn default() -> Self {
        Mascot {
            state: State::Idle,
            since: 0.0,
            until: 0.0,
            x: 0.0,
            target: 0.0,
            rng: 0x9E37_79B9_7F4A_7C15,
            clicks: Vec::new(),
            last: 0.0,
            init: false,
            next_blink: 0.0,
            blink_until: 0.0,
            next_bit: 0.0,
            bits: Vec::new(),
            confetti_pending: false,
            forced: None,
            cards: Vec::new(),
            building: Vec::new(),
            base_y: 480.0,
            visit: None,
            kind: 0,
            aim_frac: vec2(0.5, 0.5),
            stuck: None,
            returning: None,
            skate_dir: 1.0,
            face: 1.0,
            view: Rect::NOTHING,
            alt: 0.0,
            on_card: None,
            card_dx: 0.0,
            vy: 0.0,
            vx: 0.0,
            fall_chute: false,
            desc_from: 0.0,
            carry_v: Vec2::ZERO,
            carry_last: None,
            angry_n: 0,
            sulk_until: 0.0,
            hover_since: None,
            pet_next: 0.0,
            last_input: 0.0,
            deep_sleep: false,
            hurt: false,
            calm: false,
            konami: 0,
            party: false,
            aim: Pos2::ZERO,
            hat: None,
        }
    }
}

impl Mascot {
    #[cfg(test)]
    pub fn state(&self) -> State {
        self.state
    }

    /// Puts it into a state and keeps it there (for screenshots and checks).
    pub fn force(&mut self, state: State) {
        self.forced = Some(state);
    }

    /// A hat whatever the date is (for screenshots): 1 Santa hat, 2 party hat.
    pub fn force_hat(&mut self, hat: u8) {
        self.hat = Some(hat);
    }

    /// Called when the page starts to be drawn: the cards are noted afresh.
    pub fn begin_frame(&mut self) {
        self.building.clear();
    }

    /// How many cards were drawn so far this frame (their order on the page).
    pub fn cards_so_far(&self) -> usize {
        self.building.len()
    }

    /// A host card was drawn at `rect`.
    pub fn note_card(&mut self, id: &str, rect: Rect) {
        if self.building.len() < 400 {
            self.building.push(CardSlot { id: id.to_string(), rect });
        }
    }

    /// The host Shelly is working on right now: its card glows.
    pub fn highlighted(&self) -> Option<&str> {
        let t = (self.last - self.since) as f32;
        let busy = match self.state {
            State::Inspect | State::Pull | State::Cable | State::Note => true,
            State::Shoot => t >= HIT_AT as f32,
            _ => false,
        };
        if !busy {
            return None;
        }
        self.visit.as_deref()
    }

    /// The cards that can be seen (completely) in `view`.
    pub fn set_cards(&mut self, view: Rect) {
        self.cards = std::mem::take(&mut self.building).into_iter().filter(|c| view.contains_rect(c.rect)).collect();
        // work on a card that is gone (or out of view) is called off
        let gone = self.visit.as_deref().is_some_and(|id| !self.cards.iter().any(|c| c.id == id));
        if gone {
            self.visit = None;
            if matches!(self.state, State::Inspect | State::Walk | State::Shoot | State::Pull | State::Cable | State::Note) {
                self.state = State::Idle;
                self.until = self.since;
            }
        }
    }

    /// Cards for checks without a page.
    #[cfg(test)]
    fn set_cards_direct(&mut self, cards: Vec<CardSlot>) {
        self.cards = cards;
    }

    fn card(&self, id: &str) -> Option<Rect> {
        self.cards.iter().find(|c| c.id == id).map(|c| c.rect)
    }

    /// A number in 0..1 that is different every call (xorshift).
    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        ((x >> 40) as f32) / ((1u64 << 24) as f32)
    }

    fn enter(&mut self, state: State, now: f64, seconds: f64) {
        self.state = state;
        self.since = now;
        self.until = now + seconds;
        self.hurt = false;
        self.next_bit = 0.0;
    }

    /// Walks to `stand` and starts `kind` at the card with this id.
    fn go_to(&mut self, id: String, kind: u8, stand: f32, now: f64, min_x: f32, max_x: f32) {
        self.visit = Some(id);
        self.kind = kind;
        self.target = stand.clamp(min_x, max_x);
        self.enter(State::Walk, now, 30.0);
    }

    /// Picks what to do next. There is always something going on: the
    /// pauses in between are only a moment.
    fn pick_next(&mut self, now: f64, min_x: f32, max_x: f32) {
        // up on a card it is afraid of the height, and wants to get down
        if self.alt > 0.5 {
            let d = 2.0 + self.rand() as f64 * 0.8;
            self.enter(State::Scared, now, d);
            return;
        }
        let calm = self.calm;
        // an arrow in a card wants to be called back
        if let Some(st) = self.stuck.clone() {
            if let Some(rect) = self.card(&st.id) {
                if self.rand() < 0.8 {
                    self.go_to(st.id, 3, rect.center().x, now, min_x, max_x);
                    return;
                }
            } else {
                // its card is gone: so is the arrow
                self.stuck = None;
            }
        }
        // calm: long pauses with nothing going on
        if calm && self.rand() < 0.45 {
            let d = 5.0 + self.rand() as f64 * 8.0;
            self.enter(State::Idle, now, d);
            return;
        }
        let r = self.rand() * 100.0;
        // it plays with a handful of the cards, not with all of them
        let n = self.cards.len().min(6);
        let pick = |m: &mut Mascot| -> Option<CardSlot> {
            if n == 0 {
                None
            } else {
                let i = (m.rand() * n as f32) as usize % n;
                m.cards.get(i).cloned()
            }
        };
        if r < 9.0 && n > 0 {
            // go under one of the cards and see to it
            let c = pick(self).expect("a card");
            let kind = (self.rand() * 3.0) as u8 % 3;
            self.go_to(c.id, kind, c.rect.center().x, now, min_x, max_x);
        } else if !calm && r < 16.0 && n > 0 && self.stuck.is_none() {
            // step to the side and shoot at one
            let c = pick(self).expect("a card");
            let side = if self.rand() < 0.5 { -1.0 } else { 1.0 };
            self.aim_frac = vec2(0.3 + self.rand() * 0.4, 0.3 + self.rand() * 0.4);
            self.go_to(c.id, 4, c.rect.center().x + side * 160.0, now, min_x, max_x);
        } else if !calm && r < 21.0 && n > 0 {
            // a cable into a card
            let c = pick(self).expect("a card");
            self.go_to(c.id, 5, c.rect.center().x, now, min_x, max_x);
        } else if !calm && r < 26.0 && n > 0 {
            // a note on a card
            let c = pick(self).expect("a card");
            self.go_to(c.id, 6, c.rect.center().x, now, min_x, max_x);
        } else {
            // one of the many little things
            self.face = if self.rand() < 0.5 { -1.0 } else { 1.0 };
            let menu: &[(State, f64, f64)] = &[
                (State::Walk, 1.0, 1.0),
                (State::Type, 6.0, 9.0),
                (State::Sleep, 5.0, 8.0),
                (State::Idea, 2.2, 2.2),
                (State::Flex, 2.2, 2.2),
                (State::Wave, 1.8, 1.8),
                (State::Coffee, 5.0, 7.0),
                (State::Jetpack, 7.0, 8.0),
                (State::Music, 6.0, 8.0),
                (State::Read, 6.0, 8.0),
                (State::Juggle, 5.0, 7.0),
                (State::Dance, 5.0, 6.0),
                (State::Fish, 8.0, 9.0),
                (State::Skate, 6.0, 8.0),
                (State::Scope, 5.0, 6.0),
                (State::Sun, 7.0, 9.0),
                (State::Rain, 6.0, 8.0),
                (State::Sneeze, 3.2, 3.2),
                (State::Karate, 3.2, 3.2),
                (State::Kite, 7.0, 9.0),
                (State::Paint, 8.0, 9.0),
                (State::Balloon, 6.0, 7.0),
                (State::Bubbles, 5.0, 7.0),
                (State::Pushups, 5.0, 6.0),
                (State::Plane, 11.0, 13.0),
                (State::Walk, 1.0, 1.0),
            ];
            let menu: Vec<(State, f64, f64)> = menu.iter().copied().filter(|(s, ..)| !calm || quiet(*s)).collect();
            let i = (self.rand() * menu.len() as f32) as usize % menu.len();
            let (state, lo, hi) = menu[i];
            let d = lo + self.rand() as f64 * (hi - lo);
            match state {
                State::Walk => {
                    // somewhere else, not just a step away
                    let mut t = min_x + self.rand() * (max_x - min_x);
                    if (t - self.x).abs() < 90.0 {
                        t = if self.x > (min_x + max_x) / 2.0 { min_x + self.rand() * 60.0 } else { max_x - self.rand() * 60.0 };
                    }
                    self.target = t;
                    self.visit = None;
                    self.enter(State::Walk, now, 30.0);
                }
                State::Skate => {
                    self.skate_dir = self.face;
                    self.enter(state, now, d);
                }
                State::Jetpack => {
                    self.target = min_x + self.rand() * (max_x - min_x);
                    self.enter(state, now, d);
                }
                _ => self.enter(state, now, d),
            }
        }
    }

    /// A click: it gets angry (and hits itself); after five in three seconds it
    /// gets dizzy instead, and takes no more clicks for a while.
    pub fn poke(&mut self, now: f64) {
        if matches!(self.state, State::Carried | State::Fall | State::Chute | State::JetDown) || now < self.sulk_until {
            return;
        }
        self.clicks.retain(|t| now - t < 3.0);
        self.clicks.push(now);
        self.visit = None;
        self.deep_sleep = false;
        if self.clicks.len() >= 5 {
            self.clicks.clear();
            self.enter(State::Dizzy, now, 2.6);
            self.confetti_pending = true;
            self.sulk_until = now + 6.0;
        } else if !matches!(self.state, State::Dizzy | State::Angry) {
            self.angry_n += 1;
            self.enter(State::Angry, now, 2.3);
        }
    }

    /// The person did something (moved the mouse, pressed a key): it is not alone.
    pub fn saw_input(&mut self, now: f64) {
        self.last_input = now;
        if self.deep_sleep {
            self.deep_sleep = false;
            self.enter(State::Yawn, now, 1.8);
        }
    }

    /// A key was pressed: the Konami code makes it throw a party.
    pub fn konami_key(&mut self, key: egui::Key, now: f64) {
        use egui::Key::*;
        const CODE: [egui::Key; 10] = [ArrowUp, ArrowUp, ArrowDown, ArrowDown, ArrowLeft, ArrowRight, ArrowLeft, ArrowRight, B, A];
        if key == CODE[self.konami] {
            self.konami += 1;
            if self.konami == CODE.len() {
                self.konami = 0;
                if self.alt == 0.0 && !matches!(self.state, State::Carried | State::Fall | State::Chute | State::JetDown) {
                    self.visit = None;
                    self.deep_sleep = false;
                    self.enter(State::Dance, now, 6.5);
                    self.party = true;
                }
            }
        } else {
            self.konami = usize::from(key == CODE[0]);
        }
    }

    /// It is picked up: held by the mouse, it is the pointer that decides where it is.
    pub fn pick_up(&mut self, now: f64) {
        self.visit = None;
        self.returning = None;
        self.on_card = None;
        self.deep_sleep = false;
        self.carry_v = Vec2::ZERO;
        self.carry_last = None;
        self.vx = 0.0;
        self.vy = 0.0;
        self.enter(State::Carried, now, 1.0e9);
    }

    /// While it is held: it hangs from the pointer, and swings with it.
    pub fn carry(&mut self, pointer: Pos2, dt: f32, min_x: f32, max_x: f32) {
        if let Some(last) = self.carry_last {
            let v = (pointer - last) / dt.max(0.008);
            self.carry_v += (v - self.carry_v) * 0.3;
        }
        self.carry_last = Some(pointer);
        self.x = pointer.x.clamp(min_x, max_x);
        // it is held by the top of its head
        let top = if self.view == Rect::NOTHING { self.base_y - 500.0 } else { self.view.top() + 60.0 };
        self.alt = (self.base_y - (pointer.y + 9.0 * PX)).clamp(0.0, (self.base_y - top).max(0.0));
    }

    /// The button is let go: on a card it stands there (and is afraid), on the
    /// ground it lands, in the air it falls (and is thrown if the hand was fast).
    pub fn put_down(&mut self, pointer: Pos2, now: f64) {
        let v = self.carry_v;
        self.carry_last = None;
        if self.alt < 6.0 {
            self.alt = 0.0;
            self.enter(State::Hop, now, 0.5);
            return;
        }
        if v.length() > 650.0 {
            let (vx, vy) = ((v.x * 0.7).clamp(-520.0, 520.0), v.y.clamp(-800.0, 800.0));
            self.begin_fall(now, vx, vy);
            return;
        }
        // over a card (or a little above it): it is put on top of it
        let near = |c: &&CardSlot| Rect::from_min_max(pos2(c.rect.left() - 10.0, c.rect.top() - 40.0), pos2(c.rect.right() + 10.0, c.rect.bottom())).contains(pointer);
        let spot = self.cards.iter().filter(near).min_by(|a, b| a.rect.center().distance(pointer).total_cmp(&b.rect.center().distance(pointer))).cloned();
        if let Some(c) = spot {
            self.x = pointer.x.clamp(c.rect.left() + 36.0, c.rect.right() - 36.0);
            self.card_dx = self.x - c.rect.center().x;
            self.alt = (self.base_y - (c.rect.top() + 4.0)).max(0.0);
            self.on_card = Some(c.id);
            self.vy = 0.0;
            let d = 2.0 + self.rand() as f64 * 0.8;
            self.enter(State::Scared, now, d);
            return;
        }
        self.begin_fall(now, v.x * 0.5, v.y.max(0.0));
    }

    /// Starts to fall with this speed; whether a parachute will be used is decided now.
    fn begin_fall(&mut self, now: f64, vx: f32, vy: f32) {
        self.vx = vx;
        self.vy = vy;
        self.fall_chute = self.alt >= 140.0 && self.rand() < 0.7;
        self.enter(State::Fall, now, 1.0e9);
    }

    /// Afraid no more: down with the jetpack, or a jump with a parachute (rarely without).
    fn start_descent(&mut self, now: f64) {
        let r = self.rand();
        self.on_card = None;
        if r < 0.45 {
            self.desc_from = self.alt;
            let d = (self.alt / 90.0 + 0.7).max(1.6) as f64;
            self.enter(State::JetDown, now, d);
        } else {
            self.begin_fall(now, 0.0, -230.0);
            self.fall_chute = r < 0.88;
        }
    }

    /// On the ground again: a puff of dust, and a hop, or dizzy stars when it was hard.
    fn land(&mut self, now: f64, hard: bool) {
        self.alt = 0.0;
        self.on_card = None;
        self.vy = 0.0;
        self.vx = 0.0;
        for k in 0..6 {
            let side = if k % 2 == 0 { -1.0 } else { 1.0 };
            let speed = 20.0 + self.rand() * 30.0;
            self.bits.push(Bit { glyph: Some("."), born: now, pos: pos2(self.x + side * (20.0 + k as f32 * 4.0), -3.0), vel: vec2(side * speed, -14.0), life: 0.6, color: theme::TEXT_DIM, size: 16.0 });
        }
        if hard {
            self.enter(State::Dizzy, now, 1.9);
            self.hurt = true;
        } else {
            self.enter(State::Hop, now, 0.5);
        }
    }

    /// Everything that has a height: standing on a card (it goes with the card),
    /// falling, the parachute, the jetpack.
    fn physics(&mut self, now: f64, dt: f32, min_x: f32, max_x: f32) {
        let forced = self.forced.is_some();
        // for checks: a forced "scared" stands on a card as soon as there are cards
        if self.forced == Some(State::Scared) && self.on_card.is_none() {
            if let Some(c) = self.cards.get(self.cards.len() / 2).cloned() {
                self.card_dx = 0.0;
                self.on_card = Some(c.id);
            }
        }
        if !matches!(self.state, State::Carried | State::Fall | State::Chute | State::JetDown) {
            if let Some(id) = self.on_card.clone() {
                match self.card(&id) {
                    Some(r) => {
                        self.alt = (self.base_y - (r.top() + 4.0)).max(0.0);
                        self.x = (r.center().x + self.card_dx).clamp(min_x, max_x);
                    }
                    None if !forced => {
                        // the card went away from under it
                        self.on_card = None;
                        self.begin_fall(now, 0.0, 0.0);
                    }
                    None => {}
                }
            }
        }
        if forced {
            return;
        }
        match self.state {
            State::Fall => {
                self.vy = (self.vy + GRAVITY * dt).min(1100.0);
                self.alt -= self.vy * dt;
                self.x += self.vx * dt;
                self.vx *= 1.0 - (1.2 * dt).min(1.0);
                if self.x < min_x || self.x > max_x {
                    self.x = self.x.clamp(min_x, max_x);
                    self.vx = -self.vx * 0.5;
                }
                if self.fall_chute && now - self.since > 0.25 && self.alt > 60.0 && self.vy > 80.0 {
                    self.enter(State::Chute, now, 1.0e9);
                } else if self.alt <= 0.0 {
                    let hard = self.vy > HARD_LANDING;
                    self.land(now, hard);
                }
            }
            State::Chute => {
                self.vy += (85.0 - self.vy) * (1.0 - (-4.0 * dt).exp());
                self.alt -= self.vy * dt;
                self.x = (self.x + self.vx * dt).clamp(min_x, max_x);
                self.vx *= 1.0 - (1.5 * dt).min(1.0);
                if self.alt <= 0.0 {
                    self.land(now, false);
                }
            }
            State::JetDown => {
                let total = ((self.until - self.since) as f32).max(1.0);
                let t = (now - self.since) as f32;
                let k = ((t - 0.7) / (total - 0.7).max(0.1)).clamp(0.0, 1.0);
                self.alt = (self.desc_from * (1.0 - k * k * (3.0 - 2.0 * k))).max(0.0);
                if now >= self.until {
                    self.land(now, false);
                }
            }
            _ => {}
        }
    }

    /// May the pointer resting on it pet it (nothing important going on)?
    fn free_for_pet(&self) -> bool {
        self.alt == 0.0
            && !self.deep_sleep
            && !matches!(
                self.state,
                State::Carried | State::Fall | State::Chute | State::JetDown | State::Scared | State::Angry | State::Dizzy | State::Hop | State::Pet | State::Yawn | State::Shoot | State::Pull | State::Inspect | State::Cable | State::Note | State::Repair | State::Jetpack | State::Plane | State::Skate
            )
    }

    /// What it does on arriving where it walked to.
    fn arrive(&mut self, now: f64) {
        if self.visit.is_none() {
            let d = 0.6 + self.rand() as f64;
            self.enter(State::Idle, now, d);
            return;
        }
        match self.kind {
            3 => {
                if self.stuck.is_some() {
                    self.enter(State::Pull, now, 3.4);
                } else {
                    self.visit = None;
                    self.enter(State::Idle, now, 0.8);
                }
            }
            4 => self.enter(State::Shoot, now, 2.8),
            6 => self.enter(State::Note, now, 5.2),
            5 => {
                let d = 5.5 + self.rand() as f64 * 1.5;
                self.enter(State::Cable, now, d);
            }
            _ => {
                let d = 3.4 + self.rand() as f64 * 1.2;
                self.enter(State::Inspect, now, d);
            }
        }
    }

    /// The hand: where the bow is held and the cable starts.
    fn hand(&self, toward_x: f32) -> Pos2 {
        let dir = if toward_x >= self.x { 1.0 } else { -1.0 };
        pos2(self.x + dir * (8.0 * PX + 6.0), self.base_y - 10.0 * PX + 3.5 * PX)
    }

    /// Moves the little one on by `dt` seconds.
    pub fn update(&mut self, now: f64, dt: f32, min_x: f32, max_x: f32) {
        if !self.init {
            self.init = true;
            self.rng ^= (now * 1000.0) as u64 | 1;
            self.x = (min_x + max_x) / 2.0;
            self.target = self.x;
            self.enter(State::Idle, now, 1.2);
            self.next_blink = now + 2.0;
            self.last_input = now;
        }
        self.last = now;
        self.x = self.x.clamp(min_x, max_x);
        if let Some(s) = self.forced {
            if self.state != s {
                self.force_into(s, now, min_x, max_x);
            }
            self.until = now + 1.0e9;
        }
        self.physics(now, dt, min_x, max_x);
        if self.party {
            self.party = false;
            self.burst(now, min_x, max_x);
        }
        // nobody there for a long time: it falls asleep, and stays asleep until they are back
        if self.forced.is_none() && !self.deep_sleep && self.alt == 0.0 && now - self.last_input > IDLE_SLEEP && !matches!(self.state, State::Carried | State::Fall | State::Chute | State::JetDown | State::Scared) {
            self.deep_sleep = true;
            self.visit = None;
            self.enter(State::Sleep, now, 1.0e9);
        }
        // some activities carry it along
        match self.state {
            State::Skate => {
                self.x += self.skate_dir * 120.0 * dt;
                if self.x <= min_x {
                    self.x = min_x;
                    self.skate_dir = 1.0;
                }
                if self.x >= max_x {
                    self.x = max_x;
                    self.skate_dir = -1.0;
                }
            }
            State::Jetpack => {
                let t = now - self.since;
                if t > 1.2 && t < (self.until - self.since) - 1.4 {
                    let dx = self.target - self.x;
                    self.x += dx.clamp(-90.0 * dt, 90.0 * dt);
                }
            }
            _ => {}
        }
        match self.state {
            State::Walk => {
                let dir = (self.target - self.x).signum();
                self.x += dir * 46.0 * dt;
                if (self.target - self.x).abs() < 2.0 || now > self.until {
                    self.x = self.target.clamp(min_x, max_x);
                    self.arrive(now);
                }
            }
            State::Idle => {
                if now >= self.until {
                    self.pick_next(now, min_x, max_x);
                }
            }
            State::Scared => {
                if now >= self.until {
                    self.start_descent(now);
                }
            }
            State::Shoot => {
                // the arrow arrives and stays in the card
                if now - self.since >= HIT_AT && self.stuck.is_none() {
                    if let Some(id) = self.visit.clone() {
                        if let Some(rect) = self.card(&id) {
                            let hit = rect.min + rect.size() * self.aim_frac;
                            let hand = self.hand(hit.x);
                            let dir = (hand - hit).normalized();
                            self.stuck = Some(Stuck { id, frac: self.aim_frac, dir });
                        }
                    }
                }
                if now >= self.until {
                    self.visit = None;
                    let d = 0.8 + self.rand() as f64 * 0.8;
                    self.enter(State::Idle, now, d);
                }
            }
            State::Pull => {
                // the arrow comes free with a puff of sparkles and flies back
                if now - self.since >= FREE_AT && self.stuck.is_some() {
                    let s = self.stuck.take().expect("stuck");
                    if let Some(rect) = self.card(&s.id) {
                        let tip = rect.min + rect.size() * s.frac;
                        self.returning = Some((tip, now));
                        for k in 0..5 {
                            let dx = (k as f32 - 2.0) * 9.0;
                            let up = 20.0 + self.rand() * 24.0;
                            self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(tip.x + dx, tip.y - self.base_y), vel: vec2(dx * 1.5, -up), life: 0.9, color: BULB, size: 14.0 });
                        }
                    }
                }
                if now >= self.until {
                    self.visit = None;
                    self.returning = None;
                    // the arrow is put away with a last sparkle
                    for k in 0..3 {
                        self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(self.x + 30.0 + k as f32 * 5.0, -62.0), vel: vec2(8.0 * (k as f32 - 1.0), -28.0), life: 0.8, color: theme::ACCENT_HOVER, size: 13.0 });
                    }
                    let d = 0.6 + self.rand() as f64 * 0.8;
                    self.enter(State::Idle, now, d);
                }
            }
            _ => {
                if now >= self.until {
                    if self.state == State::Dizzy && self.confetti_pending {
                        self.confetti_pending = false;
                        self.burst(now, min_x, max_x);
                    }
                    self.visit = None;
                    let d = 0.15 + self.rand() as f64 * 0.35;
                    self.enter(State::Idle, now, d);
                }
            }
        }
        if now >= self.next_blink {
            self.blink_until = now + 0.12;
            self.next_blink = now + 2.0 + self.rand() as f64 * 3.0;
        }
        self.spawn_bits(now);
        self.bits.retain(|b| ((now - b.born) as f32) < b.life);
        for b in &mut self.bits {
            b.pos += b.vel * dt;
            if b.glyph.is_none() {
                b.vel.y += 260.0 * dt;
            }
        }
    }

    /// For checks: puts it straight into `s` at a sensible place.
    fn force_into(&mut self, s: State, now: f64, min_x: f32, max_x: f32) {
        if !self.cards.is_empty() && matches!(s, State::Inspect | State::Shoot | State::Pull | State::Cable | State::Note) {
            let c = self.cards[self.cards.len() / 2].clone();
            self.visit = Some(c.id.clone());
            self.aim_frac = vec2(0.45, 0.5);
            match s {
                State::Shoot => {
                    self.kind = 4;
                    self.x = (c.rect.center().x - 160.0).clamp(min_x, max_x);
                    self.stuck = None;
                }
                State::Pull => {
                    self.kind = 3;
                    self.x = c.rect.center().x.clamp(min_x, max_x);
                    let hit = c.rect.min + c.rect.size() * self.aim_frac;
                    let hand = self.hand(hit.x);
                    self.stuck = Some(Stuck { id: c.id, frac: self.aim_frac, dir: (hand - hit).normalized() });
                }
                _ => {
                    self.kind = match s {
                        State::Cable => 5,
                        State::Note => 6,
                        _ => 0,
                    };
                    self.x = c.rect.center().x.clamp(min_x, max_x);
                }
            }
        }
        if matches!(s, State::Scared | State::Carried | State::Fall | State::Chute | State::JetDown) {
            self.alt = 140.0;
            self.desc_from = 140.0;
            self.on_card = None;
            self.vy = if s == State::Fall { 700.0 } else { 0.0 };
            if s == State::Scared {
                if let Some(c) = self.cards.get(self.cards.len() / 2).cloned() {
                    self.x = c.rect.center().x.clamp(min_x, max_x);
                    self.card_dx = 0.0;
                    self.alt = (self.base_y - (c.rect.top() + 4.0)).max(0.0);
                    self.on_card = Some(c.id);
                }
            }
        } else {
            self.alt = 0.0;
            self.on_card = None;
        }
        self.enter(s, now, 1.0e9);
    }

    /// What it throws into the air: code while it types, steam over the cup,
    /// "z" while it sleeps, notes, rain, bubbles, sparks and dust.
    fn spawn_bits(&mut self, now: f64) {
        if now < self.next_bit {
            return;
        }
        let t = (now - self.since) as f32;
        let (x, face) = (self.x, self.face);
        match self.state {
            State::Type => {
                const GLYPHS: [&str; 8] = ["{ }", "01", ";", "</>", "=>", "fn", "ls", "$"];
                let g = GLYPHS[(self.rand() * GLYPHS.len() as f32) as usize % GLYPHS.len()];
                let dx = (self.rand() - 0.5) * 60.0;
                let color = if self.rand() > 0.5 { theme::ACCENT_HOVER } else { theme::TEXT_DIM };
                self.bits.push(Bit { glyph: Some(g), born: now, pos: pos2(x + dx, -50.0), vel: vec2(0.0, -26.0), life: 1.3, color, size: 13.0 });
                self.next_bit = now + 0.32;
            }
            State::Coffee => {
                self.bits.push(Bit { glyph: Some("~"), born: now, pos: pos2(x + 64.0, -62.0), vel: vec2(2.0, -16.0), life: 1.4, color: theme::TEXT_DIM, size: 15.0 });
                self.next_bit = now + 0.45;
            }
            State::Sleep => {
                let big = self.bits.len() % 2 == 1;
                self.bits.push(Bit { glyph: Some(if big { "Z" } else { "z" }), born: now, pos: pos2(x + 38.0, -50.0), vel: vec2(9.0, -17.0), life: 2.2, color: theme::TEXT_DIM, size: if big { 18.0 } else { 13.0 } });
                self.next_bit = now + 1.1;
            }
            State::Music => {
                const NOTES: [&str; 4] = ["~", "*", "+", "o"];
                let g = NOTES[(self.rand() * 4.0) as usize % 4];
                let dx = (self.rand() - 0.5) * 90.0;
                let vx = (self.rand() - 0.5) * 24.0;
                let color = if self.rand() > 0.5 { theme::ACCENT_HOVER } else { PINK };
                self.bits.push(Bit { glyph: Some(g), born: now, pos: pos2(x + dx, -80.0), vel: vec2(vx, -32.0), life: 1.7, color, size: 16.0 });
                self.next_bit = now + 0.28;
            }
            State::Dance => {
                for sx in [-1.0_f32, 1.0] {
                    let vy = -36.0 - self.rand() * 20.0;
                    self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(x + sx * 56.0, -50.0), vel: vec2(sx * 26.0, vy), life: 0.9, color: BULB, size: 15.0 });
                }
                self.next_bit = now + 0.22;
            }
            State::Rain => {
                for _ in 0..3 {
                    let dx = (self.rand() - 0.5) * 460.0;
                    self.bits.push(Bit { glyph: Some("|"), born: now, pos: pos2(x + dx, -170.0), vel: vec2(0.0, 320.0), life: 0.52, color: theme::ACCENT_HOVER, size: 13.0 });
                }
                self.next_bit = now + 0.03;
            }
            State::Bubbles => {
                let size = 12.0 + self.rand() * 9.0;
                let vx = face * 14.0 + (self.rand() - 0.5) * 12.0;
                self.bits.push(Bit { glyph: Some("o"), born: now, pos: pos2(x + face * 44.0, -48.0), vel: vec2(vx, -20.0), life: 3.0, color: theme::ACCENT_HOVER, size });
                self.next_bit = now + 0.33;
            }
            State::Jetpack => {
                let h = jet_height(t, (self.until - self.since) as f32);
                if h > 2.0 {
                    for sx in [-1.0_f32, 1.0] {
                        let vx = (self.rand() - 0.5) * 30.0;
                        self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(x + sx * 58.0, 4.0 - h), vel: vec2(vx, 130.0), life: 0.45, color: FLAME, size: 12.0 });
                    }
                }
                self.next_bit = now + 0.05;
            }
            State::Sneeze => {
                if t > 1.2 && t < 1.5 {
                    for _ in 0..4 {
                        let vx = face * (60.0 + self.rand() * 60.0);
                        let vy = (self.rand() - 0.5) * 60.0;
                        self.bits.push(Bit { glyph: Some("."), born: now, pos: pos2(x + face * 44.0, -48.0), vel: vec2(vx, vy), life: 0.6, color: theme::ACCENT_HOVER, size: 14.0 });
                    }
                }
                self.next_bit = now + 0.05;
            }
            State::Karate => {
                if (1.05..1.3).contains(&t) {
                    for _ in 0..3 {
                        let vx = (self.rand() - 0.5) * 120.0;
                        let vy = -30.0 - self.rand() * 60.0;
                        self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(x + face * 74.0, -30.0), vel: vec2(vx, vy), life: 0.6, color: BULB, size: 13.0 });
                    }
                }
                self.next_bit = now + 0.05;
            }
            State::Skate => {
                self.bits.push(Bit { glyph: Some("."), born: now, pos: pos2(x - self.skate_dir * 46.0, -2.0), vel: vec2(-self.skate_dir * 12.0, -10.0), life: 0.5, color: theme::TEXT_DIM, size: 14.0 });
                self.next_bit = now + 0.12;
            }
            State::Angry => {
                // steam from both sides; stars where it hits itself, or dust where it stamps
                let a = self.alt;
                for sx in [-1.0_f32, 1.0] {
                    let vx = sx * (6.0 + self.rand() * 10.0);
                    self.bits.push(Bit { glyph: Some("~"), born: now, pos: pos2(x + sx * 42.0, -a - 52.0), vel: vec2(vx, -34.0), life: 0.8, color: theme::ERROR, size: 15.0 });
                }
                if (t / 0.45).fract() < 0.34 {
                    for sx in [-1.0_f32, 1.0] {
                        if self.angry_n % 3 == 2 {
                            self.bits.push(Bit { glyph: Some("."), born: now, pos: pos2(x + sx * 34.0, -a - 3.0), vel: vec2(sx * 24.0, -12.0), life: 0.5, color: theme::TEXT_DIM, size: 16.0 });
                        } else {
                            self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(x + sx * 8.0, -a - 56.0), vel: vec2(sx * 44.0, -30.0), life: 0.5, color: BULB, size: 14.0 });
                        }
                    }
                }
                self.next_bit = now + 0.15;
            }
            State::Scared => {
                // sweat
                let a = self.alt;
                for sx in [-1.0_f32, 1.0] {
                    self.bits.push(Bit { glyph: Some("'"), born: now, pos: pos2(x + sx * 36.0, -a - 56.0), vel: vec2(sx * 10.0, 30.0), life: 0.7, color: theme::ACCENT_HOVER, size: 15.0 });
                }
                self.next_bit = now + 0.22;
            }
            State::Pet => {
                let dx = (self.rand() - 0.5) * 50.0;
                self.bits.push(Bit { glyph: Some("<3"), born: now, pos: pos2(x + dx, -64.0), vel: vec2(0.0, -24.0), life: 1.4, color: PINK, size: 15.0 });
                self.next_bit = now + 0.3;
            }
            State::JetDown => {
                for sx in [-1.0_f32, 1.0] {
                    let vx = (self.rand() - 0.5) * 30.0;
                    self.bits.push(Bit { glyph: Some("*"), born: now, pos: pos2(x + sx * 58.0, 4.0 - self.alt), vel: vec2(vx, 130.0), life: 0.45, color: FLAME, size: 12.0 });
                }
                self.next_bit = now + 0.05;
            }
            _ => {}
        }
    }

    fn burst(&mut self, now: f64, min_x: f32, max_x: f32) {
        let colors = [theme::ACCENT, theme::OK, theme::WARN, FLAME, PINK, theme::ACCENT_HOVER];
        for i in 0..36 {
            let x = min_x + self.rand() * (max_x - min_x);
            let c = colors[i % colors.len()];
            let vx = (self.rand() - 0.5) * 80.0;
            let vy = -60.0 - self.rand() * 90.0;
            self.bits.push(Bit { glyph: None, born: now, pos: pos2(x, -90.0), vel: vec2(vx, vy), life: 2.3, color: c, size: 5.0 });
        }
    }

    /// Updates and draws the little one in `strip` (the free space at the
    /// bottom of the page), and what it does to the cards in `view` (the part
    /// of the page that shows them). Takes its clicks.
    pub fn show(&mut self, ui: &mut Ui, strip: Rect, view: Rect) {
        if strip.width() < 260.0 {
            return;
        }
        let now = ui.input(|i| i.time);
        // in the background nothing is asked for: no frames, no power
        let focused = ui.input(|i| i.viewport().focused).unwrap_or(true);
        // what the person does: it wakes up when they are back, and the Konami code
        let events = ui.input(|i| i.events.clone());
        if events.iter().any(|e| !matches!(e, egui::Event::WindowFocused(_))) {
            self.saw_input(now);
        }
        if !ui.ctx().egui_wants_keyboard_input() {
            for e in &events {
                if let egui::Event::Key { key, pressed: true, repeat: false, .. } = e {
                    self.konami_key(*key, now);
                }
            }
        }
        let dt = if self.init { ((now - self.last) as f32).clamp(0.0, 0.1) } else { 0.0 };
        let min_x = strip.left() + 8.0 * PX + 12.0;
        let max_x = strip.right() - 8.0 * PX - 12.0;
        self.base_y = strip.bottom() - 16.0;
        self.view = view;
        self.set_cards(view);
        self.update(now, dt, min_x, max_x);
        let base_y = self.base_y;

        // (a painter's clip is narrowed by with_clip_rect, so start from the whole page)
        let painter = ui.painter().with_clip_rect(view.union(strip.expand2(vec2(0.0, 10.0))));
        let over_cards = ui.painter().with_clip_rect(view);

        // the ground: a row of faint dots
        let mut gx = strip.left() + 6.0;
        while gx < strip.right() - 6.0 {
            painter.circle_filled(pos2(gx, base_y + 8.0), 1.0, theme::TEXT_FAINT.gamma_multiply(0.5));
            gx += 12.0;
        }

        // what happens to the cards: effects over them, the arrow in one
        let t_in = (now - self.since) as f32;
        let total = (self.until - self.since) as f32;
        let target = self.visit.clone().and_then(|id| self.card(&id));
        if let Some(rect) = target {
            match self.state {
                State::Inspect => card_effect(&over_cards, rect, self.kind, t_in, total, self.x, base_y),
                State::Cable => draw_cable(&over_cards, self.hand(rect.center().x), pos2(rect.center().x, rect.bottom()), rect, t_in, total),
                State::Shoot if t_in >= HIT_AT as f32 => {
                    // the arrow lands: a flash and a ring on the card
                    let s = t_in - HIT_AT as f32;
                    if s < 0.45 {
                        let hit = rect.min + rect.size() * self.aim_frac;
                        over_cards.rect_filled(rect, 10.0, Color32::WHITE.gamma_multiply(0.22 * (1.0 - s / 0.45)));
                        over_cards.circle_stroke(hit, 8.0 + s * 90.0, egui::Stroke::new(2.0, theme::ACCENT_HOVER.gamma_multiply(1.0 - s / 0.45)));
                    }
                }
                State::Note => {
                    // a sticky note is slapped on the card, stays a while and peels off
                    let note = Rect::from_min_size(rect.min + vec2(rect.width() - 64.0, 8.0), vec2(48.0, 40.0));
                    if t_in < 0.9 {
                        // it flies up to the card
                        let from = pos2(self.x, base_y - 70.0);
                        let k = cubic_out(t_in / 0.9);
                        let pos = from + (note.center() - from) * k;
                        over_cards.rect_filled(Rect::from_center_size(pos, vec2(20.0 + 28.0 * k, 17.0 + 23.0 * k)), 2.0, BULB);
                    } else {
                        let pop = cubic_out(((t_in - 0.9) / 0.15).clamp(0.0, 1.0));
                        let peel = ((t_in - (total - 1.0)) / 1.0).clamp(0.0, 1.0);
                        let off = vec2(peel * 14.0, peel * peel * 70.0);
                        let a = pop * (1.0 - peel);
                        over_cards.rect_filled(note.translate(off + vec2(2.0, 3.0)), 2.0, Color32::from_black_alpha((60.0 * a) as u8));
                        over_cards.rect_filled(note.translate(off), 2.0, BULB.gamma_multiply(a));
                        for k in 0..3 {
                            let y = note.top() + 11.0 + k as f32 * 8.0;
                            over_cards.line_segment([pos2(note.left() + 7.0, y) + off, pos2(note.right() - 7.0 - k as f32 * 5.0, y) + off], egui::Stroke::new(1.5, EYE.gamma_multiply(0.55 * a)));
                        }
                        if t_in < 1.4 {
                            let s = (t_in - 0.9) / 0.5;
                            over_cards.circle_stroke(note.center(), 10.0 + s * 40.0, egui::Stroke::new(1.8, BULB.gamma_multiply((1.0 - s).clamp(0.0, 1.0))));
                        }
                    }
                }
                State::Pull if t_in < FREE_AT as f32 => {
                    // pulling at the arrow: the card shivers
                    let s = (t_in * 24.0).sin();
                    over_cards.rect_stroke(rect.expand(1.0 + s.abs() * 2.0), 10.0, egui::Stroke::new(1.6, theme::WARN.gamma_multiply(0.6)), egui::StrokeKind::Outside);
                }
                _ => {}
            }
        }
        if let Some(s) = &self.stuck {
            if let Some(rect) = self.card(&s.id) {
                let tip = rect.min + rect.size() * s.frac;
                // it trembles a little while Shelly pulls
                let tremble = if self.state == State::Pull && t_in < FREE_AT as f32 { (t_in * 40.0).sin() * 2.5 } else { 0.0 };
                let tail = tip + s.dir * 48.0 + vec2(-s.dir.y, s.dir.x) * tremble;
                arrow(&over_cards, tail, tip, 1.0);
            }
        }
        // a freed arrow flies back to the hand
        if let Some((tip, t0)) = self.returning {
            let k = ((now - t0) / BACK_TIME).clamp(0.0, 1.0) as f32;
            if k < 1.0 {
                let to = self.hand(tip.x) + vec2(0.0, -20.0);
                let pos = tip + (to - tip) * cubic_out(k);
                let u = (to - tip).normalized();
                arrow(&painter.with_clip_rect(view.union(strip)), pos - u * 22.0, pos + u * 22.0, 1.0);
            }
        }

        // clicks, picking it up, and the pointer; `feet` is where it stands (up on a card, in the air)
        let feet = base_y - self.alt;
        let hit = Rect::from_center_size(pos2(self.x, feet - 34.0), vec2(16.0 * PX + 16.0, 12.0 * PX + 20.0));
        let resp = ui.interact(hit, ui.scope_id().with("shelly"), Sense::click_and_drag());
        if resp.drag_started() && self.state != State::Carried {
            self.pick_up(now);
        }
        if resp.dragged() {
            if self.state != State::Carried {
                self.pick_up(now);
            }
            if let Some(p) = resp.interact_pointer_pos() {
                self.carry(p, dt, min_x, max_x);
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.drag_stopped() && self.state == State::Carried {
            let p = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.hover_pos())).unwrap_or(pos2(self.x, feet - 40.0));
            self.put_down(p, now);
        }
        if resp.clicked() {
            self.poke(now);
        }
        // the pointer resting on it for a moment: it is petted
        let still = ui.input(|i| i.pointer.delta() == Vec2::ZERO);
        if resp.hovered() && !resp.dragged() && still && self.free_for_pet() && now >= self.pet_next {
            let since = *self.hover_since.get_or_insert(now);
            if now - since > 1.4 {
                self.hover_since = None;
                self.pet_next = now + 8.0;
                self.visit = None;
                self.enter(State::Pet, now, 2.6);
            }
        } else {
            self.hover_since = None;
        }
        let feet = base_y - self.alt;
        let look = ui.input(|i| i.pointer.hover_pos()).map(|p| (p.x - self.x, (p.y - (feet - 30.0)).abs())).filter(|(dx, dy)| dx.abs() < 300.0 && *dy < 220.0).map(|(dx, _)| dx);
        let target_pos = if matches!(self.state, State::Inspect | State::Shoot | State::Pull | State::Cable | State::Note) { target.map(|r| r.center()) } else { None };

        draw(&painter.with_clip_rect(view.union(strip)), self, feet, now, look, target_pos);

        // loose bits: code, z, confetti (their positions are relative to the baseline)
        for b in &self.bits {
            let age = (now - b.born) as f32;
            let k = (age / b.life).clamp(0.0, 1.0);
            let fade = if k < 0.15 { k / 0.15 } else { 1.0 - ((k - 0.5) / 0.5).clamp(0.0, 1.0) };
            let p = pos2(b.pos.x, base_y + b.pos.y);
            match b.glyph {
                Some(g) => {
                    let wiggle = if g == "z" || g == "Z" { (age * 4.0).sin() * 3.0 } else { 0.0 };
                    over_cards.text(p + vec2(wiggle, 0.0), Align2::CENTER_CENTER, g, FontId::monospace(b.size), b.color.gamma_multiply(fade.clamp(0.0, 1.0)));
                }
                None => {
                    over_cards.rect_filled(Rect::from_center_size(p, vec2(b.size, b.size * 0.7)), 0.0, b.color.gamma_multiply((1.0 - k).clamp(0.0, 1.0)));
                }
            }
        }

        // resting: slow; moving: smooth; carried or falling: as smooth as it gets; asleep: hardly at all;
        // and no frames at all while the window is in the background
        if focused {
            let ms = if matches!(self.state, State::Carried | State::Fall | State::Chute | State::JetDown) {
                16
            } else if self.deep_sleep {
                500
            } else {
                match self.state {
                    State::Sleep | State::Idle => 100,
                    _ if self.calm => 50,
                    _ => 40,
                }
            };
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(ms));
        }
    }
}

/// A block of the sprite: grid position and size in pixels.
fn block(p: &egui::Painter, origin: Pos2, gx: f32, gy: f32, w: f32, h: f32, color: Color32) {
    let min = pos2((origin.x + gx * PX).round(), (origin.y + gy * PX).round());
    p.rect_filled(Rect::from_min_size(min, vec2(w * PX, h * PX)), 0.0, color);
}

/// An open eye: a white block with a dark pupil that looks left, right or ahead.
fn open_eye(p: &egui::Painter, origin: Pos2, gx: f32, gy: f32, h: f32, look: f32, up: bool) {
    block(p, origin, gx, gy, 2.0, h, EYE_WHITE);
    let px = gx + if look > 0.0 { 1.0 } else { 0.0 };
    let py = if up { gy } else { gy + h - 1.0 };
    block(p, origin, px, py, 1.0, 1.0, EYE);
}

fn paint_rows(p: &egui::Painter, origin: Pos2, rows: &[&str], row0: f32) {
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let color = match ch {
                'b' => SHELL_EDGE,
                'B' => theme::ACCENT,
                'l' => SHELL_LIGHT,
                'o' => BODY_C,
                'd' => BODY_D,
                _ => continue,
            };
            block(p, origin, x as f32, row0 + y as f32, 1.0, 1.0, color);
        }
    }
}

/// An arrow: a shaft from `tail` to `head`, a point and two feathers.
fn arrow(p: &egui::Painter, tail: Pos2, head: Pos2, alpha: f32) {
    let d = head - tail;
    let len = d.length().max(1.0);
    let u = d / len;
    let n = vec2(-u.y, u.x);
    p.line_segment([tail, head], egui::Stroke::new(2.4, WOOD.gamma_multiply(alpha)));
    p.add(egui::Shape::convex_polygon(vec![head + u * 6.0, head + n * 3.2, head - n * 3.2], SILVER.gamma_multiply(alpha), egui::Stroke::NONE));
    for k in 0..2 {
        let o = u * (3.0 + k as f32 * 4.0);
        p.line_segment([tail + o, tail + o + n * 4.0 - u * 3.0], egui::Stroke::new(1.8, PINK.gamma_multiply(alpha)));
        p.line_segment([tail + o, tail + o - n * 4.0 - u * 3.0], egui::Stroke::new(1.8, PINK.gamma_multiply(alpha)));
    }
}

/// A small label over a card: what is being done, and "ok" at the end.
fn card_label(p: &egui::Painter, rect: Rect, word: &str, color: Color32, t: f32) {
    let pop = cubic_out((t / 0.2).clamp(0.0, 1.0));
    let w = 12.0 + word.len() as f32 * 7.5;
    let r = Rect::from_center_size(pos2(rect.right() - w / 2.0 - 8.0, rect.top() + 14.0 - 6.0 * (1.0 - pop)), vec2(w, 20.0));
    p.rect_filled(r, 8.0, theme::INSET.gamma_multiply(pop));
    p.text(r.center(), Align2::CENTER_CENTER, word, FontId::monospace(12.0), color.gamma_multiply(pop));
}

/// What Shelly does to a card it is looking up at. `kind`: 0 ping, 1 reboot,
/// 2 polish. `t` seconds so far of `total`.
fn card_effect(p: &egui::Painter, rect: Rect, kind: u8, t: f32, total: f32, from_x: f32, base_y: f32) {
    let done = t > total * 0.72;
    match kind % 3 {
        0 => {
            // packets fly up from Shelly to the card, a ring spreads over it
            let start = pos2(from_x, base_y - 70.0);
            let end = pos2(rect.center().x, rect.bottom());
            if !done {
                for k in 0..3 {
                    let ph = (t * 0.9 + k as f32 / 3.0) % 1.0;
                    let pos = start + (end - start) * ph;
                    p.circle_filled(pos, 3.2, theme::ACCENT_HOVER);
                    p.circle_filled(pos, 7.0, theme::ACCENT_HOVER.gamma_multiply(0.2));
                }
            }
            for j in 0..2 {
                let ph = (t * 1.1 + j as f32 * 0.5) % 1.0;
                p.rect_stroke(rect.expand(ph * 16.0), 10.0 + ph * 8.0, egui::Stroke::new(1.6, theme::ACCENT_HOVER.gamma_multiply((1.0 - ph) * 0.7)), egui::StrokeKind::Outside);
            }
            card_label(p, rect, if done { "yay!" } else { "boop" }, if done { PINK } else { theme::TEXT_DIM }, t);
        }
        1 => {
            // reboot: the card flickers red, then comes back green
            let tint = if t < 1.4 {
                if ((t * 14.0) as i32) % 2 == 0 {
                    Some(PINK.gamma_multiply(0.22))
                } else {
                    None
                }
            } else {
                Some(theme::ACCENT_HOVER.gamma_multiply(0.16 * (1.0 - ((t - 1.4) / 1.6).clamp(0.0, 1.0))))
            };
            if let Some(c) = tint {
                p.rect_filled(rect, 10.0, c);
            }
            card_label(p, rect, if done { "yay!" } else { "bonk" }, if done { PINK } else { theme::TEXT_DIM }, t);
        }
        _ => {
            // polish: sparkles that come and go over the card
            for k in 0..4 {
                let on = ((t * 4.0) as i32 + k) % 3 == 0;
                if on {
                    let seed = ((t * 4.0) as i32 * 7 + k * 13) as f32;
                    let fx = ((seed * 0.37).sin() * 0.5 + 0.5) * 0.8 + 0.1;
                    let fy = ((seed * 0.73).cos() * 0.5 + 0.5) * 0.7 + 0.15;
                    sparkle(p, rect.min + vec2(rect.width() * fx, rect.height() * fy), 6.0, Color32::WHITE);
                }
            }
            card_label(p, rect, if done { "yay!" } else { "shine" }, if done { PINK } else { theme::TEXT_DIM }, t);
        }
    }
}

/// A network cable from Shelly's hand to the bottom of a card. It grows, sags,
/// carries packets while it is plugged in, and is drawn back in at the end.
fn draw_cable(p: &egui::Painter, a: Pos2, b: Pos2, rect: Rect, t: f32, total: f32) {
    let grow = cubic_out((t / 0.9).clamp(0.0, 1.0)) * (1.0 - cubic_out(((t - (total - 0.7)) / 0.6).clamp(0.0, 1.0)));
    if grow <= 0.0 {
        return;
    }
    // a curve with some slack in it
    let ctrl = pos2((a.x + b.x) / 2.0 + 60.0, (a.y + b.y) / 2.0 + 30.0);
    let point = |k: f32| {
        let u = 1.0 - k;
        pos2(u * u * a.x + 2.0 * u * k * ctrl.x + k * k * b.x, u * u * a.y + 2.0 * u * k * ctrl.y + k * k * b.y)
    };
    let n = 30;
    let pts: Vec<Pos2> = (0..=n).map(|i| point(i as f32 / n as f32 * grow)).collect();
    p.add(egui::Shape::line(pts.clone(), egui::Stroke::new(4.0, Color32::from_black_alpha(90))));
    p.add(egui::Shape::line(pts, egui::Stroke::new(2.4, theme::ACCENT_HOVER)));
    if grow >= 0.98 && t < total - 0.7 {
        // the plug in the card, and data running along the cable
        p.rect_filled(Rect::from_center_size(b + vec2(0.0, 0.0), vec2(12.0, 6.0)), 1.5, SILVER_D);
        for k in 0..3 {
            let ph = (t * 0.8 + k as f32 / 3.0) % 1.0;
            p.circle_filled(point(ph), 3.0, Color32::WHITE);
            p.circle_filled(point(ph), 6.0, theme::ACCENT_HOVER.gamma_multiply(0.25));
        }
        card_label(p, rect, "bzzt!", PINK, t - 0.9);
    }
    p.rect_filled(Rect::from_center_size(a, vec2(8.0, 6.0)), 1.0, SILVER_D);
}

/// A cup with a handle; `lift` 0..1 is how far it is raised.
fn cup(p: &egui::Painter, at: Pos2, lift: f32) {
    let c = at + vec2(0.0, -20.0 * lift);
    p.rect_filled(Rect::from_center_size(c, vec2(18.0, 18.0)), 3.0, Color32::from_rgb(0xEC, 0xEE, 0xF4));
    p.rect_filled(Rect::from_min_size(c + vec2(-9.0, -9.0), vec2(18.0, 5.0)), 2.0, Color32::from_rgb(0x6B, 0x45, 0x2A));
    p.rect_stroke(Rect::from_center_size(c + vec2(12.0, 0.0), vec2(8.0, 10.0)), 3.0, egui::Stroke::new(2.0, Color32::from_rgb(0xEC, 0xEE, 0xF4)), egui::StrokeKind::Inside);
}

/// Draws the figure for the current state. `base_y` is where its feet stand;
/// `target` is the middle of the card it works on, when there is one.
fn draw(p: &egui::Painter, m: &Mascot, base_y: f32, now: f64, look: Option<f32>, target: Option<Pos2>) {
    let t = (now - m.since) as f32;
    let state = m.state;
    let total_len = (m.until - m.since).min(100.0) as f32;
    let sitting = matches!(state, State::Type | State::Sleep | State::Sun | State::Fish);
    // the body bobs while walking, rises and falls when it hops
    let step = ((m.x / 9.0) as i32).rem_euclid(2);
    let mut lift = match state {
        State::Walk => {
            if step == 0 {
                0.0
            } else {
                PX
            }
        }
        State::Hop => {
            let k = (t / 0.5).clamp(0.0, 1.0);
            4.0 * k * (1.0 - k) * 44.0
        }
        State::Jetpack => jet_height(t, total_len),
        State::Dance => (t * 7.0).sin().abs() * 10.0,
        State::Music => (t * 6.0).sin().abs() * 3.0,
        State::Pushups => -((t * 4.0).sin() * 0.5 + 0.5) * 10.0,
        State::Skate => 8.0,
        State::Sneeze if t > 1.2 && t < 1.45 => 6.0,
        // stamping its feet: it jumps; hitting its head: it sinks a little with every blow
        State::Angry if m.angry_n % 3 == 2 => (t * 9.0).sin().abs() * 8.0,
        State::Angry => {
            if (t / 0.45).fract() < 0.3 {
                -2.0
            } else {
                0.0
            }
        }
        State::Pet => (t * 5.0).sin().abs() * 3.0,
        _ => 0.0,
    };
    // a breath while it sleeps
    if state == State::Sleep {
        lift -= ((t * 1.6).sin() * 0.5 + 0.5) * 3.0;
    }
    // which way it faces (sideways), and where it aims (up at the card)
    let toward = target.map(|c| (c.x - m.x).signum()).filter(|d| *d != 0.0);
    let dir = toward.unwrap_or(m.face);
    let sway = match state {
        State::Dizzy => (t * 9.0).sin() * 4.0,
        State::Sneeze if t > 1.2 && t < 1.45 => -8.0 * m.face,
        State::Skate => (t * 3.0).sin() * 2.0,
        State::Dance => (t * 7.0).sin() * 6.0,
        // leaning back and forth while pulling
        State::Pull if t < FREE_AT as f32 => (t * 16.0).sin() * 3.0 * -dir,
        State::Scared => (t * 38.0).sin() * 2.4,
        State::Angry => (t * 30.0).sin() * 1.6,
        State::Fall => (t * 22.0).sin() * 2.0,
        State::Carried => (-m.carry_v.x * 0.03).clamp(-16.0, 16.0),
        State::Chute => (t * 1.7).sin() * 6.0,
        _ => 0.0,
    };
    let sit_rows = if sitting { 1.0 } else { 0.0 };
    // the grid is 10 rows tall (shell 3, body 5, legs 2); the feet stand on `base_y`
    let origin = pos2(m.x - 8.0 * PX + sway, base_y - 10.0 * PX - lift);

    // shadow: smaller when it hops; when it is up in the air it lies on the ground far below
    let airborne = matches!(state, State::Carried | State::Fall | State::Chute | State::JetDown);
    if airborne || state == State::Repair {
        let far = (m.alt / 380.0).clamp(0.0, 0.5);
        let alpha = (70.0 * (1.0 - m.alt / 450.0).clamp(0.25, 1.0)) as u8;
        p.rect_filled(Rect::from_center_size(pos2(m.x, m.base_y + 2.0), vec2(12.0 * PX * (1.0 - far), 6.0)), 3.0, Color32::from_black_alpha(alpha));
    } else {
        let squeeze = 1.0 - (lift / 90.0).clamp(0.0, 0.4);
        p.rect_filled(Rect::from_center_size(pos2(m.x, base_y + 2.0), vec2(12.0 * PX * squeeze, 6.0)), 3.0, Color32::from_black_alpha(70));
    }

    // the body
    paint_rows(p, origin, &BODY, sit_rows);
    paint_hat(p, origin, m.hat.unwrap_or_else(season_hat), sit_rows);

    // the eyes: toward the card it is working on, toward where it walks, toward the pointer
    let blink = now < m.blink_until;
    let dx = match (state, look) {
        (State::Inspect | State::Shoot | State::Pull | State::Cable | State::Repair, _) => {
            let d = target.map(|c| c.x - m.x).unwrap_or(0.0);
            if d.abs() < 24.0 {
                0.0
            } else {
                d.signum()
            }
        }
        (State::Plane, _) => (plane_at(m, t, total_len, m.face).0.x - m.x).signum(),
        (State::Idle | State::Walk, Some(d)) if d.abs() > 14.0 => d.signum(),
        (State::Walk, _) => (m.target - m.x).signum(),
        _ => 0.0,
    };
    let ey = 4.0 + sit_rows;
    let (lx, rx) = (5.0 + dx, 9.0 + dx);
    let hit_done = state == State::Shoot && t >= HIT_AT as f32;
    // looking up at a card: the eyes sit a little higher
    let up = if matches!(state, State::Inspect | State::Shoot | State::Pull | State::Cable | State::Note | State::Plane | State::Scope | State::Kite | State::Balloon) { -0.5 } else { 0.0 };
    match state {
        State::Sleep | State::Sneeze | State::Sun => {
            block(p, origin, 5.0, ey + 1.0, 2.0, 0.6, EYE);
            block(p, origin, 9.0, ey + 1.0, 2.0, 0.6, EYE);
        }
        State::Dizzy => {
            for ox in [4.0_f32, 9.0] {
                block(p, origin, ox, ey - 0.5, 1.0, 1.0, EYE);
                block(p, origin, ox + 2.0, ey - 0.5, 1.0, 1.0, EYE);
                block(p, origin, ox + 1.0, ey + 0.5, 1.0, 1.0, EYE);
                block(p, origin, ox, ey + 1.5, 1.0, 1.0, EYE);
                block(p, origin, ox + 2.0, ey + 1.5, 1.0, 1.0, EYE);
            }
        }
        State::Wave | State::Flex | State::Dance | State::Music | State::Bubbles | State::Karate | State::Juggle => {
            // happy eyes: a small arch
            for ox in [5.0_f32, 9.0] {
                block(p, origin, ox, ey + 1.0, 1.0, 1.0, EYE);
                block(p, origin, ox + 1.0, ey, 1.0, 1.0, EYE);
                block(p, origin, ox + 2.0, ey + 1.0, 1.0, 1.0, EYE);
            }
        }
        State::Shoot if hit_done => {
            // pleased with the shot
            for ox in [lx, rx] {
                block(p, origin, ox, ey + 1.0, 1.0, 1.0, EYE);
                block(p, origin, ox + 1.0, ey, 1.0, 1.0, EYE);
            }
        }
        State::Shoot => {
            // aiming: one eye shut
            open_eye(p, origin, lx, ey + up, 2.0, dx, true);
            block(p, origin, rx, ey + 1.0 + up, 2.0, 1.0, EYE);
        }
        State::Angry => {
            // small hard eyes under slanted brows
            for ox in [5.0_f32, 9.0] {
                block(p, origin, ox, ey + 0.4, 2.0, 1.4, EYE_WHITE);
                block(p, origin, ox + 0.5, ey + 0.8, 1.0, 1.0, EYE);
            }
            block(p, origin, 4.5, ey - 0.9, 1.6, 0.7, EYE);
            block(p, origin, 6.0, ey - 0.3, 1.2, 0.7, EYE);
            block(p, origin, 8.8, ey - 0.3, 1.2, 0.7, EYE);
            block(p, origin, 9.9, ey - 0.9, 1.6, 0.7, EYE);
        }
        State::Scared | State::Fall | State::Carried => {
            // wide open, with tiny pupils
            for ox in [5.0_f32, 9.0] {
                block(p, origin, ox, ey - 0.5, 2.0, 3.0, EYE_WHITE);
                block(p, origin, ox + 0.5, ey + 0.5, 1.0, 1.0, EYE);
            }
        }
        State::Chute | State::Pet => {
            for ox in [5.0_f32, 9.0] {
                block(p, origin, ox, ey + 1.0, 1.0, 1.0, EYE);
                block(p, origin, ox + 1.0, ey, 1.0, 1.0, EYE);
                block(p, origin, ox + 2.0, ey + 1.0, 1.0, 1.0, EYE);
            }
        }
        State::Yawn => {
            block(p, origin, 5.0, ey + 1.0, 2.0, 0.6, EYE);
            block(p, origin, 9.0, ey + 1.0, 2.0, 0.6, EYE);
        }
        State::Idea => {
            open_eye(p, origin, lx, ey - 0.5, 3.0, 0.0, true);
            open_eye(p, origin, rx, ey - 0.5, 3.0, 0.0, true);
        }
        State::Coffee if ((t * 0.9).sin() * 0.5 + 0.5) > 0.6 => {
            // sipping: eyes shut
            block(p, origin, 5.0, ey + 1.0, 2.0, 0.6, EYE);
            block(p, origin, 9.0, ey + 1.0, 2.0, 0.6, EYE);
        }
        _ => {
            if blink {
                block(p, origin, lx, ey + 1.0, 2.0, 1.0, EYE);
                block(p, origin, rx, ey + 1.0, 2.0, 1.0, EYE);
            } else {
                open_eye(p, origin, lx, ey + up, 2.0, dx, up < 0.0);
                open_eye(p, origin, rx, ey + up, 2.0, dx, up < 0.0);
            }
        }
    }

    // rosy cheeks (red when it is angry)
    if !matches!(state, State::Sun) {
        let cheek = if state == State::Angry { theme::ERROR.gamma_multiply(0.9) } else { CHEEK.gamma_multiply(0.75) };
        block(p, origin, 3.0, ey + 1.5, 1.0, 1.0, cheek);
        block(p, origin, 12.0, ey + 1.5, 1.0, 1.0, cheek);
    }

    // mouths, for the states that have one
    match state {
        State::Angry => block(p, origin, 6.5, ey + 2.3, 3.0, 0.7, EYE),
        State::Scared => {
            let k = if ((t * 14.0) as i32) % 2 == 0 { 0.0 } else { 0.4 };
            block(p, origin, 6.5, ey + 2.7 + k * 0.0, 1.5, 0.7, EYE);
            block(p, origin, 8.0, ey + 2.7 + k, 1.5, 0.7, EYE);
        }
        State::Fall => block(p, origin, 6.5, ey + 2.5, 3.0, 1.3, EYE),
        State::Carried => block(p, origin, 7.0, ey + 2.6, 2.0, 1.0, EYE),
        State::Yawn => {
            let k = (t / 1.8 * std::f32::consts::PI).sin().max(0.0);
            block(p, origin, 6.5, ey + 2.0, 3.0, 0.6 + 1.6 * k, EYE);
        }
        State::Pet => block(p, origin, 7.0, ey + 2.5, 2.0, 0.6, EYE),
        _ => {}
    }

    // legs, unless it sits
    if !sitting {
        let tucked = state == State::Hop;
        for (i, col) in [2.5_f32, 5.5, 8.5, 11.5].into_iter().enumerate() {
            let up = match state {
                State::Walk => (i as i32 + step) % 2 == 1,
                State::Scared => ((t * 18.0) as i32 + i as i32) % 2 == 0,
                State::Carried | State::Chute | State::Fall => ((t * 4.0) as i32 + i as i32) % 2 == 0,
                State::Angry if m.angry_n % 3 == 2 => ((t * 9.0) as i32 + i as i32) % 2 == 0,
                _ => tucked,
            };
            let h = if up { 1.0 } else { 2.0 };
            block(p, origin, col, 8.0, 2.0, h, BODY_D);
            // the tip curls a little outward
            let curl = if i < 2 { -0.5 } else { 1.5 };
            block(p, origin, col + curl, 8.0 + h - 1.0, 1.0, 1.0, CLAW);
        }
    }

    // the arms
    let arm = |gx: f32, gy: f32, h: f32| {
        block(p, origin, gx, gy, 2.0, h, BODY_C);
        block(p, origin, gx, gy + h - 1.0, 2.0, 1.0, CLAW);
    };
    let (near, far) = if dir >= 0.0 { (14.0, 0.0) } else { (0.0, 14.0) };
    match state {
        State::Wave => {
            arm(0.0, 5.0, 3.0);
            let sway = if ((t * 6.0) as i32) % 2 == 0 { 14.0 } else { 13.0 };
            arm(sway, 1.0, 4.0);
        }
        State::Flex => {
            let pump = if ((t * 5.0) as i32) % 2 == 0 { 0.0 } else { 1.0 };
            arm(0.0, 2.0 + pump, 4.0);
            arm(14.0, 2.0 + pump, 4.0);
            block(p, origin, 0.0, 1.0 + pump, 2.0, 1.0, BODY_D);
            block(p, origin, 14.0, 1.0 + pump, 2.0, 1.0, BODY_D);
        }
        State::Hop => {
            arm(0.0, 3.0, 3.0);
            arm(14.0, 3.0, 3.0);
        }
        State::Dizzy => {
            let k = ((t * 8.0) as i32) % 2;
            arm(0.0, 5.0 + k as f32, 3.0);
            arm(14.0, 6.0 - k as f32, 3.0);
        }
        State::Inspect => {
            // an arm reaches up toward the card: tapping, pressing or rubbing
            let busy = match m.kind % 3 {
                0 => ((t * 4.0) as i32) % 2,
                1 => ((t * 7.0) as i32) % 2,
                _ => ((t * 9.0) as i32) % 3,
            };
            arm(far, 5.0, 3.0);
            arm(near, 2.0 + busy as f32 * 0.5, 4.0);
        }
        State::Cable => {
            // one hand holds the cable up toward the card
            arm(far, 5.0, 3.0);
            arm(near, 3.0, 3.0);
        }
        State::Shoot => {
            // one arm holds the bow out, the other draws the string
            let raised = if hit_done { 2.0 } else { 3.0 };
            arm(near, raised, 3.0);
            arm(far, 4.0, 3.0);
        }
        State::Pull => {
            let tug = if t < FREE_AT as f32 { ((t * 8.0) as i32) % 2 } else { 0 };
            arm(far, 5.0, 3.0);
            if t < FREE_AT as f32 + BACK_TIME as f32 {
                arm(near, 2.0 + tug as f32 * 0.5, 4.0);
            } else {
                // the arrow in the raised hand
                arm(near, 2.0, 4.0);
            }
        }
        State::Coffee => {
            // one hand brings the cup up and down
            let sip = (t * 0.9).sin() * 0.5 + 0.5;
            arm(0.0, 5.0, 3.0);
            arm(14.0, 4.0 - sip, 3.0);
            cup(p, pos2(m.x + 8.0 * PX + 16.0 + sway, origin.y + 4.5 * PX), sip);
        }
        State::Juggle | State::Dance | State::Bubbles | State::Jetpack | State::JetDown | State::Plane => {
            let k = ((t * 6.0) as i32) % 2;
            arm(0.0, 3.0 + k as f32 * 0.5, 3.0);
            arm(14.0, 3.5 - k as f32 * 0.5, 3.0);
        }
        State::Karate => {
            let chop = t > 1.0;
            arm(far, 5.0, 3.0);
            arm(near, if chop { 5.0 } else { 1.5 }, if chop { 3.0 } else { 4.0 });
        }
        State::Read | State::Scope | State::Paint | State::Fish | State::Kite | State::Balloon | State::Rain | State::Skate | State::Music | State::Pushups | State::Note | State::Sneeze | State::Sun => {
            arm(far, 5.0, 3.0);
            arm(near, 3.0, 3.0);
        }
        State::Angry => {
            if m.angry_n % 3 == 2 {
                // a tantrum: both fists going
                let k = ((t * 9.0) as i32) % 2;
                arm(0.0, 2.0 + k as f32, 3.0);
                arm(14.0, 3.0 - k as f32, 3.0);
            } else {
                // one hand slaps its own head, the other is a fist
                let hit = (t / 0.45).fract() < 0.3;
                arm(far, 5.0, 3.0);
                if hit {
                    arm(if dir >= 0.0 { 11.0 } else { 3.0 }, 0.0, 3.0);
                } else {
                    arm(near, -1.0, 3.5);
                }
            }
        }
        State::Scared => {
            // hands on its head
            arm(3.0, 1.0, 3.0);
            arm(11.0, 1.0, 3.0);
        }
        State::Fall => {
            let k = ((t * 12.0) as i32) % 2;
            arm(0.0, 0.5 + k as f32, 3.0);
            arm(14.0, 1.5 - k as f32, 3.0);
        }
        State::Carried => {
            arm(2.0, -1.0, 4.0);
            arm(12.0, -1.0, 4.0);
        }
        State::Chute => {
            arm(1.5, 0.0, 4.0);
            arm(12.5, 0.0, 4.0);
        }
        State::Yawn => {
            let k = (t / 1.8 * std::f32::consts::PI).sin().max(0.0);
            arm(0.0, 4.0 - 4.0 * k, 4.0);
            arm(14.0, 4.0 - 4.0 * k, 4.0);
        }
        State::Repair => {
            let working = (t % 4.5) < 3.0;
            arm(far, 5.0, 3.0);
            arm(near, if working { 2.0 + (((t * 5.0) as i32) % 2) as f32 } else { 3.0 }, if working { 4.0 } else { 3.0 });
        }
        State::Sleep | State::Type => {}
        _ => {
            arm(0.0, 5.0, 3.0);
            arm(14.0, 5.0, 3.0);
        }
    }

    // the laptop, with its back to us: silver lid with a blue shell on it
    if state == State::Type {
        block(p, origin, 1.0, 7.0, 14.0, 2.0, SILVER);
        block(p, origin, 0.0, 9.0, 16.0, 1.0, SILVER_D);
        block(p, origin, 7.0, 7.5, 2.0, 1.0, theme::ACCENT);
        // hands on the keys, taking turns
        let a = ((t * 8.0) as i32) % 2;
        block(p, origin, 3.0, 6.0 - a as f32 * 0.5, 2.0, 1.0, BODY_D);
        block(p, origin, 11.0, 5.5 + a as f32 * 0.5, 2.0, 1.0, BODY_D);
    }

    // the bow and the arrow on the string, or in flight
    if state == State::Shoot {
        if let Some(c) = target {
            let hit_point = m.visit.as_deref().and_then(|id| m.card(id)).map(|r| r.min + r.size() * m.aim_frac).unwrap_or(c);
            let hand = m.hand(hit_point.x);
            let u = (hit_point - hand).normalized();
            let n = vec2(-u.y, u.x);
            // drawing the string back takes a moment, the release is quick
            let draw_back = cubic_out(((t - 0.25) / 0.7).clamp(0.0, 1.0)) * if t < 0.95 { 1.0 } else { 0.0 };
            let pts: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let th = -1.1 + 2.2 * i as f32 / 12.0;
                    hand + u * th.cos() * 15.0 + n * th.sin() * 26.0
                })
                .collect();
            p.add(egui::Shape::line(pts.clone(), egui::Stroke::new(3.0, WOOD_D)));
            let wobble = if (0.95..1.2).contains(&t) { (t * 90.0).sin() * 2.0 } else { 0.0 };
            let nock = hand + u * (6.0 - 18.0 * draw_back) + n * wobble;
            let string = egui::Stroke::new(1.2, SILVER);
            p.line_segment([pts[0], nock], string);
            p.line_segment([nock, pts[pts.len() - 1]], string);
            if t < 0.95 {
                // the arrow lies on the string
                arrow(p, nock, nock + u * 40.0, 1.0);
            } else if t < HIT_AT as f32 {
                // it flies to the card along a flat arc
                let k = ((t - 0.95) / (HIT_AT as f32 - 0.95)).clamp(0.0, 1.0);
                let from = hand + u * 20.0;
                let to = hit_point - u * 20.0;
                let at = |k: f32| {
                    let b = from + (to - from) * k;
                    pos2(b.x, b.y - 14.0 * 4.0 * k * (1.0 - k))
                };
                let pos = at(k);
                let ahead = at((k + 0.04).min(1.0));
                let v = (ahead - pos).normalized();
                arrow(p, pos - v * 20.0, pos + v * 20.0, 1.0);
            }
        }
    }
    if state == State::Pull && t >= FREE_AT as f32 + BACK_TIME as f32 && t < 3.1 {
        // the arrow, held up high
        let hand = pos2(m.x + dir * 6.0 * PX, origin.y + 1.0 * PX);
        arrow(p, hand + vec2(0.0, 12.0), hand + vec2(dir * 4.0, -26.0), 1.0);
    }

    // what it holds, wears or stands on
    draw_extras(p, m, origin, base_y, t, dir);

    // above the head
    let top = origin.y;
    let head_x = m.x + sway;
    match state {
        State::Idea => {
            let pop = cubic_out((t / 0.25).clamp(0.0, 1.0));
            let flicker = 0.85 + 0.15 * (t * 18.0).sin();
            let c = pos2(head_x, top - 18.0 * pop);
            p.circle_filled(c, 22.0 * pop, BULB.gamma_multiply(0.18 * flicker));
            p.circle_filled(c, 10.0 * pop, BULB);
            p.rect_filled(Rect::from_center_size(c + vec2(0.0, 13.0 * pop), vec2(10.0 * pop, 5.0 * pop)), 1.0, SILVER_D);
            for k in 0..6 {
                let ang = k as f32 * std::f32::consts::TAU / 6.0 - 1.5;
                let (s, co) = ang.sin_cos();
                p.line_segment([c + vec2(co, s) * 15.0 * pop, c + vec2(co, s) * 22.0 * pop], egui::Stroke::new(2.0, BULB.gamma_multiply(flicker)));
            }
        }
        State::Hop => {
            // an exclamation mark in a small bubble
            let fade = (1.0 - ((t - 0.25) / 0.25).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let r = Rect::from_center_size(pos2(head_x + 34.0, top - 8.0 - lift * 0.2), vec2(24.0, 28.0));
            p.rect_filled(r, 8.0, Color32::WHITE.gamma_multiply(fade));
            p.text(r.center(), Align2::CENTER_CENTER, "!", FontId::new(18.0, theme::bold()), EYE.gamma_multiply(fade));
        }
        State::Shoot if hit_done => {
            // a bubble with the result
            let pop = cubic_out(((t - HIT_AT as f32) / 0.2).clamp(0.0, 1.0));
            let r = Rect::from_center_size(pos2(head_x, top - 14.0 * pop), vec2(78.0, 22.0));
            p.rect_filled(r, 8.0, theme::INSET.gamma_multiply(pop));
            p.text(r.center(), Align2::CENTER_CENTER, "bullseye", FontId::monospace(12.0), theme::OK.gamma_multiply(pop));
        }
        State::Dizzy => {
            for k in 0..3 {
                let a = t * 6.0 + k as f32 * std::f32::consts::TAU / 3.0;
                let c = pos2(head_x + a.cos() * 32.0, top + 6.0 + a.sin() * 8.0);
                sparkle(p, c, 7.0, BULB);
            }
        }
        State::Flex => {
            let on = ((t * 6.0) as i32) % 2 == 0;
            if on {
                sparkle(p, pos2(head_x - 52.0, top + 20.0), 6.0, BULB);
                sparkle(p, pos2(head_x + 52.0, top + 26.0), 5.0, BULB);
            }
        }
        _ => {}
    }
}


/// The name of a state as used for checks (`SHELLPORT_SHOT_MASCOT=jetpack`).
pub fn state_from_name(name: &str) -> Option<State> {
    Some(match name {
        "idle" => State::Idle,
        "walk" => State::Walk,
        "type" => State::Type,
        "sleep" => State::Sleep,
        "idea" => State::Idea,
        "flex" => State::Flex,
        "wave" => State::Wave,
        "hop" => State::Hop,
        "dizzy" => State::Dizzy,
        "visit" | "ping" => State::Inspect,
        "shoot" => State::Shoot,
        "pull" => State::Pull,
        "coffee" => State::Coffee,
        "cable" => State::Cable,
        "jetpack" => State::Jetpack,
        "music" => State::Music,
        "read" => State::Read,
        "juggle" => State::Juggle,
        "dance" => State::Dance,
        "fish" => State::Fish,
        "skate" => State::Skate,
        "scope" => State::Scope,
        "sun" => State::Sun,
        "rain" => State::Rain,
        "sneeze" => State::Sneeze,
        "karate" => State::Karate,
        "kite" => State::Kite,
        "paint" => State::Paint,
        "balloon" => State::Balloon,
        "bubbles" => State::Bubbles,
        "pushups" => State::Pushups,
        "note" => State::Note,
        "plane" => State::Plane,
        "angry" => State::Angry,
        "carried" => State::Carried,
        "fall" => State::Fall,
        "scared" => State::Scared,
        "chute" => State::Chute,
        "jetdown" => State::JetDown,
        "pet" => State::Pet,
        "yawn" => State::Yawn,
        "repair" => State::Repair,
        _ => return None,
    })
}

/// How high the jetpack carries it: up fast, a hover with a little bob, down gently.
fn jet_height(t: f32, total: f32) -> f32 {
    let up = cubic_out((t / 1.0).clamp(0.0, 1.0));
    let down = 1.0 - cubic_out(((t - (total - 1.3)) / 1.3).clamp(0.0, 1.0));
    let h = 120.0 * up.min(down);
    h + if h > 100.0 { (t * 5.0).sin() * 4.0 } else { 0.0 }
}

/// A small speech bubble.
fn bubble(p: &egui::Painter, at: Pos2, word: &str, color: Color32, alpha: f32) {
    let w = 14.0 + word.chars().count() as f32 * 7.6;
    let r = Rect::from_center_size(at, vec2(w, 22.0));
    p.rect_filled(r, 8.0, theme::INSET.gamma_multiply(alpha));
    p.text(r.center(), Align2::CENTER_CENTER, word, FontId::monospace(12.0), color.gamma_multiply(alpha));
}

/// The props and little extras of the many activities: what it holds, wears
/// or stands on. `t` seconds since it started this, `d` the way it faces.
fn draw_extras(p: &egui::Painter, m: &Mascot, origin: Pos2, base_y: f32, t: f32, d: f32) {
    let total = (m.until - m.since).min(100.0) as f32;
    let hx = m.x;
    let hand = pos2(hx + d * (8.0 * PX + 6.0), origin.y + 3.5 * PX);
    let top = origin.y;
    match m.state {
        State::Jetpack | State::JetDown => {
            // two tanks on its back and flames under them while it flies
            let fly = if m.state == State::JetDown { 20.0 } else { jet_height(t, total) };
            for sx in [-1.5_f32, 16.0] {
                block(p, origin, sx, 3.0, 1.5, 4.0, SILVER_D);
                block(p, origin, sx, 3.0, 1.5, 1.0, SILVER);
                block(p, origin, sx, 7.0, 1.5, 0.7, WOOD_D);
                if fly > 2.0 {
                    let cx = origin.x + (sx + 0.75) * PX;
                    let y0 = origin.y + 7.7 * PX;
                    let len = 20.0 + 8.0 * (t * 38.0 + sx).sin();
                    p.add(egui::Shape::convex_polygon(vec![pos2(cx - 6.0, y0), pos2(cx + 6.0, y0), pos2(cx, y0 + len)], FLAME, egui::Stroke::NONE));
                    p.add(egui::Shape::convex_polygon(vec![pos2(cx - 3.0, y0), pos2(cx + 3.0, y0), pos2(cx, y0 + len * 0.6)], BULB, egui::Stroke::NONE));
                }
            }
        }
        State::Music => {
            // headphones: a band over the shell, a cup on each side
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let th = std::f32::consts::PI * i as f32 / 16.0;
                    pos2(hx + th.cos() * 8.0 * PX, origin.y + 4.2 * PX - th.sin() * (4.8 * PX))
                })
                .collect();
            p.add(egui::Shape::line(pts, egui::Stroke::new(4.0, EYE)));
            for sx in [-1.0_f32, 1.0] {
                p.rect_filled(Rect::from_center_size(pos2(hx + sx * 8.0 * PX, origin.y + 5.0 * PX), vec2(13.0, 22.0)), 5.0, theme::ACCENT);
                p.rect_stroke(Rect::from_center_size(pos2(hx + sx * 8.0 * PX, origin.y + 5.0 * PX), vec2(13.0, 22.0)), 5.0, egui::Stroke::new(2.0, EYE), egui::StrokeKind::Inside);
            }
        }
        State::Read => {
            // a book held in front of the body; now and then a page turns
            let b = Rect::from_center_size(pos2(hx, origin.y + 7.0 * PX), vec2(58.0, 34.0));
            p.rect_filled(b.expand(3.0), 3.0, Color32::from_rgb(0x2A, 0x4F, 0x9E));
            p.rect_filled(Rect::from_min_max(b.min, pos2(b.center().x - 1.0, b.max.y)), 2.0, Color32::from_rgb(0xF2, 0xF0, 0xE6));
            p.rect_filled(Rect::from_min_max(pos2(b.center().x + 1.0, b.min.y), b.max), 2.0, Color32::from_rgb(0xE8, 0xE5, 0xD8));
            for side in [-1.0_f32, 1.0] {
                for k in 0..4 {
                    let y = b.top() + 7.0 + k as f32 * 7.0;
                    p.line_segment([pos2(hx + side * 4.0, y), pos2(hx + side * 24.0, y)], egui::Stroke::new(1.5, Color32::from_rgb(0xA8, 0xA6, 0x98)));
                }
            }
            let k = (t % 2.6) / 0.5;
            if k < 1.0 {
                // the turning page
                let w = 24.0 * (k * std::f32::consts::PI).cos();
                p.add(egui::Shape::convex_polygon(vec![pos2(hx, b.top()), pos2(hx + w, b.top() + 3.0), pos2(hx + w, b.bottom() - 1.0), pos2(hx, b.bottom())], Color32::from_rgb(0xFA, 0xF8, 0xEE), egui::Stroke::NONE));
            }
            if ((t * 0.4) as i32) % 3 == 2 {
                bubble(p, pos2(hx + 52.0, top - 8.0), "hmm", theme::TEXT_DIM, 1.0);
            }
        }
        State::Juggle => {
            // three balls going round above its hands
            let colors = [theme::ACCENT_HOVER, PINK, BULB];
            for (i, c) in colors.into_iter().enumerate() {
                let a = t * 5.2 + i as f32 * std::f32::consts::TAU / 3.0;
                let pos = pos2(hx + a.cos() * 38.0, origin.y + 6.0 - (a.sin() * 0.5 + 0.5) * 70.0);
                p.circle_filled(pos, 7.0, c);
                p.circle_filled(pos - vec2(2.0, 2.0), 2.0, Color32::WHITE.gamma_multiply(0.7));
            }
        }
        State::Fish => {
            // a pond, a rod, a bobber; after a while something bites
            let pond = pos2(hx + d * 120.0, base_y + 4.0);
            p.add(egui::Shape::ellipse_filled(pond, vec2(46.0, 9.0), theme::ACCENT.gamma_multiply(0.45)));
            p.add(egui::Shape::ellipse_stroke(pond, vec2(46.0, 9.0), egui::Stroke::new(1.2, theme::ACCENT_HOVER.gamma_multiply(0.6))));
            let tip = pos2(hand.x + d * 38.0, hand.y - 40.0);
            p.line_segment([hand, tip], egui::Stroke::new(2.4, WOOD_D));
            let tug = if (4.2..4.8).contains(&(t % 7.0)) { (t * 40.0).sin() * 3.0 } else { 0.0 };
            let bob = pos2(pond.x + d * 6.0, pond.y - 2.0 + (t * 3.0).sin() * 1.5 + tug);
            p.line_segment([tip, bob], egui::Stroke::new(1.0, SILVER));
            p.circle_filled(bob, 3.0, theme::ERROR);
            let c = t % 7.0;
            if (4.8..5.9).contains(&c) {
                // a fish leaps out and falls back
                let k = (c - 4.8) / 1.1;
                let pos = pos2(bob.x + d * 20.0 * k, pond.y - 4.0 * 4.0 * k * (1.0 - k) * 14.0);
                p.add(egui::Shape::convex_polygon(vec![pos + vec2(-9.0, 0.0), pos + vec2(0.0, -5.0), pos + vec2(9.0, 0.0), pos + vec2(0.0, 5.0)], theme::OK, egui::Stroke::NONE));
                p.add(egui::Shape::convex_polygon(vec![pos + vec2(9.0, 0.0), pos + vec2(15.0, -5.0), pos + vec2(15.0, 5.0)], theme::OK, egui::Stroke::NONE));
                p.circle_filled(pos + vec2(-4.0, -1.0), 1.4, EYE);
            }
        }
        State::Skate => {
            // a board with wheels under its feet
            let y = base_y - 4.0;
            p.rect_filled(Rect::from_center_size(pos2(hx, y - 4.0), vec2(92.0, 7.0)), 3.0, Color32::from_rgb(0x2E, 0x8B, 0x7A));
            p.rect_filled(Rect::from_center_size(pos2(hx, y - 4.0), vec2(92.0, 3.0)), 1.5, Color32::from_rgb(0x5F, 0xD3, 0xBE));
            for sx in [-30.0_f32, 30.0] {
                p.circle_filled(pos2(hx + sx, y + 1.0), 4.5, SILVER_D);
                p.circle_filled(pos2(hx + sx, y + 1.0), 1.6, EYE);
            }
            if ((t * 0.6) as i32) % 4 == 3 {
                bubble(p, pos2(hx + m.skate_dir * 56.0, top - 6.0), "yeah!", theme::OK, 1.0);
            }
        }
        State::Scope => {
            // a telescope that swings slowly back and forth
            let ang = -0.55 + 0.35 * (t * 0.9).sin();
            let u = vec2(d * ang.cos(), ang.sin());
            let end = hand + u * 52.0;
            p.line_segment([hand - u * 6.0, end], egui::Stroke::new(8.0, SILVER_D));
            p.line_segment([hand + u * 22.0, end], egui::Stroke::new(11.0, SILVER));
            p.circle_filled(end, 7.0, theme::ACCENT_HOVER.gamma_multiply(0.6));
            p.circle_stroke(end, 7.0, egui::Stroke::new(2.0, EYE));
            if ((t * 0.7) as i32) % 2 == 1 {
                bubble(p, pos2(hx - d * 50.0, top - 8.0), "?", BULB, 1.0);
            }
        }
        State::Sun => {
            // a deckchair, sunglasses, a drink and a sun
            let y = base_y;
            p.rect_filled(Rect::from_min_max(pos2(hx - 58.0, y - 10.0), pos2(hx + 58.0, y - 4.0)), 3.0, Color32::from_rgb(0xE0, 0x6C, 0x4C));
            for k in 0..6 {
                p.rect_filled(Rect::from_min_size(pos2(hx - 58.0 + k as f32 * 20.0, y - 10.0), vec2(10.0, 6.0)), 0.0, Color32::from_rgb(0xF2, 0xE9, 0xD8));
            }
            p.line_segment([pos2(hx - 50.0, y - 4.0), pos2(hx - 58.0, y + 6.0)], egui::Stroke::new(3.0, WOOD_D));
            p.line_segment([pos2(hx + 50.0, y - 4.0), pos2(hx + 58.0, y + 6.0)], egui::Stroke::new(3.0, WOOD_D));
            block(p, origin, 3.5, 5.2, 4.0, 1.6, EYE);
            block(p, origin, 8.5, 5.2, 4.0, 1.6, EYE);
            block(p, origin, 7.5, 5.5, 1.0, 0.5, EYE);
            let sun = pos2(hx + 90.0, top - 6.0);
            p.circle_filled(sun, 14.0, BULB);
            for k in 0..10 {
                let a = k as f32 * std::f32::consts::TAU / 10.0 + t * 0.4;
                p.line_segment([sun + vec2(a.cos(), a.sin()) * 19.0, sun + vec2(a.cos(), a.sin()) * 26.0], egui::Stroke::new(2.0, BULB));
            }
            let glass = pos2(hx + 74.0, y - 20.0);
            p.add(egui::Shape::convex_polygon(vec![glass + vec2(-8.0, -14.0), glass + vec2(8.0, -14.0), glass + vec2(4.0, 6.0), glass + vec2(-4.0, 6.0)], theme::ACCENT_HOVER.gamma_multiply(0.7), egui::Stroke::NONE));
            p.line_segment([glass + vec2(2.0, -14.0), glass + vec2(8.0, -26.0)], egui::Stroke::new(2.0, theme::ERROR));
        }
        State::Rain => {
            // an umbrella over its head; rain falls around it
            let c = pos2(hx, top - 14.0);
            let pts: Vec<Pos2> = (0..=14)
                .map(|i| {
                    let th = std::f32::consts::PI * i as f32 / 14.0;
                    pos2(c.x + th.cos() * 52.0, c.y + 8.0 - th.sin() * 30.0)
                })
                .collect();
            let mut poly = pts.clone();
            poly.push(pos2(c.x - 52.0, c.y + 8.0));
            p.add(egui::Shape::convex_polygon(poly, Color32::from_rgb(0xC8, 0x3D, 0x56), egui::Stroke::NONE));
            for k in 0..3 {
                p.line_segment([pos2(c.x, c.y - 22.0), pos2(c.x - 52.0 + 52.0 * k as f32, c.y + 8.0)], egui::Stroke::new(1.5, Color32::from_black_alpha(70)));
            }
            p.line_segment([pos2(c.x, c.y + 8.0), pos2(hand.x, hand.y)], egui::Stroke::new(2.4, WOOD_D));
        }
        State::Sneeze => {
            // a wide mouth; "ah..." three times, then "CHOO!"
            let k = t / total.max(0.1);
            if k < 0.42 {
                block(p, origin, 6.5, 6.4, 3.0, 1.4, EYE);
                bubble(p, pos2(hx + 50.0, top - 6.0), "ah...", theme::TEXT_DIM, 1.0);
            } else if k < 0.6 {
                block(p, origin, 6.0, 6.2, 4.0, 2.0, EYE);
                bubble(p, pos2(hx + 54.0, top - 6.0), "CHOO!", theme::WARN, 1.0);
            }
        }
        State::Karate => {
            // a plank is chopped in two
            let c = pos2(hx + d * 74.0, base_y - 30.0);
            let chop = 1.1;
            if t < chop {
                p.rect_filled(Rect::from_center_size(c, vec2(54.0, 9.0)), 2.0, WOOD);
                p.rect_filled(Rect::from_min_size(c + vec2(-27.0, -4.5), vec2(54.0, 3.0)), 1.0, Color32::from_rgb(0xC8, 0x9A, 0x62));
            } else {
                let s = (t - chop).min(0.9);
                for side in [-1.0_f32, 1.0] {
                    let drop = s * s * 70.0;
                    let rot = side * s * 1.4;
                    let (sn, cs) = rot.sin_cos();
                    let mid = c + vec2(side * (13.0 + s * 18.0), drop);
                    let a = vec2(cs, sn) * 13.0;
                    p.line_segment([mid - a, mid + a], egui::Stroke::new(9.0, WOOD.gamma_multiply((1.0 - s).clamp(0.2, 1.0))));
                }
                if t < chop + 0.9 {
                    bubble(p, pos2(hx, top - 12.0), "HIYA!", theme::WARN, 1.0);
                }
            }
        }
        State::Kite => {
            // a kite on a long string, swaying in a breeze
            let kite = pos2(hx + d * 90.0 + (t * 0.9).sin() * 22.0, base_y - 160.0 + (t * 0.7).cos() * 10.0);
            let mid = pos2((hand.x + kite.x) / 2.0 + 10.0, (hand.y + kite.y) / 2.0 + 24.0);
            let pts: Vec<Pos2> = (0..=14)
                .map(|i| {
                    let k = i as f32 / 14.0;
                    let u = 1.0 - k;
                    pos2(u * u * hand.x + 2.0 * u * k * mid.x + k * k * kite.x, u * u * hand.y + 2.0 * u * k * mid.y + k * k * kite.y)
                })
                .collect();
            p.add(egui::Shape::line(pts, egui::Stroke::new(1.0, SILVER)));
            p.add(egui::Shape::convex_polygon(vec![kite + vec2(0.0, -22.0), kite + vec2(16.0, 0.0), kite + vec2(0.0, 26.0), kite + vec2(-16.0, 0.0)], PINK, egui::Stroke::NONE));
            p.add(egui::Shape::convex_polygon(vec![kite + vec2(0.0, -22.0), kite + vec2(16.0, 0.0), kite + vec2(0.0, 2.0)], theme::ACCENT_HOVER, egui::Stroke::NONE));
            for k in 1..=4 {
                let tail = kite + vec2((t * 4.0 + k as f32).sin() * 5.0, 26.0 + k as f32 * 9.0);
                p.rect_filled(Rect::from_center_size(tail, vec2(8.0, 5.0)), 1.0, if k % 2 == 0 { BULB } else { theme::OK });
            }
        }
        State::Paint => {
            // an easel with a picture that grows stroke by stroke
            let e = pos2(hx + d * 96.0, base_y);
            p.line_segment([e + vec2(-22.0, 0.0), e + vec2(-6.0, -64.0)], egui::Stroke::new(3.0, WOOD_D));
            p.line_segment([e + vec2(22.0, 0.0), e + vec2(6.0, -64.0)], egui::Stroke::new(3.0, WOOD_D));
            let canvas = Rect::from_center_size(e + vec2(0.0, -50.0), vec2(56.0, 46.0));
            p.rect_filled(canvas, 2.0, Color32::from_rgb(0xF4, 0xF2, 0xEA));
            let strokes = ((t / total.max(0.1)) * 9.0) as usize;
            let colors = [theme::ACCENT, theme::OK, FLAME, PINK, BULB, theme::ACCENT_HOVER, theme::ERROR, theme::OK, FLAME];
            for (i, c) in colors.iter().enumerate().take(strokes.min(9)) {
                let col = (i % 3) as f32;
                let row = (i / 3) as f32;
                p.rect_filled(Rect::from_min_size(canvas.min + vec2(5.0 + col * 17.0, 5.0 + row * 13.0), vec2(14.0, 8.0)), 3.0, *c);
            }
            // the brush hand moves over the canvas
            let br = canvas.center() + vec2((t * 3.0).sin() * 18.0, (t * 2.3).cos() * 12.0);
            p.line_segment([hand, br], egui::Stroke::new(2.2, WOOD_D));
        }
        State::Balloon => {
            // a balloon on a string; at the end it is let go
            let release = total - 1.4;
            let (base, alpha) = if t < release { (hand + vec2(d * 6.0, -92.0 + (t * 1.7).sin() * 4.0), 1.0) } else {
                let s = ((t - release) / 1.4).clamp(0.0, 1.0);
                (hand + vec2(d * (6.0 + s * 30.0), -92.0 - s * 140.0), 1.0 - s)
            };
            let from = if t < release { hand } else { base + vec2(0.0, 40.0) };
            p.line_segment([from, base + vec2(0.0, 16.0)], egui::Stroke::new(1.0, SILVER.gamma_multiply(alpha)));
            p.circle_filled(base, 17.0, PINK.gamma_multiply(alpha));
            p.circle_filled(base + vec2(-5.0, -6.0), 4.0, Color32::WHITE.gamma_multiply(0.45 * alpha));
            p.add(egui::Shape::convex_polygon(vec![base + vec2(-3.0, 16.0), base + vec2(3.0, 16.0), base + vec2(0.0, 21.0)], PINK.gamma_multiply(alpha), egui::Stroke::NONE));
        }
        State::Bubbles => {
            // the wand: a small ring in its hand
            p.circle_stroke(hand + vec2(d * 8.0, -8.0), 7.0, egui::Stroke::new(2.0, SILVER));
            p.line_segment([hand, hand + vec2(d * 8.0, -2.0)], egui::Stroke::new(2.0, WOOD_D));
        }
        State::Plane => {
            // the remote in its hands, and the plane over the whole page
            let rc = Rect::from_center_size(pos2(hx, origin.y + 6.0 * PX), vec2(34.0, 16.0));
            p.rect_filled(rc, 4.0, Color32::from_rgb(0x2A, 0x2E, 0x46));
            p.rect_stroke(rc, 4.0, egui::Stroke::new(1.5, SILVER_D), egui::StrokeKind::Inside);
            p.circle_filled(rc.center() + vec2(-9.0, 0.0), 4.0, SILVER);
            p.circle_filled(rc.center() + vec2(9.0, 0.0), 4.0, SILVER);
            p.line_segment([rc.right_top() - vec2(6.0, 0.0), rc.right_top() + vec2(0.0, -20.0)], egui::Stroke::new(2.0, SILVER_D));
            let (pos, h) = plane_at(m, t, total, d);
            // the trail is the path a moment ago, fading
            for k in 1..=22 {
                let (tp, _) = plane_at(m, (t - k as f32 * 0.045).max(0.0), total, d);
                let a = 1.0 - k as f32 / 22.0;
                p.circle_filled(tp, 2.6 * a + 0.6, Color32::WHITE.gamma_multiply(a * 0.5));
            }
            let n = vec2(-h.y, h.x);
            let at = |fwd: f32, side: f32| pos + h * fwd + n * side;
            let wing = Color32::from_rgb(0xF2, 0xF4, 0xFA);
            for side in [-1.0_f32, 1.0] {
                p.add(egui::Shape::convex_polygon(vec![at(5.0, 0.0), at(-7.0, 24.0 * side), at(-15.0, 24.0 * side), at(-5.0, 0.0)], wing, egui::Stroke::NONE));
            }
            p.add(egui::Shape::convex_polygon(vec![at(22.0, 0.0), at(9.0, 5.5), at(-20.0, 3.5), at(-20.0, -3.5), at(9.0, -5.5)], theme::ACCENT_HOVER, egui::Stroke::NONE));
            p.add(egui::Shape::convex_polygon(vec![at(-16.0, 0.0), at(-25.0, 9.0), at(-25.0, -9.0)], theme::ERROR, egui::Stroke::NONE));
            let a = t * 50.0;
            p.line_segment([at(23.0, -10.0 * a.sin()), at(23.0, 10.0 * a.sin())], egui::Stroke::new(2.2, SILVER));
            p.circle_filled(at(6.0, 0.0), 2.2, BULB);
        }
        State::Pushups => {
            let n = (t * 0.7) as i32 + 1;
            bubble(p, pos2(hx, top - 24.0), &n.to_string(), theme::OK, 1.0);
        }
        State::Chute => {
            // a parachute: it opens in a third of a second, and sways
            let open = cubic_out((t / 0.3).clamp(0.0, 1.0));
            let sway = (t * 1.7).sin() * 6.0;
            let c = pos2(hx + sway, top - 56.0 * open - 6.0);
            let (rx, ry) = (66.0 * open.max(0.15), 40.0 * open.max(0.15));
            let white = Color32::from_rgb(0xF6, 0xF8, 0xFC);
            let colors = [PINK, white, theme::ACCENT_HOVER, white, PINK];
            let n = colors.len();
            let arc = |a: f32| c + vec2(a.cos() * rx, -a.sin() * ry);
            for (i, col) in colors.iter().enumerate() {
                let a0 = std::f32::consts::PI * i as f32 / n as f32;
                let a1 = std::f32::consts::PI * (i + 1) as f32 / n as f32;
                let mut pts = vec![c];
                for k in 0..=4 {
                    pts.push(arc(a0 + (a1 - a0) * k as f32 / 4.0));
                }
                p.add(egui::Shape::convex_polygon(pts, *col, egui::Stroke::NONE));
            }
            let rim: Vec<Pos2> = (0..=20).map(|k| arc(std::f32::consts::PI * k as f32 / 20.0)).collect();
            p.add(egui::Shape::line(rim, egui::Stroke::new(1.6, EYE)));
            p.line_segment([c + vec2(-rx, 0.0), c + vec2(rx, 0.0)], egui::Stroke::new(1.6, EYE));
            for f in [-1.0_f32, -0.5, 0.5, 1.0] {
                p.line_segment([c + vec2(rx * f, 0.0), pos2(hx + f.signum() * 12.0, top + 14.0)], egui::Stroke::new(1.2, SILVER));
            }
        }
        State::Fall => {
            // speed lines over its head, and the scream
            for k in 0..3 {
                let x = hx + (k as f32 - 1.0) * 22.0;
                let len = 18.0 + ((t * 9.0 + k as f32 * 2.0).sin() * 0.5 + 0.5) * 22.0;
                p.line_segment([pos2(x, top - 10.0 - len), pos2(x, top - 10.0)], egui::Stroke::new(2.0, theme::TEXT_DIM.gamma_multiply(0.7)));
            }
            bubble(p, pos2(hx + 62.0, top - 6.0), "aaaah!", theme::WARN, 1.0);
        }
        State::Scared => {
            let words = ["eek!", "so high!", "help!"];
            bubble(p, pos2(hx + 52.0, top - 8.0), words[((t * 1.3) as usize) % words.len()], theme::WARN, 1.0);
        }
        State::Angry => {
            // the pop-up vein, and what it says
            let pulse = 1.0 + 0.18 * (t * 14.0).sin();
            let c = pos2(hx + 40.0, top + 8.0);
            let s = egui::Stroke::new(2.4, theme::ERROR);
            for d in [-4.0_f32, 4.0] {
                p.line_segment([c + vec2(-8.0, d) * pulse, c + vec2(8.0, d) * pulse], s);
                p.line_segment([c + vec2(d, -8.0) * pulse, c + vec2(d, 8.0) * pulse], s);
            }
            if t > 0.15 {
                bubble(p, pos2(hx - 56.0, top - 14.0), "#@%!", theme::ERROR, 1.0);
            }
        }
        State::Carried => {
            if m.carry_v.length() > 380.0 {
                bubble(p, pos2(hx + 56.0, top + 6.0), "weee!", theme::OK, 1.0);
            }
        }
        State::Yawn => bubble(p, pos2(hx + 58.0, top - 4.0), "yaaawn", theme::TEXT_DIM, 1.0),
        State::Dizzy if m.hurt && t < 1.4 => bubble(p, pos2(hx + 52.0, top - 8.0), "ouch", theme::WARN, 1.0),
        State::Repair => {
            // a toolbox beside it; the wrench swings at the break and sparks fly where it hits
            let phase = t % 4.5;
            let working = phase < 3.0;
            let side = -d;
            let bx = hx + side * 46.0;
            let by = base_y - 7.0;
            p.rect_filled(Rect::from_center_size(pos2(bx, by), vec2(30.0, 14.0)), 3.0, Color32::from_rgb(0xC0, 0x3B, 0x3B));
            p.rect_filled(Rect::from_center_size(pos2(bx, by - 2.0), vec2(30.0, 3.0)), 1.0, Color32::from_rgb(0x8E, 0x2A, 0x2A));
            p.line_segment([pos2(bx - 7.0, by - 7.0), pos2(bx - 5.0, by - 12.0)], egui::Stroke::new(2.0, SILVER_D));
            p.line_segment([pos2(bx + 5.0, by - 12.0), pos2(bx + 7.0, by - 7.0)], egui::Stroke::new(2.0, SILVER_D));
            p.line_segment([pos2(bx - 5.0, by - 12.0), pos2(bx + 5.0, by - 12.0)], egui::Stroke::new(2.0, SILVER_D));
            let f = (phase * 5.0).fract();
            let toward = (m.aim - hand).normalized();
            let toward = if toward.is_finite() { toward } else { vec2(d, 0.0) };
            let swing = if working { (f * std::f32::consts::TAU).sin() * 0.45 } else { 0.0 };
            let (sn, cs) = swing.sin_cos();
            let u = vec2(toward.x * cs - toward.y * sn, toward.x * sn + toward.y * cs);
            let len = (m.aim - hand).length().clamp(26.0, 52.0);
            let end = hand + u * len;
            p.line_segment([hand, end], egui::Stroke::new(4.5, SILVER));
            p.circle_stroke(end, 6.0, egui::Stroke::new(3.2, SILVER));
            p.circle_filled(end, 2.0, SILVER_D);
            if working && f < 0.4 {
                let k = f / 0.4;
                for j in 0..6 {
                    let ang = j as f32 * std::f32::consts::TAU / 6.0 + 0.3;
                    let (s2, c2) = ang.sin_cos();
                    let r0 = 5.0 + k * 20.0;
                    p.line_segment([m.aim + vec2(c2, s2) * r0, m.aim + vec2(c2, s2) * (r0 + 5.0)], egui::Stroke::new(2.0, BULB.gamma_multiply(1.0 - k)));
                }
            }
            if !working {
                bubble(p, pos2(hx, top - 12.0), "hmm...", theme::TEXT_DIM, 1.0);
            }
        }
        _ => {}
    }
}

/// The place where a connection broke: Shelly drops in, stands on the line and
/// works on the break with a wrench. It never claims to have mended it: the
/// break stays what it is. `feet` is where it stands, `aim` the break, `t` the
/// seconds since it arrived.
pub fn draw_repair(p: &egui::Painter, feet: Pos2, aim: Pos2, t: f32) {
    if t < 0.0 {
        return;
    }
    let drop = 90.0 * (1.0 - cubic_out((t / 0.4).clamp(0.0, 1.0)));
    let mut m = Mascot::default();
    m.state = State::Repair;
    m.until = 1.0e9;
    m.x = feet.x;
    m.base_y = feet.y;
    m.aim = aim;
    m.face = if aim.x >= feet.x { 1.0 } else { -1.0 };
    draw(p, &m, feet.y - drop, t as f64, None, Some(aim));
    // a puff of dust where it lands
    if (0.35..0.95).contains(&t) {
        let k = (t - 0.35) / 0.6;
        for side in [-1.0_f32, 1.0] {
            p.circle_filled(pos2(feet.x + side * (22.0 + k * 22.0), feet.y - 2.0), 3.5 * (1.0 - k) + 0.5, theme::TEXT_DIM.gamma_multiply(0.6 * (1.0 - k)));
        }
    }
}

/// 1 = a Santa hat (December 20-26), 2 = a party hat (New Year's Eve and Day), 0 = none.
fn season_hat() -> u8 {
    static HAT: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *HAT.get_or_init(|| {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let (_, month, day) = civil_from_days(secs.div_euclid(86_400));
        match (month, day) {
            (12, 20..=26) => 1,
            (12, 31) | (1, 1) => 2,
            _ => 0,
        }
    })
}

/// Year, month and day of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The seasonal hat on top of the shell.
fn paint_hat(p: &egui::Painter, origin: Pos2, hat: u8, sit_rows: f32) {
    let at = |gx: f32, gy: f32| pos2(origin.x + gx * PX, origin.y + (gy + sit_rows) * PX);
    let white = Color32::from_rgb(0xF6, 0xF8, 0xFC);
    match hat {
        1 => {
            let red = Color32::from_rgb(0xD9, 0x3A, 0x3A);
            p.add(egui::Shape::convex_polygon(vec![at(5.0, 0.1), at(11.0, 0.1), at(12.6, -2.0), at(7.0, -3.2)], red, egui::Stroke::NONE));
            p.rect_filled(Rect::from_min_max(at(4.6, -0.5), at(11.4, 0.5)), 2.0, white);
            p.circle_filled(at(12.9, -1.7), 0.9 * PX, white);
        }
        2 => {
            p.add(egui::Shape::convex_polygon(vec![at(5.6, 0.1), at(10.4, 0.1), at(8.0, -3.6)], PINK, egui::Stroke::NONE));
            p.line_segment([at(6.4, -1.0), at(9.6, -1.0)], egui::Stroke::new(2.0, BULB));
            p.line_segment([at(7.2, -2.3), at(8.8, -2.3)], egui::Stroke::new(2.0, BULB));
            p.circle_filled(at(8.0, -3.7), 0.7 * PX, BULB);
        }
        _ => {}
    }
}

/// Where the RC plane is at time `t`, and which way it points. It sweeps over
/// the whole page in loops and at the end glides down to land beside Shelly.
fn plane_at(m: &Mascot, t: f32, total: f32, d: f32) -> (Pos2, Vec2) {
    let view = if m.view == Rect::NOTHING { Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0)) } else { m.view };
    let fly_end = (total - 2.2).max(1.0);
    let path = |t: f32| {
        let cx = view.center().x;
        let w = view.width() * 0.40;
        let ymid = view.top() + view.height() * 0.38;
        let h = view.height() * 0.24;
        pos2(cx + w * (t * 0.55).sin() + 44.0 * (t * 3.1).cos(), ymid + h * (t * 1.15).sin() + 44.0 * (t * 3.1).sin())
    };
    let land = pos2(m.x + d * 170.0, m.base_y - 9.0);
    let pos_at = |t: f32| {
        if t <= fly_end {
            path(t)
        } else {
            let s = cubic_out(((t - fly_end) / 2.2).clamp(0.0, 1.0));
            let p0 = path(fly_end);
            pos2(p0.x + (land.x - p0.x) * s, p0.y + (land.y - p0.y) * s)
        }
    };
    let p = pos_at(t);
    let q = pos_at(t + 0.03);
    let h = (q - p).normalized();
    (p, if h.is_finite() && h.length() > 0.1 { h } else { vec2(1.0, 0.0) })
}

/// A four-pointed sparkle.
fn sparkle(p: &egui::Painter, c: Pos2, r: f32, color: Color32) {
    let s = egui::Stroke::new(1.8, color);
    p.line_segment([c + vec2(-r, 0.0), c + vec2(r, 0.0)], s);
    p.line_segment([c + vec2(0.0, -r), c + vec2(0.0, r)], s);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of cards like the page shows: three columns, three rows.
    fn cards() -> Vec<CardSlot> {
        let mut v = Vec::new();
        for row in 0..3 {
            for col in 0..3 {
                v.push(CardSlot { id: format!("h{}", row * 3 + col), rect: Rect::from_min_size(pos2(60.0 + col as f32 * 280.0, 40.0 + row as f32 * 76.0), vec2(260.0, 60.0)) });
            }
        }
        v
    }

    fn all_states() -> Vec<State> {
        use State::*;
        vec![
            Idle, Walk, Type, Sleep, Idea, Flex, Wave, Hop, Dizzy, Inspect, Shoot, Pull, Coffee, Cable, Jetpack, Music, Read, Juggle, Dance, Fish, Skate, Scope, Sun, Rain, Sneeze, Karate, Kite, Paint, Balloon, Bubbles, Pushups, Note, Plane, Angry, Carried, Fall, Scared, Chute, JetDown, Pet, Yawn, Repair,
        ]
    }

    /// What only the person's doing brings about (it never picks these by itself).
    fn user_driven(s: State) -> bool {
        matches!(s, State::Angry | State::Carried | State::Fall | State::Scared | State::Chute | State::JetDown | State::Pet | State::Yawn | State::Repair)
    }

    /// A little one standing on the ground of a page with the cards above it.
    fn grounded() -> Mascot {
        let mut m = Mascot::default();
        m.base_y = 480.0;
        m.view = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0));
        m.set_cards_direct(cards());
        m.update(10.0, 0.0, 80.0, 900.0);
        m
    }

    #[test]
    fn it_knows_more_than_twenty_things() {
        let named: Vec<&str> = ["type", "sleep", "idea", "flex", "wave", "ping", "shoot", "pull", "coffee", "cable", "jetpack", "music", "read", "juggle", "dance", "fish", "skate", "scope", "sun", "rain", "sneeze", "karate", "kite", "paint", "balloon", "bubbles", "pushups", "note", "plane"].to_vec();
        for n in &named {
            assert!(state_from_name(n).is_some(), "{n} has a name for the checks");
        }
        assert!(named.len() >= 20);
    }

    #[test]
    fn the_sprite_is_a_clean_grid() {
        for row in BODY {
            assert_eq!(row.chars().count(), 16, "every row is 16 columns: {row}");
            assert!(row.chars().all(|c| ".bBlod".contains(c)), "only known colours: {row}");
        }
    }

    /// Ten minutes of life: it stays inside its strip, it does different
    /// things (the cards among them), arrows do not stay forever, and nothing
    /// piles up.
    #[test]
    fn it_stays_inside_and_does_things() {
        let mut m = Mascot::default();
        m.base_y = 480.0;
        m.set_cards_direct(cards());
        let (min_x, max_x) = (80.0_f32, 900.0_f32);
        let mut seen = std::collections::HashSet::new();
        let mut lit = std::collections::HashSet::new();
        let mut now = 100.0_f64;
        let mut longest_stuck = 0.0_f64;
        let mut stuck_since: Option<f64> = None;
        let mut idle_frames = 0usize;
        let frames = (1800.0 / 0.033) as usize;
        for _ in 0..frames {
            // somebody is there the whole time
            m.last_input = now;
            m.update(now, 0.033, min_x, max_x);
            assert!(m.x >= min_x - 0.01 && m.x <= max_x + 0.01, "inside: {}", m.x);
            assert!(m.bits.len() < 200, "bits do not pile up: {}", m.bits.len());
            seen.insert(m.state());
            if m.state() == State::Idle {
                idle_frames += 1;
            }
            if let Some(id) = m.highlighted() {
                lit.insert(id.to_string());
            }
            match (m.stuck.is_some(), stuck_since) {
                (true, None) => stuck_since = Some(now),
                (false, Some(s)) => {
                    longest_stuck = longest_stuck.max(now - s);
                    stuck_since = None;
                }
                _ => {}
            }
            now += 0.033;
        }
        // everything it can do on its own came up in half an hour (the two reactions
        // to being clicked, a hop and dizziness, do not)
        for s in all_states() {
            if matches!(s, State::Hop | State::Dizzy | State::Idle) || user_driven(s) {
                continue;
            }
            assert!(seen.contains(&s), "{s:?} came up in half an hour");
        }
        assert!(seen.len() >= 30, "variety: {} different states", seen.len());
        assert!((idle_frames as f64) < frames as f64 * 0.12, "there is nearly always something going on (idle {:.1} %)", 100.0 * idle_frames as f64 / frames as f64);
        assert!(lit.len() >= 3, "it worked on several cards: {lit:?}");
        assert!(longest_stuck > 0.0 && longest_stuck < 90.0, "an arrow was shot and taken out again (longest {longest_stuck:.1} s)");
    }

    #[test]
    fn it_works_on_the_card_above_it() {
        let mut m = Mascot::default();
        m.set_cards_direct(cards());
        m.update(10.0, 0.0, 80.0, 900.0);
        let c = cards()[4].clone();
        m.go_to(c.id.clone(), 1, c.rect.center().x, 10.0, 80.0, 900.0);
        let mut now = 10.0;
        for _ in 0..800 {
            now += 0.033;
            m.update(now, 0.033, 80.0, 900.0);
            if m.state() == State::Inspect {
                break;
            }
        }
        assert_eq!(m.state(), State::Inspect, "it arrived and set to work");
        assert_eq!(m.highlighted(), Some(c.id.as_str()));
        assert!((m.x - c.rect.center().x.clamp(80.0, 900.0)).abs() < 3.0, "under the card");
        // when the card goes out of view, the work is called off
        let mut view = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0));
        m.building = cards().into_iter().filter(|s| s.id != c.id).collect();
        m.set_cards(view);
        assert_eq!(m.highlighted(), None);
        view.max.y = 10.0;
        m.building = cards();
        m.set_cards(view);
        assert!(m.cards.is_empty(), "nothing fully in view");
    }

    /// It shoots from the side, the arrow stays in the card, and later it
    /// comes back, calls the arrow out and catches it.
    #[test]
    fn it_shoots_and_fetches_the_arrow() {
        let mut m = Mascot::default();
        m.set_cards_direct(cards());
        m.update(10.0, 0.0, 80.0, 900.0);
        let c = cards()[1].clone();
        m.aim_frac = vec2(0.5, 0.5);
        m.go_to(c.id.clone(), 4, c.rect.center().x - 160.0, 10.0, 80.0, 900.0);
        let mut now = 10.0;
        let mut shot = false;
        let mut fetched = false;
        let mut flew_back = false;
        let mut pulled = false;
        for _ in 0..(160.0 / 0.033) as usize {
            now += 0.033;
            m.update(now, 0.033, 80.0, 900.0);
            shot |= m.stuck.as_ref().is_some_and(|s| s.id == c.id);
            if shot && m.state() == State::Pull {
                fetched = true;
            }
            flew_back |= m.returning.is_some();
            if fetched && m.stuck.is_none() {
                pulled = true;
                break;
            }
        }
        assert!(shot, "the arrow stuck in the card it shot at");
        assert!(fetched, "it came back to call it out");
        assert!(pulled && flew_back, "the arrow is out again and flew back");
    }

    /// A click makes it angry and it hits itself; five quick ones make it dizzy
    /// (confetti when it recovers), and then it takes no clicks for a while.
    #[test]
    fn a_click_makes_it_angry_and_five_make_it_dizzy() {
        let mut m = Mascot::default();
        m.update(10.0, 0.0, 60.0, 700.0);
        m.poke(10.0);
        assert_eq!(m.state(), State::Angry);
        let mut now = 10.0;
        let mut stars = false;
        for _ in 0..40 {
            now += 0.033;
            m.update(now, 0.033, 60.0, 700.0);
            stars |= m.bits.iter().any(|b| b.glyph == Some("*"));
        }
        assert!(stars, "it hits itself and stars fly");
        assert_eq!(m.state(), State::Angry, "and is still angry");
        for i in 1..4 {
            m.poke(now + i as f64 * 0.3);
        }
        assert_ne!(m.state(), State::Dizzy, "four are not enough");
        let t0 = now + 1.3;
        m.poke(t0);
        assert_eq!(m.state(), State::Dizzy);
        // when it recovers, confetti flies
        let mut confetti = false;
        now = t0;
        for _ in 0..120 {
            now += 0.033;
            m.update(now, 0.033, 60.0, 700.0);
            confetti |= m.bits.iter().any(|b| b.glyph.is_none());
        }
        assert!(m.state() != State::Dizzy);
        assert!(confetti, "confetti was thrown");
        // it had enough: clicks do nothing for a while, and then it is angry again
        m.poke(t0 + 3.5);
        assert_ne!(m.state(), State::Angry);
        m.poke(t0 + 7.0);
        assert_eq!(m.state(), State::Angry);
        // the next angry act is a different one
        assert_eq!(m.angry_n, 2);
    }

    /// It is carried to a host card and put on it: it is afraid of the height,
    /// goes with the card, and then comes down by jetpack or parachute.
    #[test]
    fn put_on_a_high_card_it_is_afraid_and_comes_down() {
        let mut m = grounded();
        let card = cards()[4].clone();
        m.pick_up(10.0);
        assert_eq!(m.state(), State::Carried);
        let (from, to) = (pos2(300.0, 420.0), card.rect.center());
        let mut now = 10.0;
        for i in 1..=90 {
            now += 0.016;
            let k = i as f32 / 90.0;
            m.carry(from + (to - from) * k, 0.016, 80.0, 900.0);
            m.update(now, 0.016, 80.0, 900.0);
            assert_eq!(m.state(), State::Carried);
        }
        assert!(m.alt > 200.0, "held high: {}", m.alt);
        m.put_down(to, now);
        assert_eq!(m.state(), State::Scared, "afraid of the height");
        assert_eq!(m.on_card.as_deref(), Some(card.id.as_str()));
        assert!((m.alt - (480.0 - (card.rect.top() + 4.0))).abs() < 1.0, "it stands on the card: {}", m.alt);
        // it goes with the card when the page moves
        let moved: Vec<CardSlot> = cards().into_iter().map(|c| CardSlot { rect: c.rect.translate(vec2(0.0, 30.0)), ..c }).collect();
        m.set_cards_direct(moved);
        now += 0.016;
        m.update(now, 0.016, 80.0, 900.0);
        assert!((m.alt - (480.0 - (card.rect.top() + 34.0))).abs() < 1.0, "it went with the card: {}", m.alt);
        m.set_cards_direct(cards());
        let mut seen = std::collections::HashSet::new();
        for _ in 0..(25.0 / 0.016) as usize {
            now += 0.016;
            m.update(now, 0.016, 80.0, 900.0);
            seen.insert(m.state());
            assert!(m.alt >= 0.0 && m.x >= 80.0 - 0.01 && m.x <= 900.0 + 0.01, "inside: alt {} x {}", m.alt, m.x);
            assert!(m.bits.len() < 300);
        }
        assert!(seen.contains(&State::Scared));
        assert!(seen.iter().any(|s| matches!(s, State::JetDown | State::Chute | State::Fall)), "it came down: {seen:?}");
        assert_eq!(m.alt, 0.0, "back on the ground");
        assert!(m.on_card.is_none());
        assert!(!matches!(m.state(), State::Scared | State::Fall | State::Chute | State::JetDown | State::Carried), "and doing something else now: {:?}", m.state());
    }

    /// Let go in the air, it falls: sometimes a parachute opens, sometimes it
    /// lands hard (and sees stars). Either way it ends on the ground.
    #[test]
    fn dropped_in_the_air_it_falls_and_opens_a_parachute_or_lands_hard() {
        let (mut chutes, mut hard) = (0, 0);
        for seed in 1..=24u64 {
            let mut m = grounded();
            m.rng = 0x9E37_79B9_7F4A_7C15 ^ (seed * 0x1234_5678_9ABC);
            m.pick_up(10.0);
            m.carry(pos2(30.0, 200.0), 0.016, 80.0, 900.0);
            assert!(m.alt > 200.0);
            m.put_down(pos2(30.0, 200.0), 10.0);
            assert_eq!(m.state(), State::Fall, "nothing under it");
            let (mut saw_chute, mut was_hurt) = (false, false);
            let mut now = 10.0;
            for _ in 0..(10.0 / 0.016) as usize {
                now += 0.016;
                m.update(now, 0.016, 80.0, 900.0);
                assert!(m.alt >= 0.0);
                saw_chute |= m.state() == State::Chute;
                was_hurt |= m.hurt;
            }
            assert_eq!(m.alt, 0.0);
            assert!(!matches!(m.state(), State::Fall | State::Chute));
            chutes += usize::from(saw_chute);
            hard += usize::from(was_hurt);
            assert!(saw_chute != was_hurt, "a parachute or a hard landing, not both and not neither (seed {seed})");
        }
        assert!(chutes > 0 && hard > 0, "both happen: {chutes} parachutes, {hard} hard landings");
    }

    /// A quick flick of the hand throws it sideways; it stays inside and lands.
    #[test]
    fn a_flick_throws_it() {
        let mut m = grounded();
        m.pick_up(10.0);
        let (mut x, mut now) = (300.0, 10.0);
        for _ in 0..8 {
            now += 0.016;
            x += 20.0;
            m.carry(pos2(x, 250.0), 0.016, 80.0, 900.0);
        }
        m.put_down(pos2(x, 250.0), now);
        assert_eq!(m.state(), State::Fall);
        assert!(m.vx > 300.0, "thrown to the right: {}", m.vx);
        for _ in 0..(10.0 / 0.016) as usize {
            now += 0.016;
            m.update(now, 0.016, 80.0, 900.0);
            assert!(m.x >= 80.0 - 0.01 && m.x <= 900.0 + 0.01, "inside: {}", m.x);
        }
        assert_eq!(m.alt, 0.0);
    }

    /// Put down on the ground it just lands.
    #[test]
    fn put_down_on_the_ground_it_lands() {
        let mut m = grounded();
        m.pick_up(10.0);
        m.carry(pos2(400.0, 460.0), 0.016, 80.0, 900.0);
        assert!(m.alt < 6.0);
        m.put_down(pos2(400.0, 460.0), 10.1);
        assert_eq!(m.state(), State::Hop);
        assert_eq!(m.alt, 0.0);
    }

    /// Nobody there for a few minutes: it sleeps for good; when they are back, it yawns.
    #[test]
    fn it_sleeps_when_nobody_is_there_and_yawns_when_they_are_back() {
        let mut m = grounded();
        let mut now = 10.0;
        for _ in 0..(180.0 / 0.1) as usize {
            now += 0.1;
            m.update(now, 0.1, 80.0, 900.0);
        }
        assert!(m.deep_sleep && m.state() == State::Sleep, "asleep: {:?}", m.state());
        m.saw_input(now);
        assert_eq!(m.state(), State::Yawn);
        assert!(!m.deep_sleep);
        for _ in 0..40 {
            now += 0.1;
            m.last_input = now;
            m.update(now, 0.1, 80.0, 900.0);
        }
        assert_ne!(m.state(), State::Yawn);
        assert!(!m.deep_sleep, "awake while somebody is there");
    }

    /// Calm: only quiet things (and a look at a card), with pauses in between.
    #[test]
    fn calm_mode_only_does_quiet_things() {
        let mut m = grounded();
        m.calm = true;
        let mut seen = std::collections::HashSet::new();
        let mut idle = 0usize;
        let (mut now, frames) = (10.0, (1800.0 / 0.05) as usize);
        for _ in 0..frames {
            now += 0.05;
            m.last_input = now;
            m.update(now, 0.05, 80.0, 900.0);
            seen.insert(m.state());
            idle += usize::from(m.state() == State::Idle);
        }
        for s in &seen {
            assert!(quiet(*s) || matches!(s, State::Idle | State::Inspect), "{s:?} is not quiet");
        }
        assert!(seen.len() >= 5, "still some variety: {seen:?}");
        assert!(idle as f64 > frames as f64 * 0.2, "long pauses: idle {:.0} %", 100.0 * idle as f64 / frames as f64);
    }

    #[test]
    fn the_konami_code_starts_a_party() {
        use egui::Key::*;
        let mut m = grounded();
        for k in [ArrowUp, ArrowUp, ArrowDown, ArrowDown, ArrowLeft, ArrowRight, ArrowLeft, ArrowRight, B] {
            m.konami_key(k, 10.0);
            assert_ne!(m.state(), State::Dance);
        }
        m.konami_key(A, 10.0);
        assert_eq!(m.state(), State::Dance);
        m.update(10.1, 0.1, 80.0, 900.0);
        assert!(m.bits.iter().any(|b| b.glyph.is_none()), "confetti");
        // a wrong key starts it over
        let mut m = grounded();
        m.konami_key(ArrowUp, 10.0);
        m.konami_key(A, 10.0);
        assert_eq!(m.konami, 0);
    }

    #[test]
    fn dates_are_read_right() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(20_811), (2026, 12, 24));
    }

    /// The repair scene (every moment of it, and nonsense times) and the hats draw without trouble.
    #[test]
    fn the_repair_scene_and_the_hats_draw() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
        let mut now = 1.0;
        for t in [-1.0_f32, 0.0, 0.2, 0.5, 1.0, 3.2, 4.0, 9.0, 40.0, 1.0e6] {
            now += 1.0;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))), time: Some(now), ..Default::default() };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let p = ui.painter().clone();
                    draw_repair(&p, pos2(200.0, 300.0), pos2(300.0, 270.0), t);
                    draw_repair(&p, pos2(500.0, 300.0), pos2(400.0, 270.0), t);
                    for hat in [1u8, 2] {
                        let mut m = Mascot::default();
                        m.hat = Some(hat);
                        draw(&p, &m, 300.0, 5.0, None, None);
                        m.state = State::Type;
                        draw(&p, &m, 300.0, 5.0, None, None);
                    }
                });
            }).textures_delta.clear();
        }
    }

    #[test]
    fn it_draws_in_every_state_without_trouble() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
        let strip = Rect::from_min_size(pos2(0.0, 400.0), vec2(900.0, 130.0));
        let view = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 530.0));
        let mut m = Mascot::default();
        let mut now = 5.0;
        for state in all_states() {
            for kind in 0..3u8 {
                for _ in 0..10 {
                    now += 0.12;
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))), time: Some(now), ..Default::default() };
                    ctx.run_ui(input, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            m.begin_frame();
                            for c in cards() {
                                m.note_card(&c.id, c.rect);
                            }
                            m.kind = kind;
                            m.forced = Some(state);
                            m.show(ui, strip, view);
                        });
                    }).textures_delta.clear();
                }
            }
        }
        // and with no cards at all
        let mut alone = Mascot::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))), time: Some(now + 1.0), ..Default::default() };
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| alone.show(ui, strip, view));
        }).textures_delta.clear();
    }
}
