//! The space pager's gesture: Nook's pager constants and maths (ported from
//! `PlatformPageView+macOS.swift`, "Arc's constants") and a small state machine that turns
//! trackpad scroll events into pager commands. Pure, so it is tested without AppKit.
//!
//! Positions are "raw" strip offsets in points: page `i` rests at `i * width`. What the
//! screen shows is the raw offset rubber-banded past either end.

/// Velocity is measured over the last 100 ms of finger samples.
pub const VELOCITY_WINDOW: f64 = 0.1;
/// Faster than this (points a second) at lift, a flick moves one page its way.
pub const FLING_VELOCITY: f64 = 5.0;
/// The settle spring's response in seconds (critically damped). A page settles in about
/// a quarter of a second.
pub const SPRING_RESPONSE: f64 = 0.2;
/// The strip moves at half the finger's speed.
pub const FINGER_SCALE: f64 = 0.5;
/// The rubber band never shows more than this past either end.
pub const RUBBER_MAX: f64 = 255.0;
/// A release this far (times the width) past the last space offers a new one (Zen).
pub const ADD_SPACE_FRACTION: f64 = 0.4;
/// Wheel paging waits this long between pages (Nook's cooldown).
const WHEEL_COOLDOWN: f64 = 0.25;
const SAMPLE_STEP: f64 = 1.0 / 240.0;
/// A gesture's axis is decided once its first movement adds up to this many points (landing
/// jitter is a point or two); a first event with no (or hardly any) movement leaves it open
/// instead of passing the whole swipe.
const LOCK_DISTANCE: f64 = 4.0;
/// A grab's overshoot past the band eases back with this time constant (seconds), by at most
/// [`CARRY_STEP`] points per move (so the strip never moves more than the fingers do, plus this).
const CARRY_TAU: f64 = 0.12;
const CARRY_STEP: f64 = 1.0;
/// The most a grab puts past the last page for the fingers to hold (the band is nearly flat
/// beyond it, so a point of it costs ever more finger travel).
const GRAB_REACH: f64 = 160.0;
/// A settle is over once it is this close (points) and this slow (points a second).
const REST_DISTANCE: f64 = 0.5;
const REST_SPEED: f64 = 10.0;

/// Arc's end resistance: at most [`RUBBER_MAX`] points past either end of `0..=upper`.
pub fn rubber_band(raw: f64, upper: f64) -> f64 {
    let clamped = raw.clamp(0.0, upper.max(0.0));
    let over = (raw - clamped).abs();
    if over <= 0.0 {
        return raw;
    }
    let sign = if raw < clamped { -1.0 } else { 1.0 };
    clamped + sign * RUBBER_MAX * (1.0 - 1.0 / (over * 0.15 / RUBBER_MAX + 1.0))
}

/// The raw offset that [`rubber_band`] shows as `shown`.
pub fn inverse_rubber_band(shown: f64, upper: f64) -> f64 {
    let clamped = shown.clamp(0.0, upper.max(0.0));
    let over = (shown - clamped).abs().min(RUBBER_MAX - 0.1);
    if over <= 0.0 {
        return shown;
    }
    let sign = if shown < clamped { -1.0 } else { 1.0 };
    clamped + sign * over * RUBBER_MAX / ((RUBBER_MAX - over) * 0.15)
}

/// The page nearest `position`.
pub fn nearest(position: f64, width: f64, count: usize) -> usize {
    let last = count.saturating_sub(1) as f64;
    (position / width).round().clamp(0.0, last) as usize
}

/// Points a second over the samples `(time, position)`, which must span less than
/// [`VELOCITY_WINDOW`]; 0 otherwise.
pub fn velocity(samples: &[(f64, f64)]) -> f64 {
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return 0.0;
    };
    let elapsed = last.0 - first.0;
    if elapsed <= 0.0 || elapsed >= VELOCITY_WINDOW {
        return 0.0;
    }
    (last.1 - first.1) / elapsed
}

/// Arc's page at lift: any flick moves one page its way, otherwise the nearest page. Never
/// more than one page from where the strip is.
pub fn target(position: f64, velocity: f64, width: f64, count: usize, adopted: bool) -> usize {
    if count == 0 || width <= 0.0 || position < 0.0 {
        return 0;
    }
    let last = count as i64 - 1;
    let floor = ((position / width).floor() as i64).min(last);
    let pick = if velocity.abs() >= FLING_VELOCITY {
        match (adopted, velocity > 0.0) {
            (true, true) | (false, true) => floor + 1,
            (true, false) => floor - 1,
            (false, false) => floor,
        }
    } else {
        (position / width).round() as i64
    };
    pick.max(floor - 1).max(0).min(floor + 1).min(last) as usize
}

/// Zen's success threshold: a release judged at this fraction of a page from the page the
/// swipe started on moves to the neighbour (`ZenSpacesSwipe.SUCCESS_THRESHOLD`).
pub const SUCCESS_FRACTION: f64 = 0.25;
/// How much of the release velocity counts toward that (`SUCCESS_VELOCITY_CONTRIBUTION`).
pub const SUCCESS_VELOCITY_CONTRIBUTION: f64 = 0.5;

/// The progress Zen judges: the fraction of a page the strip is from where the swipe started,
/// plus [`SUCCESS_VELOCITY_CONTRIBUTION`] of the velocity, taken as how many pages the strip
/// would travel in [`VELOCITY_WINDOW`] at that speed (Gecko's swipe tracker normalises both to
/// the page width). Signed: positive toward the next page.
pub fn swipe_progress(moved: f64, velocity: f64, width: f64) -> f64 {
    if width <= 0.0 {
        return 0.0;
    }
    (moved + SUCCESS_VELOCITY_CONTRIBUTION * velocity * VELOCITY_WINDOW) / width
}

/// Where a release that would snap back to `from` goes instead: one page its way once
/// [`swipe_progress`] reaches [`SUCCESS_FRACTION`], so a deliberate but slow swipe never snaps
/// back, while a flick back toward the start after a long drag still returns there.
pub fn past_threshold(
    to: usize,
    from: usize,
    position: f64,
    velocity: f64,
    width: f64,
    count: usize,
) -> usize {
    if to != from || count == 0 || width <= 0.0 {
        return to;
    }
    let moved = position - from as f64 * width;
    let progress = swipe_progress(moved, velocity, width);
    // The drag must lean the way the progress does: a flick back from a drag is no success.
    if progress >= SUCCESS_FRACTION && moved > 0.0 {
        (from + 1).min(count - 1)
    } else if progress <= -SUCCESS_FRACTION && moved < 0.0 {
        from.saturating_sub(1)
    } else {
        to
    }
}

/// A critically damped spring, in `CASpringAnimation`'s terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
    /// Toward the target, in distances a second (`CASpringAnimation.initialVelocity`).
    pub initial_velocity: f64,
    /// How far it travels, in points.
    pub distance: f64,
}

impl Spring {
    fn omega() -> f64 {
        2.0 * std::f64::consts::PI / SPRING_RESPONSE
    }

    /// A spring travelling `distance` points that starts at `velocity` points a second
    /// toward its target.
    pub fn settle(distance: f64, velocity: f64) -> Spring {
        let w = Self::omega();
        let distance = distance.abs();
        Spring {
            mass: 1.0,
            stiffness: w * w,
            damping: 2.0 * w,
            initial_velocity: if distance > 0.0 {
                velocity / distance
            } else {
                0.0
            },
            distance,
        }
    }

    /// The offset from the target `t` seconds in, starting at the signed `distance`.
    pub fn offset_at(&self, distance: f64, t: f64) -> f64 {
        let w = (self.stiffness / self.mass).sqrt();
        // Toward the target is against the offset's sign.
        let v0 = -self.initial_velocity * distance;
        (distance + (v0 + w * distance) * t) * (-w * t).exp()
    }

    /// Seconds until it rests: within half a point of the target (below what a retina screen
    /// shows) and under 10 pt a second. At most 2 s.
    pub fn settling_duration(&self) -> f64 {
        let w = (self.stiffness / self.mass).sqrt();
        let x0 = self.distance;
        let v0 = -self.initial_velocity * x0;
        let mut t = 0.0;
        while t < 2.0 {
            let decay = (-w * t).exp();
            let x = (x0 + (v0 + w * x0) * t) * decay;
            let v = (v0 - w * (v0 + w * x0) * t) * decay;
            if x.abs() < REST_DISTANCE && v.abs() < REST_SPEED {
                return t;
            }
            t += SAMPLE_STEP;
        }
        2.0
    }
}

/// An `NSEvent` phase (`phase` or `momentumPhase`); the app maps AppKit's bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    None,
    MayBegin,
    Began,
    Changed,
    Stationary,
    Ended,
    Cancelled,
}

/// One scroll-wheel event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInput {
    pub phase: Phase,
    pub momentum: Phase,
    pub dx: f64,
    pub dy: f64,
    /// A trackpad (precise deltas), not a mouse wheel.
    pub precise: bool,
    /// Seconds (the event's timestamp).
    pub time: f64,
}

/// What the app does with an event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Not ours: let AppKit have it.
    Pass,
    /// Ours, nothing to draw.
    Swallow,
    /// A swipe starts at raw offset `from`.
    Begin { from: f64 },
    /// Show the strip at `shown`; `progress` (0–1) toward page `neighbour`.
    Track {
        shown: f64,
        progress: f64,
        neighbour: Option<usize>,
    },
    /// Spring from `from` (shown) to page `to`, starting at `velocity` points a second.
    Settle { to: usize, from: f64, velocity: f64 },
    /// Past the first page: the Library is `distance` out.
    LeadingPull { distance: f64 },
    /// The pull past the first page ended.
    LeadingRelease { distance: f64, velocity: f64 },
    /// Released far past the last page: offer a new space (and settle back).
    AddSpace,
    /// A mouse wheel's sideways notch: one page that way.
    WheelStep(i32),
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Idle,
    /// A vertical gesture: the rest of it passes through.
    Passing,
    /// A gesture whose first events moved too little to tell its axis: what they added up to.
    Undecided {
        dx: f64,
        dy: f64,
    },
    Dragging {
        samples: Vec<(f64, f64)>,
        adopted: bool,
    },
    /// A horizontal gesture ended: its momentum belongs to it.
    Momentum,
}

/// The pager's gesture, fed every scroll event.
#[derive(Clone, Debug)]
pub struct PagerGesture {
    count: usize,
    selected: usize,
    width: f64,
    natural: bool,
    leading: bool,
    raw: f64,
    /// How far past the rubber band's reach the strip was grabbed (the page count shrank
    /// under a running settle), bled off as the fingers move so a grab never jumps.
    carry: f64,
    /// When `carry` was last eased (event time).
    carry_at: f64,
    state: State,
    pulling: bool,
    last_wheel: f64,
    /// A command to run right after the one `handle` returned (the move that decided a swipe).
    followup: Option<Command>,
    /// Events of the gesture went to the app (undecided) before the pager took it over.
    passed: bool,
    handoff: bool,
}

impl PagerGesture {
    pub fn new(count: usize, selected: usize, width: f64, natural: bool) -> Self {
        PagerGesture {
            count,
            selected,
            width,
            natural,
            leading: false,
            raw: selected as f64 * width,
            carry: 0.0,
            carry_at: 0.0,
            state: State::Idle,
            pulling: false,
            last_wheel: f64::NEG_INFINITY,
            followup: None,
            passed: false,
            handoff: false,
        }
    }

    /// Whether something (the Library) listens for the pull past the first page.
    pub fn set_leading(&mut self, on: bool) {
        self.leading = on;
    }

    pub fn set_natural(&mut self, on: bool) {
        self.natural = on;
    }

    /// The spaces changed (or another way of switching ran): drops any drag.
    pub fn set_pages(&mut self, count: usize, selected: usize) {
        self.count = count;
        self.selected = selected.min(count.saturating_sub(1));
        self.raw = self.selected as f64 * self.width;
        self.carry = 0.0;
        if matches!(self.state, State::Dragging { .. }) {
            self.state = State::Idle;
        }
        self.pulling = false;
    }

    pub fn set_width(&mut self, width: f64) {
        self.width = width;
        self.raw = self.selected as f64 * width;
    }

    /// The command that goes with the one `handle` just returned, if any (a swipe that starts
    /// on a later event than its first is begun and then tracked to where that event moved it).
    pub fn take_followup(&mut self) -> Option<Command> {
        self.followup.take()
    }

    /// Whether the swipe just begun had already shown its first events to the app (it was
    /// undecided): the app then ends the scroll sequence it was given, so nothing under the
    /// pointer waits for an `Ended` that the pager swallows.
    pub fn take_handoff(&mut self) -> bool {
        std::mem::take(&mut self.handoff)
    }

    /// Whether the next sideways movement can still start a swipe (no gesture owns it).
    pub fn can_start(&self) -> bool {
        matches!(
            self.state,
            State::Idle | State::Momentum | State::Undecided { .. }
        )
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.state, State::Dragging { .. })
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    fn upper(&self) -> f64 {
        self.count.saturating_sub(1) as f64 * self.width
    }

    fn shown(&self) -> f64 {
        rubber_band(self.raw, self.upper()) + self.carry
    }

    /// The offset the strip shows now (what a `Begin` puts it at).
    pub fn shown_offset(&self) -> f64 {
        self.shown()
    }

    /// One event. `settling_at` is the shown offset while a settle spring runs.
    pub fn handle(&mut self, input: &ScrollInput, settling_at: Option<f64>) -> Command {
        let dx = if self.natural { -input.dx } else { input.dx };
        let horizontal = input.dx.abs() > input.dy.abs();

        if !input.precise || (input.phase == Phase::None && input.momentum == Phase::None) {
            if !horizontal || self.count == 0 {
                return Command::Pass;
            }
            if input.time - self.last_wheel <= WHEEL_COOLDOWN {
                return Command::Swallow;
            }
            self.last_wheel = input.time;
            return Command::WheelStep(if dx < 0.0 { 1 } else { -1 });
        }

        if input.momentum != Phase::None {
            let ours = self.state == State::Momentum;
            if matches!(input.momentum, Phase::Ended | Phase::Cancelled) && ours {
                self.state = State::Idle;
            }
            return if ours {
                Command::Swallow
            } else {
                Command::Pass
            };
        }

        match input.phase {
            Phase::Began => {
                self.followup = None;
                self.passed = false;
                self.handoff = false;
                if self.width <= 0.0 || (self.count <= 1 && !self.leading) {
                    self.state = State::Passing;
                    return Command::Pass;
                }
                self.lock(input, 0.0, 0.0, settling_at, false)
            }
            Phase::Changed => match self.state {
                State::Dragging { .. } => self.changed(dx, input.time),
                State::Passing => Command::Pass,
                // The swipe's own `Began` was missed (it began elsewhere, or AppKit skipped
                // it) or too small to tell: this movement decides.
                State::Undecided { dx: ax, dy: ay } => self.lock(input, ax, ay, settling_at, true),
                State::Idle | State::Momentum => {
                    if self.width <= 0.0 || (self.count <= 1 && !self.leading) {
                        return Command::Pass;
                    }
                    self.lock(input, 0.0, 0.0, settling_at, true)
                }
            },
            Phase::Ended if matches!(self.state, State::Passing | State::Undecided { .. }) => {
                self.state = State::Idle;
                Command::Pass
            }
            Phase::Ended => self.ended(),
            Phase::Cancelled => {
                if !self.is_dragging() {
                    self.state = State::Idle;
                    return Command::Pass;
                }
                let from = self.shown();
                self.raw = self.selected as f64 * self.width;
                self.state = State::Momentum;
                if std::mem::take(&mut self.pulling) {
                    return Command::LeadingRelease {
                        distance: 0.0,
                        velocity: 0.0,
                    };
                }
                Command::Settle {
                    to: self.selected,
                    from,
                    velocity: 0.0,
                }
            }
            _ if self.is_dragging() => Command::Swallow,
            _ => Command::Pass,
        }
    }

    /// Decides a gesture's axis from what it has moved so far (`ax`, `ay` before this event,
    /// plus this event's move). Sideways starts the drag; up and down passes the whole gesture
    /// on; too little movement waits for the next event. `moved`: this is a `Changed` event,
    /// so its move is applied to the strip right after the begin.
    fn lock(
        &mut self,
        input: &ScrollInput,
        ax: f64,
        ay: f64,
        settling_at: Option<f64>,
        moved: bool,
    ) -> Command {
        let (tx, ty) = (ax + input.dx, ay + input.dy);
        if tx.abs() + ty.abs() < LOCK_DISTANCE {
            self.state = State::Undecided { dx: tx, dy: ty };
            self.passed = true;
            return Command::Pass;
        }
        if tx.abs() <= ty.abs() {
            self.state = State::Passing;
            self.passed = false;
            return Command::Pass;
        }
        self.handoff = std::mem::take(&mut self.passed);
        let adopted = settling_at.is_some();
        let reach = GRAB_REACH;
        self.raw = match settling_at {
            Some(shown) => {
                inverse_rubber_band(shown.clamp(-reach, self.upper() + reach), self.upper())
            }
            None => self.selected as f64 * self.width,
        };
        // A strip further out than the band ever shows (the pages were fewer than it was
        // sliding toward) keeps its place and eases back to the band as the fingers move.
        self.carry = settling_at.map_or(0.0, |shown| shown - rubber_band(self.raw, self.upper()));
        self.carry_at = input.time;
        if self.carry.abs() < 1e-6 {
            self.carry = 0.0;
        }
        self.pulling = false;
        self.state = State::Dragging {
            samples: Vec::new(),
            adopted,
        };
        let begin = Command::Begin { from: self.raw };
        if moved {
            // Everything the swipe has moved since it began counts, not just this event.
            let dx = if self.natural { -tx } else { tx };
            self.followup = Some(self.changed(dx, input.time));
        }
        begin
    }

    fn changed(&mut self, dx: f64, time: f64) -> Command {
        let State::Dragging { samples, .. } = &mut self.state else {
            return Command::Pass;
        };
        self.raw += dx * -FINGER_SCALE;
        let eased = self.carry.abs() * (1.0 - (-(time - self.carry_at).max(0.0) / CARRY_TAU).exp());
        self.carry -= self.carry.signum() * eased.min(CARRY_STEP);
        self.carry_at = time;
        samples.push((time, self.raw));
        samples.retain(|s| time - s.0 <= VELOCITY_WINDOW);
        // Past the first page with a listener, the fingers drive the Library one to one.
        if self.raw < 0.0 && self.selected == 0 && self.leading {
            self.pulling = true;
            return Command::LeadingPull {
                distance: -self.raw * 2.0,
            };
        }
        if std::mem::take(&mut self.pulling) {
            return Command::LeadingRelease {
                distance: 0.0,
                velocity: 0.0,
            };
        }
        let shown = self.shown();
        let home = self.selected as f64 * self.width;
        let toward = if shown > home {
            Some(self.selected + 1).filter(|&n| n < self.count)
        } else if shown < home {
            self.selected.checked_sub(1)
        } else {
            None
        };
        let progress = match toward {
            Some(_) => ((shown - home).abs() / self.width).clamp(0.0, 1.0),
            None => 0.0,
        };
        Command::Track {
            shown,
            progress,
            neighbour: toward,
        }
    }

    fn ended(&mut self) -> Command {
        let State::Dragging { samples, adopted } = std::mem::replace(&mut self.state, State::Idle)
        else {
            return Command::Pass;
        };
        self.state = State::Momentum;
        let mut v = velocity(&samples);
        if std::mem::take(&mut self.pulling) {
            let distance = (-self.raw * 2.0).max(0.0);
            self.raw = 0.0;
            return Command::LeadingRelease {
                distance,
                velocity: -v * 2.0,
            };
        }
        let from = self.shown();
        self.carry = 0.0;
        let over = from - self.upper();
        if over > ADD_SPACE_FRACTION * self.width {
            self.raw = self.selected as f64 * self.width;
            return Command::AddSpace;
        }
        let to = target(self.raw, v, self.width, self.count, adopted);
        let to = past_threshold(to, self.selected, self.raw, v, self.width, self.count);
        let goal = to as f64 * self.width;
        // Carry the flick into the spring only when it heads for the target.
        if (v >= 0.0) == (goal < self.raw) {
            v = 0.0;
        }
        self.selected = to;
        self.raw = goal;
        Command::Settle {
            to,
            from,
            velocity: v,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const W: f64 = 260.0;

    // MARK: Nook's maths

    #[test]
    fn rubber_band_is_identity_inside() {
        for raw in [0.0, 10.0, 260.0, 519.9, 520.0] {
            assert_eq!(rubber_band(raw, 2.0 * W), raw);
        }
    }

    #[test]
    fn rubber_band_never_exceeds_255() {
        for over in [1.0, 100.0, 1e4, 1e9] {
            assert!(rubber_band(520.0 + over, 520.0) < 520.0 + RUBBER_MAX);
            assert!(rubber_band(-over, 520.0) > -RUBBER_MAX);
        }
        assert!(rubber_band(600.0, 520.0) > 520.0);
    }

    proptest! {
        #[test]
        fn inverse_rubber_band_inverts(raw in -2000.0f64..6000.0) {
            let upper = 2.0 * W;
            let back = inverse_rubber_band(rubber_band(raw, upper), upper);
            prop_assert!((back - raw).abs() < 1e-6 * raw.abs().max(1.0), "{raw} -> {back}");
        }
    }

    #[test]
    fn nearest_clamps() {
        assert_eq!(nearest(-500.0, W, 3), 0);
        assert_eq!(nearest(140.0, W, 3), 1);
        assert_eq!(nearest(9000.0, W, 3), 2);
    }

    #[test]
    fn velocity_uses_last_100ms_only() {
        assert_eq!(velocity(&[(0.0, 0.0), (0.05, 10.0)]), 200.0);
        assert_eq!(velocity(&[(0.0, 0.0), (0.2, 10.0)]), 0.0);
        assert_eq!(velocity(&[(0.0, 0.0)]), 0.0);
    }

    #[test]
    fn flick_moves_one_page_its_way() {
        assert_eq!(target(30.0, 400.0, W, 3, false), 1);
        assert_eq!(target(230.0, -400.0, W, 3, false), 0);
    }

    #[test]
    fn slow_release_picks_nearest() {
        assert_eq!(target(140.0, 1.0, W, 3, false), 1);
        assert_eq!(target(120.0, -1.0, W, 3, false), 0);
    }

    #[test]
    fn adopted_flick_moves_from_floor() {
        // Grabbed mid-spring at 1.2 pages: a flick back goes to page 0, forward to page 2.
        assert_eq!(target(312.0, -400.0, W, 3, true), 0);
        assert_eq!(target(312.0, 400.0, W, 3, true), 2);
    }

    #[test]
    fn slow_quarter_swipe_still_moves() {
        // From page 1 of 3: a quarter page either way moves; less snaps back; ends clamp.
        assert_eq!(past_threshold(1, 1, W + 0.25 * W, 0.0, W, 3), 2);
        assert_eq!(past_threshold(1, 1, W - 0.25 * W, 0.0, W, 3), 0);
        assert_eq!(past_threshold(1, 1, W + 0.2 * W, 0.0, W, 3), 1);
        assert_eq!(past_threshold(2, 2, 2.3 * W, 0.0, W, 3), 2);
        assert_eq!(past_threshold(0, 0, -0.3 * W, 0.0, W, 3), 0);
        // A release already heading elsewhere is left alone.
        assert_eq!(past_threshold(2, 1, 1.6 * W, 0.0, W, 3), 2);
        // A hair of drift the other way does not undo a quarter page.
        assert_eq!(past_threshold(1, 1, W + 0.3 * W, -3.0, W, 3), 2);
    }

    #[test]
    fn flick_back_after_a_long_drag_returns_to_the_start() {
        // Dragged 0.3 page toward the next space, then flicked back: lifting at 0.26 page.
        assert_eq!(past_threshold(1, 1, W + 0.26 * W, -1000.0, W, 3), 1);
        assert_eq!(past_threshold(1, 1, W - 0.26 * W, 1000.0, W, 3), 1);
        // Through the whole state machine: the release velocity is the flick's.
        let mut g = PagerGesture::new(3, 1, W, false);
        g.handle(&ev(Phase::Began, -2.0, 0.0), None);
        let mut t = 0.0;
        // 0.3 page forward (each event of -40 moves the strip 20 pt, so 4 events = 80 pt)...
        for _ in 0..4 {
            t += 0.008;
            g.handle(&ev(Phase::Changed, -40.0, t), None);
        }
        // ... then back at 20 pt per 8 ms (2500 pt/s) for 3 events: 20 pt short of start+0.3.
        for _ in 0..3 {
            t += 0.008;
            g.handle(&ev(Phase::Changed, 40.0, t), None);
        }
        let Command::Settle { to, .. } = g.handle(&ev(Phase::Ended, 0.0, t + 0.001), None) else {
            panic!("expected a settle")
        };
        assert_eq!(to, 1, "a flick back must cancel the swipe");
    }

    #[test]
    fn flick_forward_from_a_short_drag_moves() {
        // 0.1 page and a flick forward: the fling rule takes it, and so does the progress.
        assert!(swipe_progress(0.1 * W, 1500.0, W) >= SUCCESS_FRACTION);
        assert_eq!(target(W + 0.1 * W, 1500.0, W, 3, false), 2);
        assert_eq!(past_threshold(1, 1, W + 0.1 * W, 1500.0, W, 3), 2);
    }

    #[test]
    fn progress_counts_half_the_velocity_over_the_window() {
        assert_eq!(swipe_progress(0.0, 0.0, W), 0.0);
        // 2600 pt/s over a 260 pt page: 10 pages/s, half of 0.1 s of it is 0.5 page.
        assert!((swipe_progress(0.0, 2600.0, W) - 0.5).abs() < 1e-12);
        assert!((swipe_progress(0.1 * W, -2600.0, W) + 0.4).abs() < 1e-12);
    }

    #[test]
    fn target_never_skips_two_pages() {
        for p in [0.0, 100.0, 300.0, 700.0, 2000.0] {
            for v in [-1e5, -10.0, 0.0, 10.0, 1e5] {
                let t = target(p, v, W, 10, false) as f64;
                assert!((t - (p / W).floor()).abs() <= 1.0, "{p} {v} -> {t}");
            }
        }
    }

    // MARK: Spring

    #[test]
    fn spring_is_critically_damped() {
        let s = Spring::settle(260.0, 500.0);
        assert!((s.damping * s.damping - 4.0 * s.mass * s.stiffness).abs() < 1e-9 * s.stiffness);
    }

    /// Nook's `springOffsets`, sample by sample.
    fn nook(x0: f64, v0: f64, t: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI / SPRING_RESPONSE;
        (x0 + (v0 + w * x0) * t) * (-w * t).exp()
    }

    #[test]
    fn spring_matches_nook_samples() {
        for x0 in [100.0f64, -300.0] {
            for v0 in [0.0f64, 800.0] {
                // Nook's velocity is along the strip; ours is toward the target.
                let toward = -v0 * x0.signum();
                let s = Spring::settle(x0.abs(), toward);
                for i in 0..480 {
                    let t = i as f64 / 240.0;
                    let (ours, theirs) = (s.offset_at(x0, t), nook(x0, v0, t));
                    assert!(
                        (ours - theirs).abs() < 0.01,
                        "{x0} {v0} t={t}: {ours} vs {theirs}"
                    );
                }
            }
        }
    }

    #[test]
    fn settling_duration_is_about_a_quarter_second_for_one_page() {
        let d = Spring::settle(W, 0.0).settling_duration();
        assert!(d > 0.2 && d <= 0.3, "{d}");
        // A flick toward the target is quicker still, never slower.
        assert!(Spring::settle(W, 2000.0).settling_duration() <= d);
    }

    #[test]
    fn spring_is_at_rest_when_the_settle_ends() {
        let s = Spring::settle(W, 0.0);
        let end = s.offset_at(W, s.settling_duration());
        assert!(end.abs() <= REST_DISTANCE, "{end}");
    }

    // MARK: State machine

    fn ev(phase: Phase, dx: f64, time: f64) -> ScrollInput {
        ScrollInput {
            phase,
            momentum: Phase::None,
            dx,
            dy: 0.0,
            precise: true,
            time,
        }
    }

    fn momentum(phase: Phase, dx: f64) -> ScrollInput {
        ScrollInput {
            phase: Phase::None,
            momentum: phase,
            dx,
            dy: 0.0,
            precise: true,
            time: 9.0,
        }
    }

    /// Began, then `n` Changed events of `dx` every 8 ms; returns the last command.
    fn drag(g: &mut PagerGesture, dx: f64, n: usize) -> Command {
        g.handle(&ev(Phase::Began, dx, 0.0), None);
        let mut last = Command::Pass;
        for i in 1..=n {
            last = g.handle(&ev(Phase::Changed, dx, i as f64 * 0.008), None);
        }
        last
    }

    #[test]
    fn horizontal_swipe_begins_tracks_and_settles() {
        let mut g = PagerGesture::new(3, 1, W, false);
        assert_eq!(
            g.handle(&ev(Phase::Began, -4.0, 0.0), None),
            Command::Begin { from: W }
        );
        let Command::Track {
            shown,
            progress,
            neighbour,
        } = g.handle(&ev(Phase::Changed, -40.0, 0.008), None)
        else {
            panic!("expected a track")
        };
        assert_eq!(shown, W + 20.0);
        assert_eq!(neighbour, Some(2));
        assert!((progress - 20.0 / W).abs() < 1e-9);
        for i in 2..10 {
            g.handle(&ev(Phase::Changed, -40.0, i as f64 * 0.008), None);
        }
        let Command::Settle { to, velocity, .. } = g.handle(&ev(Phase::Ended, 0.0, 0.09), None)
        else {
            panic!("expected a settle")
        };
        assert_eq!(to, 2);
        assert!(velocity > 0.0);
        assert_eq!(g.selected(), 2);
    }

    #[test]
    fn vertical_scroll_passes_through() {
        let mut g = PagerGesture::new(3, 1, W, false);
        let mut began = ev(Phase::Began, 1.0, 0.0);
        began.dy = 10.0;
        assert_eq!(g.handle(&began, None), Command::Pass);
        // The rest of the gesture passes, even if it turns sideways.
        assert_eq!(
            g.handle(&ev(Phase::Changed, -50.0, 0.01), None),
            Command::Pass
        );
        assert_eq!(g.handle(&ev(Phase::Ended, 0.0, 0.02), None), Command::Pass);
    }

    // Sequences that used to drop a deliberate swipe.

    #[test]
    fn began_without_movement_waits_for_the_axis() {
        // Many trackpad swipes open with an event that has no delta yet.
        let mut g = PagerGesture::new(3, 1, W, false);
        assert_eq!(g.handle(&ev(Phase::Began, 0.0, 0.0), None), Command::Pass);
        assert!(g.can_start());
        assert_eq!(
            g.handle(&ev(Phase::Changed, -30.0, 0.008), None),
            Command::Begin { from: W }
        );
        // The move that decided it is applied at once, not lost.
        assert_eq!(
            g.take_followup(),
            Some(Command::Track {
                shown: W + 15.0,
                progress: 15.0 / W,
                neighbour: Some(2)
            })
        );
        assert_eq!(g.take_followup(), None);
        assert!(g.is_dragging());
    }

    #[test]
    fn tiny_first_events_add_up() {
        let mut g = PagerGesture::new(3, 1, W, false);
        g.handle(&ev(Phase::Began, -1.0, 0.0), None);
        assert_eq!(
            g.handle(&ev(Phase::Changed, -1.0, 0.008), None),
            Command::Pass
        );
        assert!(matches!(
            g.handle(&ev(Phase::Changed, -2.5, 0.016), None),
            Command::Begin { .. }
        ));
        let Some(Command::Track { shown, .. }) = g.take_followup() else {
            panic!("expected a track")
        };
        // The Began's own move counts with the two Changed ones: -4.5 in all, +2.25 on the strip.
        assert!((shown - (W + 2.25)).abs() < 1e-9, "{shown}");
    }

    #[test]
    fn landing_jitter_does_not_lock_the_axis() {
        // Fingers settling on the pad: (dx -1, dy 2), then the swipe proper goes sideways.
        let mut g = PagerGesture::new(3, 1, W, false);
        let mut jitter = ev(Phase::Began, -1.0, 0.0);
        jitter.dy = 2.0;
        assert_eq!(g.handle(&jitter, None), Command::Pass);
        assert!(g.can_start(), "still undecided");
        let mut more = ev(Phase::Changed, -5.0, 0.008);
        more.dy = 1.0;
        assert!(matches!(g.handle(&more, None), Command::Begin { .. }));
        assert!(g.is_dragging());
    }

    #[test]
    fn passed_events_are_reported_when_the_pager_takes_over() {
        // The page under the pointer saw the gesture's first events; the app must close its
        // scroll sequence once the pager has the swipe.
        let mut g = PagerGesture::new(3, 1, W, false);
        g.handle(&ev(Phase::Began, 0.0, 0.0), None);
        g.handle(&ev(Phase::Changed, -1.0, 0.004), None);
        assert!(matches!(
            g.handle(&ev(Phase::Changed, -6.0, 0.008), None),
            Command::Begin { .. }
        ));
        assert!(g.take_handoff());
        assert!(!g.take_handoff());
        // A swipe that starts at once hands nothing off.
        let mut g = PagerGesture::new(3, 1, W, false);
        assert!(matches!(
            g.handle(&ev(Phase::Began, -8.0, 0.0), None),
            Command::Begin { .. }
        ));
        assert!(!g.take_handoff());
    }

    #[test]
    fn undecided_gesture_that_goes_vertical_passes() {
        let mut g = PagerGesture::new(3, 1, W, false);
        g.handle(&ev(Phase::Began, 0.0, 0.0), None);
        let mut down = ev(Phase::Changed, 1.0, 0.008);
        down.dy = 12.0;
        assert_eq!(g.handle(&down, None), Command::Pass);
        assert_eq!(
            g.handle(&ev(Phase::Changed, -50.0, 0.016), None),
            Command::Pass
        );
        assert!(!g.is_dragging());
    }

    #[test]
    fn changed_without_began_starts_a_swipe() {
        // The Began went elsewhere (or never came): the first sideways movement starts it.
        let mut g = PagerGesture::new(3, 1, W, false);
        assert_eq!(
            g.handle(&ev(Phase::Changed, -20.0, 0.0), None),
            Command::Begin { from: W }
        );
        assert!(matches!(g.take_followup(), Some(Command::Track { .. })));
        assert!(matches!(
            g.handle(&ev(Phase::Changed, -20.0, 0.008), None),
            Command::Track { .. }
        ));
        assert!(matches!(
            g.handle(&ev(Phase::Ended, 0.0, 0.016), None),
            Command::Settle { .. }
        ));
    }

    #[test]
    fn swipe_during_a_previous_ones_momentum_starts() {
        let mut g = PagerGesture::new(3, 1, W, false);
        drag(&mut g, -40.0, 8);
        g.handle(&ev(Phase::Ended, 0.0, 0.07), None);
        // The momentum has not ended when the fingers land again, with no Began seen.
        assert!(matches!(
            g.handle(&ev(Phase::Changed, 30.0, 0.1), None),
            Command::Begin { .. }
        ));
    }

    #[test]
    fn a_vertical_gesture_does_not_block_the_next_sideways_one() {
        let mut g = PagerGesture::new(3, 1, W, false);
        let mut down = ev(Phase::Began, 0.0, 0.0);
        down.dy = 10.0;
        g.handle(&down, None);
        assert_eq!(g.handle(&ev(Phase::Ended, 0.0, 0.01), None), Command::Pass);
        assert!(g.can_start());
        assert!(matches!(
            g.handle(&ev(Phase::Changed, -20.0, 0.1), None),
            Command::Begin { .. }
        ));
    }

    #[test]
    fn grab_mid_spring_without_began_adopts_too() {
        let mut g = PagerGesture::new(3, 1, W, false);
        let Command::Begin { from } = g.handle(&ev(Phase::Changed, -20.0, 0.0), Some(300.0)) else {
            panic!("expected a begin")
        };
        assert_eq!(from, 300.0);
    }

    #[test]
    fn momentum_after_release_is_swallowed() {
        let mut g = PagerGesture::new(3, 1, W, false);
        drag(&mut g, -40.0, 8);
        assert!(matches!(
            g.handle(&ev(Phase::Ended, 0.0, 0.07), None),
            Command::Settle { .. }
        ));
        let selected = g.selected();
        assert_eq!(
            g.handle(&momentum(Phase::Began, -30.0), None),
            Command::Swallow
        );
        assert_eq!(
            g.handle(&momentum(Phase::Changed, -30.0), None),
            Command::Swallow
        );
        assert_eq!(
            g.handle(&momentum(Phase::Ended, 0.0), None),
            Command::Swallow
        );
        assert_eq!(g.selected(), selected);
        // Someone else's momentum (a list's fling) is not ours.
        assert_eq!(
            g.handle(&momentum(Phase::Changed, -30.0), None),
            Command::Pass
        );
    }

    #[test]
    fn grab_mid_spring_adopts_presentation_offset() {
        let mut g = PagerGesture::new(3, 1, W, false);
        for presented in [300.0, 600.0, -40.0] {
            let Command::Begin { from } = g.handle(&ev(Phase::Began, -6.0, 0.0), Some(presented))
            else {
                panic!("expected a begin")
            };
            assert_eq!(from, inverse_rubber_band(presented, 2.0 * W));
            // The first track shows the presented offset plus only this event's own move.
            let Command::Track { shown, .. } = g.handle(&ev(Phase::Changed, -2.0, 0.008), None)
            else {
                panic!("expected a track")
            };
            assert!(
                (shown - presented).abs() <= 1.0 + 1.0,
                "{presented} -> {shown}"
            );
            g.handle(&ev(Phase::Cancelled, 0.0, 0.01), None);
        }
    }

    #[test]
    fn grab_beyond_the_rubber_band_does_not_jump() {
        // The strip was sliding toward a page that no longer exists: 268 points past the last
        // page, further than the band ever shows. The grab keeps it there and eases back.
        let upper = 2.0 * W;
        let presented = upper + 268.0;
        let mut g = PagerGesture::new(3, 2, W, false);
        let Command::Begin { from } = g.handle(&ev(Phase::Began, -6.0, 0.0), Some(presented))
        else {
            panic!("expected a begin")
        };
        assert!(from.is_finite());
        assert!((g.shown_offset() - presented).abs() < 1e-9);
        let mut last = presented;
        for i in 1..400 {
            let Command::Track { shown, .. } =
                g.handle(&ev(Phase::Changed, -2.0, i as f64 * 0.008), None)
            else {
                panic!("expected a track")
            };
            // It eases back toward the band (the finger adds at most its own point), never in a jump.
            assert!(
                shown <= last + 1.0 && last - shown <= 2.0,
                "{i}: {last} -> {shown}"
            );
            last = shown;
        }
        assert!(
            (last - rubber_band(g.raw, upper)).abs() < 1e-6,
            "eased back to the band: {last}"
        );
        assert!(last <= upper + RUBBER_MAX + 1.0);
    }

    #[test]
    fn leading_pull_on_first_page() {
        let mut g = PagerGesture::new(3, 0, W, false);
        g.set_leading(true);
        assert_eq!(
            drag(&mut g, 20.0, 5),
            Command::LeadingPull { distance: 100.0 }
        );
        let Command::LeadingRelease { distance, velocity } =
            g.handle(&ev(Phase::Ended, 0.0, 0.05), None)
        else {
            panic!("expected a release")
        };
        assert_eq!(distance, 100.0);
        assert!(velocity > 0.0, "toward open");
        assert_eq!(g.selected(), 0);
    }

    #[test]
    fn trailing_overscroll_adds_space_past_40_percent() {
        let mut g = PagerGesture::new(2, 1, W, false);
        // 0.4 * 260 = 104 pt shown needs about 1000 pt raw past the end.
        drag(&mut g, -100.0, 30);
        assert_eq!(
            g.handle(&ev(Phase::Ended, 0.0, 0.5), None),
            Command::AddSpace
        );
        assert_eq!(g.selected(), 1);
    }

    #[test]
    fn trailing_overscroll_under_40_percent_settles_back() {
        let mut g = PagerGesture::new(2, 1, W, false);
        drag(&mut g, -20.0, 5);
        let Command::Settle { to, from, .. } = g.handle(&ev(Phase::Ended, 0.0, 0.5), None) else {
            panic!("expected a settle")
        };
        assert_eq!(to, 1);
        assert!(from > W && from < W + ADD_SPACE_FRACTION * W);
    }

    #[test]
    fn natural_scroll_flips_direction() {
        let mut g = PagerGesture::new(3, 1, W, true);
        let Command::Track { neighbour, .. } = drag(&mut g, -40.0, 1) else {
            panic!("expected a track")
        };
        assert_eq!(neighbour, Some(0));
    }

    #[test]
    fn mouse_wheel_steps_one_page() {
        let mut g = PagerGesture::new(3, 1, W, false);
        let mut notch = ev(Phase::None, -3.0, 0.0);
        notch.precise = false;
        assert_eq!(g.handle(&notch, None), Command::WheelStep(1));
        notch.time = 0.1;
        assert_eq!(g.handle(&notch, None), Command::Swallow, "cooldown");
        notch.time = 0.5;
        notch.dx = 3.0;
        assert_eq!(g.handle(&notch, None), Command::WheelStep(-1));
        notch.dy = 9.0;
        notch.time = 1.0;
        assert_eq!(
            g.handle(&notch, None),
            Command::Pass,
            "vertical wheel scrolls the list"
        );
    }

    #[test]
    fn single_page_rubber_bands_both_ends() {
        let mut g = PagerGesture::new(1, 0, W, false);
        assert_eq!(
            g.handle(&ev(Phase::Began, -4.0, 0.0), None),
            Command::Pass,
            "nothing to page to"
        );
        g.set_leading(true);
        let mut g2 = PagerGesture::new(1, 0, W, false);
        g2.set_leading(false);
        assert_eq!(g2.handle(&ev(Phase::Began, -4.0, 0.0), None), Command::Pass);
        // With a Library to pull, one page drags: right rubber-bands, left pulls the Library.
        let Command::Track {
            shown, neighbour, ..
        } = drag(&mut g, -40.0, 3)
        else {
            panic!("expected a track")
        };
        assert!(shown > 0.0 && shown < 60.0);
        assert_eq!(neighbour, None);
        let mut g3 = PagerGesture::new(2, 0, W, false);
        let Command::Track {
            shown, neighbour, ..
        } = drag(&mut g3, 40.0, 3)
        else {
            panic!("expected a track")
        };
        assert!(
            shown < 0.0 && shown > -60.0,
            "no Library: the first page rubber-bands"
        );
        assert_eq!(neighbour, None);
    }
}
