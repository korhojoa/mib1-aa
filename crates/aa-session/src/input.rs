//! Head-unit input for the Android Auto input channel.
//!
//! The phone does its own gesture recognition: the head unit reports what the
//! pointers did (down, moved, up, with every active pointer's position in each
//! report), which keys went down and up, and how far a rotary control turned.
//! This module holds
//!
//! * the event types the projection loop sends ([`InputEvent`]),
//! * [`TouchTracker`], which turns per-pointer changes from a touch controller
//!   into those reports (first pointer down, further pointers, moves, last
//!   pointer up),
//! * [`Gesture`], which synthesises timed event sequences for a tap, a long
//!   press, a swipe, a flick, a two-finger pinch, a key press and a rotary
//!   step, and
//! * the input queue ([`input_queue`], [`InputSender`], [`InputQueue`]): any
//!   thread pushes events in, and each push ends the projection loop's read
//!   wait so the event leaves at once, and
//! * [`ScriptedInput`], which plays a list of gestures into the queue at
//!   fixed times. It is the bench stand-in for a touchscreen and the reference
//!   for what a real one must produce.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Android key codes a head unit sends (the subset this receiver advertises).
pub mod key {
    /// Home.
    pub const HOME: u32 = 3;
    /// Back.
    pub const BACK: u32 = 4;
    /// Accept or place a call.
    pub const CALL: u32 = 5;
    /// End a call.
    pub const ENDCALL: u32 = 6;
    /// Direction pad up.
    pub const DPAD_UP: u32 = 19;
    /// Direction pad down.
    pub const DPAD_DOWN: u32 = 20;
    /// Direction pad left.
    pub const DPAD_LEFT: u32 = 21;
    /// Direction pad right.
    pub const DPAD_RIGHT: u32 = 22;
    /// Direction pad centre (select).
    pub const DPAD_CENTER: u32 = 23;
    /// Voice search (the assistant).
    pub const SEARCH: u32 = 84;
    /// Media play/pause toggle.
    pub const MEDIA_PLAY_PAUSE: u32 = 85;
    /// Next track.
    pub const MEDIA_NEXT: u32 = 87;
    /// Previous track.
    pub const MEDIA_PREVIOUS: u32 = 88;
    /// Media play.
    pub const MEDIA_PLAY: u32 = 126;
    /// Media pause.
    pub const MEDIA_PAUSE: u32 = 127;
    /// The rotary controller: the scan code of a rotary step, and the key code
    /// whose presence in the advertised list tells the phone a rotary exists.
    pub const ROTARY_CONTROLLER: u32 = 65536;
    /// Open the media app.
    pub const MEDIA: u32 = 65537;
    /// Open navigation.
    pub const NAVIGATION: u32 = 65538;
    /// Open the phone app.
    pub const TEL: u32 = 65540;
}

/// What a touch report says happened (the wire values of `TouchAction`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TouchAction {
    /// The first pointer went down.
    Down = 0,
    /// The last pointer went up.
    Up = 1,
    /// One or more pointers moved.
    Move = 2,
    /// A further pointer went down while others are down.
    PointerDown = 5,
    /// A pointer went up while others stay down.
    PointerUp = 6,
}

/// One touch pointer's position, in pixels of the advertised touchscreen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pointer {
    /// The pointer's number; it keeps it from down to up.
    pub id: u32,
    /// Horizontal position, 0 at the left edge.
    pub x: u32,
    /// Vertical position, 0 at the top edge.
    pub y: u32,
}

/// One event from the head unit's controls, in the coordinates and key codes
/// the service-discovery response advertised.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum InputEvent {
    /// Visibility of an independent display, without changing MAIN focus.
    DisplayFocus {
        /// Logical display ID from discovery.
        display_id: u32,
        /// True only while the owned surface is visible.
        projected: bool,
    },
    /// Input for a separately advertised display. The session resolves its
    /// matching bound input channel; it never falls back to MAIN.
    ForDisplay {
        /// Logical display ID from discovery.
        display_id: u32,
        /// One touch, key or rotary event. Nested routing is refused.
        event: Box<InputEvent>,
    },
    /// A touch report. `pointers` lists every pointer that is down, including
    /// one that is going up in this report; `action_index` is the position in
    /// `pointers` of the pointer the action is about.
    Touch {
        /// What happened.
        action: TouchAction,
        /// Index into `pointers` of the pointer that went down or up.
        action_index: u32,
        /// Every active pointer with its current position.
        pointers: Vec<Pointer>,
    },
    /// A key (see [`key`]) went down or up.
    Key {
        /// The Android key code.
        keycode: u32,
        /// True for down, false for up.
        pressed: bool,
    },
    /// The rotary control turned by `delta` steps (positive is clockwise).
    Rotary {
        /// Steps turned since the last report.
        delta: i32,
    },
    /// Not input for the phone's screen: the head unit wants the projection
    /// shown again after the phone gave video focus up (the user left
    /// Android Auto with its "Exit" entry and now selected it again on the
    /// unit). The session tells the phone it has video focus, unasked.
    ShowProjection,
    /// Not input for the phone's screen: the head unit takes its screen back
    /// while the phone stays connected (the user pressed one of the unit's
    /// own mode keys). The session tells the phone the head unit's own
    /// screen is shown, unasked; the phone keeps its session and its audio.
    HideProjection,
}

/// What an [`InputSender`] and its [`InputQueue`] share.
pub(crate) struct QueueShared {
    pending_focus: std::sync::Mutex<Vec<(u32, bool)>>,
    vehicle: std::sync::Mutex<(u64, crate::ev::VehicleSnapshot)>,
    // Ends the transport's read wait (a no-op for a transport that has none).
    wake: Box<dyn Fn() + Send + Sync>,
    // True while a projection loop is reading the queue.
    active: AtomicBool,
    // Set by the loop's ping timer: the next loop pass sends a ping.
    ping_due: AtomicBool,
}

impl QueueShared {
    /// Mark the keepalive ping as due and end the loop's read wait.
    pub(crate) fn request_ping(&self) {
        self.ping_due.store(true, Ordering::Release);
        (self.wake)();
    }

    /// Whether a ping was requested since the last call.
    pub(crate) fn take_ping_due(&self) -> bool {
        self.ping_due.swap(false, Ordering::AcqRel)
    }
}

/// The sending end of the input queue: what a touchscreen driver, a key
/// handler or a script holds. Any thread may send; clones share one queue.
#[derive(Clone)]
pub struct InputSender {
    tx: mpsc::Sender<(Instant, InputEvent)>,
    shared: Arc<QueueShared>,
}

impl InputSender {
    /// Wake projection for an external bounded source such as a microphone.
    /// A handshake or disconnected transport is never woken.
    pub fn wake_projection(&self) {
        if self.shared.active.load(Ordering::Acquire) {
            (self.shared.wake)();
        }
    }
    /// Coalesce a provider measurement, including while the phone is connecting.
    /// Only the session thread writes AA packets. Receipt time is local.
    pub fn vehicle(&self, update: crate::ev::VehicleUpdate) {
        let mut guard = self
            .shared
            .vehicle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.0 = guard.0.wrapping_add(1);
        guard.1.update(update, Instant::now());
        drop(guard);
        if self.shared.active.load(Ordering::Acquire) {
            (self.shared.wake)();
        }
    }
    /// Queue `event` for the phone and end the projection loop's read wait so
    /// it goes out now, not at the loop's next pass. While no projection loop
    /// is running the event is dropped: there is no session to send it to,
    /// and the wake must not reach a read that is not the loop's (the opening
    /// handshake treats a read that ends without data as a failure).
    pub fn send(&self, event: InputEvent) {
        // Visibility is current state, so retain its latest value through the
        // handshake. Touches and keys still never survive an inactive session.
        if !self.shared.active.load(Ordering::Acquire) {
            if let InputEvent::DisplayFocus {
                display_id,
                projected,
            } = event
            {
                let mut focus = self
                    .shared
                    .pending_focus
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                focus.retain(|(id, _)| *id != display_id);
                focus.push((display_id, projected));
            }
            return;
        }
        if self.shared.active.load(Ordering::Acquire)
            && self.tx.send((Instant::now(), event)).is_ok()
        {
            (self.shared.wake)();
        }
    }
}

/// The receiving end of the input queue, read by the projection loop.
pub struct InputQueue {
    rx: mpsc::Receiver<(Instant, InputEvent)>,
    shared: Arc<QueueShared>,
}

/// Marks the queue inactive again when the projection loop ends, however it
/// ends.
pub struct ActiveGuard<'a>(&'a QueueShared);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}

impl InputQueue {
    pub(crate) fn vehicle(&self) -> (u64, crate::ev::VehicleSnapshot) {
        self.shared
            .vehicle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    /// A queue nothing ever sends to, on a transport without a waker.
    #[must_use]
    pub fn none() -> InputQueue {
        input_queue(|| {}).1
    }

    /// The next queued event with the instant it was queued, if any. The
    /// projection loop calls this after every wake; it is public for code
    /// that drains a queue itself (tests of an input source).
    #[must_use]
    pub fn next(&self) -> Option<(Instant, InputEvent)> {
        let mut focus = self
            .shared
            .pending_focus
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !focus.is_empty() {
            let (display_id, projected) = focus.remove(0);
            return Some((
                Instant::now(),
                InputEvent::DisplayFocus {
                    display_id,
                    projected,
                },
            ));
        }
        drop(focus);
        self.rx.try_recv().ok()
    }

    /// Accept events from now until the returned guard is dropped (senders
    /// drop events while nothing accepts them). The projection loop holds
    /// the guard for as long as it runs.
    #[must_use]
    pub fn activate(&self) -> ActiveGuard<'_> {
        self.shared.active.store(true, Ordering::Release);
        ActiveGuard(&self.shared)
    }

    /// The shared part, for the loop's ping timer.
    pub(crate) fn shared(&self) -> Arc<QueueShared> {
        Arc::clone(&self.shared)
    }
}

/// Make an input queue. `wake` must end the transport's current read wait
/// from any thread (`aa_usb::UsbAoaStream::waker` on the unit); the projection
/// loop then blocks in that read until the phone sends something, an input
/// event is queued, or its ping timer fires, and never polls. For a transport
/// with no such function pass a no-op and give the transport a short read
/// timeout instead ([`crate::POLL_TICK`]).
pub fn input_queue(wake: impl Fn() + Send + Sync + 'static) -> (InputSender, InputQueue) {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(QueueShared {
        pending_focus: std::sync::Mutex::new(Vec::new()),
        vehicle: std::sync::Mutex::new((0, crate::ev::VehicleSnapshot::default())),
        wake: Box::new(wake),
        active: AtomicBool::new(false),
        ping_due: AtomicBool::new(false),
    });
    (
        InputSender {
            tx,
            shared: Arc::clone(&shared),
        },
        InputQueue { rx, shared },
    )
}

/// Turns per-pointer changes into touch reports.
///
/// A touch controller says "pointer 1 went down at x, y" or "pointer 0 moved";
/// the phone wants every report to carry all active pointers and the right
/// action for the first, a further, a non-last and the last pointer. Feed the
/// controller's changes in and send what comes out.
#[derive(Default)]
pub struct TouchTracker {
    // Active pointers in the order they went down.
    active: Vec<Pointer>,
}

impl TouchTracker {
    /// A tracker with no pointer down.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The pointers that are down right now.
    #[must_use]
    pub fn active(&self) -> &[Pointer] {
        &self.active
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.active.iter().position(|p| p.id == id)
    }

    fn report(&self, action: TouchAction, index: usize) -> InputEvent {
        InputEvent::Touch {
            action,
            action_index: u32::try_from(index).unwrap_or(0),
            pointers: self.active.clone(),
        }
    }

    /// Pointer `id` went down at `x`, `y`. A pointer that is already down is
    /// reported as a move to the new position instead.
    pub fn down(&mut self, id: u32, x: u32, y: u32) -> InputEvent {
        if let Some(index) = self.index_of(id) {
            self.active[index] = Pointer { id, x, y };
            return self.report(TouchAction::Move, index);
        }
        self.active.push(Pointer { id, x, y });
        let index = self.active.len() - 1;
        let action = if index == 0 {
            TouchAction::Down
        } else {
            TouchAction::PointerDown
        };
        self.report(action, index)
    }

    /// Pointer `id` moved to `x`, `y`. Returns `None` for a pointer that is
    /// not down, and for a move to the position it already has.
    pub fn moved(&mut self, id: u32, x: u32, y: u32) -> Option<InputEvent> {
        let index = self.index_of(id)?;
        let next = Pointer { id, x, y };
        if self.active[index] == next {
            return None;
        }
        self.active[index] = next;
        Some(self.report(TouchAction::Move, index))
    }

    /// Pointer `id` went up. The report still lists it (at its last position);
    /// it is removed afterwards. Returns `None` for a pointer that is not down.
    pub fn up(&mut self, id: u32) -> Option<InputEvent> {
        let index = self.index_of(id)?;
        let action = if self.active.len() == 1 {
            TouchAction::Up
        } else {
            TouchAction::PointerUp
        };
        let event = self.report(action, index);
        self.active.remove(index);
        Some(event)
    }
}

/// Time between the move reports of a synthesised gesture, in milliseconds
/// (about one report per frame of a 60 Hz panel).
pub const GESTURE_STEP_MS: u64 = 16;

/// How long a synthesised tap or key press stays down, in milliseconds.
pub const TAP_HOLD_MS: u64 = 80;

/// How long a synthesised flick takes from down to up, in milliseconds. Short
/// enough that the phone's scroller keeps moving after the pointer lifts.
pub const FLICK_MS: u64 = 90;

/// A point on the touchscreen.
pub type Point = (u32, u32);

/// A synthesised input gesture.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Gesture {
    /// Pointer down and up at one point, [`TAP_HOLD_MS`] apart.
    Tap(Point),
    /// Pointer down at a point, held for `hold_ms`, then up.
    LongPress {
        /// Where.
        at: Point,
        /// How long the pointer stays down.
        hold_ms: u64,
    },
    /// Pointer down at `from`, moved in a straight line to `to` over
    /// `duration_ms`, held still for one step so the phone sees no end
    /// velocity (a drag that stops), then up.
    Swipe {
        /// Start point.
        from: Point,
        /// End point.
        to: Point,
        /// Time from down to the end point.
        duration_ms: u64,
    },
    /// As a swipe but in [`FLICK_MS`] and released while moving, so the
    /// content keeps scrolling.
    Flick {
        /// Start point.
        from: Point,
        /// End point.
        to: Point,
    },
    /// Two pointers on a horizontal line through `center`, moving from
    /// `from_radius` to `to_radius` pixels away from it over `duration_ms`
    /// (growing radius zooms in).
    Pinch {
        /// The midpoint between the two pointers.
        center: Point,
        /// Start distance of each pointer from the centre.
        from_radius: u32,
        /// End distance of each pointer from the centre.
        to_radius: u32,
        /// Time from both down to the end radius.
        duration_ms: u64,
    },
    /// A key down and up, [`TAP_HOLD_MS`] apart.
    KeyPress(u32),
    /// One rotary report of `delta` steps.
    Rotary(i32),
    /// Ask the phone to project again ([`InputEvent::ShowProjection`]).
    ShowProjection,
    /// Take the screen back for the head unit ([`InputEvent::HideProjection`]).
    HideProjection,
}

/// An event with the time it is due, in milliseconds after the script start.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TimedEvent {
    /// When the event is due.
    pub at_ms: u64,
    /// The event.
    pub event: InputEvent,
}

/// The point `num/den` of the way from `from` to `to`.
fn lerp(from: u32, to: u32, num: u64, den: u64) -> u32 {
    let (from, to) = (i64::from(from), i64::from(to));
    let (num, den) = (
        i64::try_from(num).unwrap_or(i64::MAX),
        i64::try_from(den.max(1)).unwrap_or(i64::MAX),
    );
    u32::try_from(from + (to - from) * num / den).unwrap_or(0)
}

impl Gesture {
    /// The gesture as timed events, the first one at `start_ms`.
    #[must_use]
    pub fn events(&self, start_ms: u64) -> Vec<TimedEvent> {
        let mut out = Vec::new();
        let mut touch = TouchTracker::new();
        let mut push = |at_ms: u64, event: InputEvent| out.push(TimedEvent { at_ms, event });
        match *self {
            Gesture::Tap((x, y)) => {
                push(start_ms, touch.down(0, x, y));
                push(start_ms + TAP_HOLD_MS, touch.up(0).unwrap_or(up_fallback()));
            }
            Gesture::LongPress {
                at: (x, y),
                hold_ms,
            } => {
                push(start_ms, touch.down(0, x, y));
                push(start_ms + hold_ms, touch.up(0).unwrap_or(up_fallback()));
            }
            Gesture::Swipe {
                from,
                to,
                duration_ms,
            } => {
                let end = drag(&mut touch, &mut push, start_ms, from, to, duration_ms);
                push(end + GESTURE_STEP_MS, touch.up(0).unwrap_or(up_fallback()));
            }
            Gesture::Flick { from, to } => {
                let end = drag(&mut touch, &mut push, start_ms, from, to, FLICK_MS);
                push(end, touch.up(0).unwrap_or(up_fallback()));
            }
            Gesture::Pinch {
                center: (cx, cy),
                from_radius,
                to_radius,
                duration_ms,
            } => {
                let at = |radius: u32| (cx.saturating_sub(radius), cx.saturating_add(radius));
                let (left, right) = at(from_radius);
                push(start_ms, touch.down(0, left, cy));
                push(start_ms, touch.down(1, right, cy));
                let steps = (duration_ms / GESTURE_STEP_MS).max(1);
                for step in 1..=steps {
                    let (left, right) = at(lerp(from_radius, to_radius, step, steps));
                    let when = start_ms + step * GESTURE_STEP_MS;
                    if let Some(event) = touch.moved(0, left, cy) {
                        push(when, event);
                    }
                    if let Some(event) = touch.moved(1, right, cy) {
                        push(when, event);
                    }
                }
                let end = start_ms + (steps + 1) * GESTURE_STEP_MS;
                push(end, touch.up(1).unwrap_or(up_fallback()));
                push(end, touch.up(0).unwrap_or(up_fallback()));
            }
            Gesture::KeyPress(keycode) => {
                push(
                    start_ms,
                    InputEvent::Key {
                        keycode,
                        pressed: true,
                    },
                );
                push(
                    start_ms + TAP_HOLD_MS,
                    InputEvent::Key {
                        keycode,
                        pressed: false,
                    },
                );
            }
            Gesture::Rotary(delta) => push(start_ms, InputEvent::Rotary { delta }),
            Gesture::ShowProjection => push(start_ms, InputEvent::ShowProjection),
            Gesture::HideProjection => push(start_ms, InputEvent::HideProjection),
        }
        out
    }

    /// Parse one gesture from its text form:
    ///
    /// ```text
    /// tap:X,Y
    /// long:X,Y[:HOLD_MS]            (default 700)
    /// swipe:X1,Y1:X2,Y2[:MS]        (default 300)
    /// flick:X1,Y1:X2,Y2
    /// pinch:CX,CY:R1:R2[:MS]        (default 400)
    /// key:CODE
    /// rotary:DELTA
    /// show                          (ask the phone to project again)
    /// hide                          (take the screen back for the head unit)
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a message naming what could not be read.
    pub fn parse(text: &str) -> Result<Gesture, String> {
        let fields: Vec<&str> = text.trim().split(':').map(str::trim).collect();
        let bad = || format!("cannot read gesture {text:?}");
        let point = |s: &str| -> Result<Point, String> {
            let (x, y) = s.split_once(',').ok_or_else(bad)?;
            Ok((
                x.trim().parse().map_err(|_| bad())?,
                y.trim().parse().map_err(|_| bad())?,
            ))
        };
        let number = |s: &str| -> Result<u64, String> { s.parse().map_err(|_| bad()) };
        let optional = |index: usize, default: u64| -> Result<u64, String> {
            fields.get(index).map_or(Ok(default), |s| number(s))
        };
        let field = |index: usize| fields.get(index).copied().ok_or_else(bad);
        match field(0)? {
            "tap" => Ok(Gesture::Tap(point(field(1)?)?)),
            "long" => Ok(Gesture::LongPress {
                at: point(field(1)?)?,
                hold_ms: optional(2, 700)?,
            }),
            "swipe" => Ok(Gesture::Swipe {
                from: point(field(1)?)?,
                to: point(field(2)?)?,
                duration_ms: optional(3, 300)?,
            }),
            "flick" => Ok(Gesture::Flick {
                from: point(field(1)?)?,
                to: point(field(2)?)?,
            }),
            "pinch" => Ok(Gesture::Pinch {
                center: point(field(1)?)?,
                from_radius: field(2)?.parse().map_err(|_| bad())?,
                to_radius: field(3)?.parse().map_err(|_| bad())?,
                duration_ms: optional(4, 400)?,
            }),
            "key" => Ok(Gesture::KeyPress(field(1)?.parse().map_err(|_| bad())?)),
            "rotary" => Ok(Gesture::Rotary(field(1)?.parse().map_err(|_| bad())?)),
            "show" => Ok(Gesture::ShowProjection),
            "hide" => Ok(Gesture::HideProjection),
            _ => Err(bad()),
        }
    }
}

/// The report used if a tracker has lost a pointer a gesture put down, which
/// its own sequence never does: a plain "all up".
fn up_fallback() -> InputEvent {
    InputEvent::Touch {
        action: TouchAction::Up,
        action_index: 0,
        pointers: Vec::new(),
    }
}

/// Pointer 0 down at `from`, then moves along the line to `to` every
/// [`GESTURE_STEP_MS`], arriving after `duration_ms`. Returns the time of the
/// last move.
fn drag(
    touch: &mut TouchTracker,
    push: &mut impl FnMut(u64, InputEvent),
    start_ms: u64,
    from: Point,
    to: Point,
    duration_ms: u64,
) -> u64 {
    push(start_ms, touch.down(0, from.0, from.1));
    let steps = (duration_ms / GESTURE_STEP_MS).max(1);
    for step in 1..=steps {
        let x = lerp(from.0, to.0, step, steps);
        let y = lerp(from.1, to.1, step, steps);
        if let Some(event) = touch.moved(0, x, y) {
            push(start_ms + step * GESTURE_STEP_MS, event);
        }
    }
    start_ms + steps * GESTURE_STEP_MS
}

/// A list of gestures to play at fixed times into an [`InputSender`].
pub struct ScriptedInput {
    // In time order.
    events: Vec<TimedEvent>,
}

impl ScriptedInput {
    /// A script from `(start time in ms, gesture)` pairs.
    #[must_use]
    pub fn new(gestures: &[(u64, Gesture)]) -> Self {
        let mut events: Vec<TimedEvent> = gestures
            .iter()
            .flat_map(|(at, gesture)| gesture.events(*at))
            .collect();
        // Stable: events of one gesture that share a time keep their order.
        events.sort_by_key(|e| e.at_ms);
        ScriptedInput { events }
    }

    /// Parse a script: `MS:GESTURE` entries separated by `;`, each gesture in
    /// the form [`Gesture::parse`] reads. An empty string is an empty script.
    ///
    /// # Errors
    ///
    /// Returns a message naming the entry that could not be read.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut gestures = Vec::new();
        for entry in spec.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let (at, gesture) = entry
                .split_once(':')
                .ok_or_else(|| format!("cannot read script entry {entry:?}"))?;
            let at = at
                .trim()
                .parse()
                .map_err(|_| format!("cannot read the time of script entry {entry:?}"))?;
            gestures.push((at, Gesture::parse(gesture)?));
        }
        Ok(Self::new(&gestures))
    }

    /// Route the script to an independent display; zero preserves MAIN behavior.
    /// Focus gestures change only the selected display, and rescoping replaces
    /// the previous route rather than nesting it.
    #[must_use]
    pub fn on_display(mut self, display_id: u32) -> Self {
        for timed in &mut self.events {
            let event = match timed.event.clone() {
                InputEvent::ForDisplay { event, .. } => *event,
                InputEvent::DisplayFocus {
                    projected: true, ..
                } => InputEvent::ShowProjection,
                InputEvent::DisplayFocus {
                    projected: false, ..
                } => InputEvent::HideProjection,
                event => event,
            };
            timed.event = if display_id == 0 {
                event
            } else {
                match event {
                    InputEvent::ShowProjection => InputEvent::DisplayFocus {
                        display_id,
                        projected: true,
                    },
                    InputEvent::HideProjection => InputEvent::DisplayFocus {
                        display_id,
                        projected: false,
                    },
                    event => InputEvent::ForDisplay {
                        display_id,
                        event: Box::new(event),
                    },
                }
            };
        }
        self
    }

    /// How many events are still to be played.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.events.len()
    }

    /// Play the script on a thread of its own: time zero is this call, and
    /// each event is sent when its time comes (the thread sleeps until then).
    /// Start it when the projection loop starts; events sent while no loop
    /// runs are dropped by the sender.
    pub fn play(self, sender: InputSender) {
        let started = Instant::now();
        std::thread::spawn(move || {
            for timed in self.events {
                let due = started + Duration::from_millis(timed.at_ms);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                sender.send(timed.event);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(event: &InputEvent) -> (TouchAction, u32, &[Pointer]) {
        match event {
            InputEvent::Touch {
                action,
                action_index,
                pointers,
            } => (*action, *action_index, pointers),
            other => panic!("not a touch event: {other:?}"),
        }
    }

    #[test]
    fn tracker_reports_two_pointers_in_order() {
        let mut t = TouchTracker::new();
        let e = t.down(7, 10, 20);
        assert_eq!(touch(&e).0, TouchAction::Down);
        let e = t.down(9, 30, 40);
        let (action, index, pointers) = touch(&e);
        assert_eq!(
            (action, index, pointers.len()),
            (TouchAction::PointerDown, 1, 2)
        );
        let e = t.moved(7, 11, 21).unwrap();
        let (action, index, pointers) = touch(&e);
        assert_eq!((action, index), (TouchAction::Move, 0));
        assert_eq!(
            pointers[0],
            Pointer {
                id: 7,
                x: 11,
                y: 21
            }
        );
        assert!(t.moved(7, 11, 21).is_none(), "no report without a change");
        // The first pointer leaves while the second stays: not the last one.
        let e = t.up(7).unwrap();
        let (action, index, pointers) = touch(&e);
        assert_eq!(
            (action, index, pointers.len()),
            (TouchAction::PointerUp, 0, 2)
        );
        let e = t.up(9).unwrap();
        let (action, _, pointers) = touch(&e);
        assert_eq!((action, pointers.len()), (TouchAction::Up, 1));
        assert_eq!(t.active(), []);
        assert!(t.up(9).is_none());
    }

    #[test]
    fn swipe_goes_down_moves_to_the_target_and_lifts_after_a_pause() {
        let events = Gesture::Swipe {
            from: (400, 400),
            to: (400, 100),
            duration_ms: 160,
        }
        .events(1000);
        let first = touch(&events[0].event);
        assert_eq!(first.0, TouchAction::Down);
        assert_eq!(events[0].at_ms, 1000);
        let last = events.last().unwrap();
        let (action, _, pointers) = touch(&last.event);
        assert_eq!(action, TouchAction::Up);
        assert_eq!((pointers[0].x, pointers[0].y), (400, 100));
        let moves: Vec<_> = events[1..events.len() - 1].iter().collect();
        assert_eq!(moves.len(), 10);
        assert!(moves.iter().all(|e| touch(&e.event).0 == TouchAction::Move));
        assert!(events.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
        // The lift comes one step after the last move.
        assert_eq!(last.at_ms, moves.last().unwrap().at_ms + GESTURE_STEP_MS);
    }

    #[test]
    fn flick_lifts_with_the_last_move() {
        let events = Gesture::Flick {
            from: (600, 240),
            to: (200, 240),
        }
        .events(0);
        let last = events.last().unwrap();
        let before = &events[events.len() - 2];
        assert_eq!(touch(&last.event).0, TouchAction::Up);
        assert_eq!(last.at_ms, before.at_ms);
        assert!(last.at_ms <= FLICK_MS);
    }

    #[test]
    fn pinch_uses_two_pointers_and_ends_with_all_up() {
        let events = Gesture::Pinch {
            center: (400, 240),
            from_radius: 40,
            to_radius: 120,
            duration_ms: 64,
        }
        .events(0);
        assert_eq!(touch(&events[0].event).0, TouchAction::Down);
        assert_eq!(touch(&events[1].event).0, TouchAction::PointerDown);
        let n = events.len();
        assert_eq!(touch(&events[n - 2].event).0, TouchAction::PointerUp);
        let (action, _, pointers) = touch(&events[n - 1].event);
        assert_eq!(action, TouchAction::Up);
        assert_eq!(
            pointers,
            [Pointer {
                id: 0,
                x: 280,
                y: 240
            }]
        );
    }

    #[test]
    fn display_script_preserves_timing_and_never_redirects_focus_to_main() {
        let spec = "0:hide;20:tap:137,44;200:show;300:key:4;500:rotary:1";
        let main = ScriptedInput::parse(spec).unwrap();
        let default = ScriptedInput::parse(spec).unwrap().on_display(0);
        assert_eq!(main.events, default.events);
        assert_eq!(
            main.events,
            ScriptedInput::parse(spec)
                .unwrap()
                .on_display(2)
                .on_display(0)
                .events
        );
        let auxiliary = ScriptedInput::parse(spec)
            .unwrap()
            .on_display(999)
            .on_display(2);
        assert_eq!(main.events.len(), auxiliary.events.len());
        for (original, routed) in main.events.iter().zip(&auxiliary.events) {
            assert_eq!(original.at_ms, routed.at_ms);
            match (&original.event, &routed.event) {
                (
                    InputEvent::HideProjection,
                    InputEvent::DisplayFocus {
                        display_id: 2,
                        projected: false,
                    },
                )
                | (
                    InputEvent::ShowProjection,
                    InputEvent::DisplayFocus {
                        display_id: 2,
                        projected: true,
                    },
                ) => {}
                (
                    event,
                    InputEvent::ForDisplay {
                        display_id: 2,
                        event: actual,
                    },
                ) => assert_eq!(event, actual.as_ref()),
                other => panic!("unexpected display script route {other:?}"),
            }
        }
    }

    #[test]
    fn script_parses_every_gesture_form() {
        let script = ScriptedInput::parse(
            "100:tap:43,439; 200:long:10,10:500; 300:swipe:1,2:3,4:32; \
             400:flick:5,6:7,8; 500:pinch:400,240:40:80; 600:key:4; 700:rotary:-2",
        )
        .unwrap();
        assert!(script.remaining() > 12);
        assert_eq!(
            Gesture::parse("key:4").unwrap(),
            Gesture::KeyPress(key::BACK)
        );
        assert_eq!(Gesture::parse("rotary:-2").unwrap(), Gesture::Rotary(-2));
        assert!(Gesture::parse("tap:43").is_err());
        assert!(ScriptedInput::parse("soon:tap:1,2").is_err());
        assert_eq!(ScriptedInput::parse("").unwrap().remaining(), 0);
    }
}
