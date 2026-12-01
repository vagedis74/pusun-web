//! Built-in tennis drill library. Each drill is a Vary Speed drill: grid points 1..=28
//! (rows of seven, short to deep; column 1 is the far left, which the app's help treats
//! as the backhand side of a right-hander) with per-point aim, height, speed, interval and spin.

use crate::protocol::{DrillPause, DrillPoint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Beginner,
    Intermediate,
    Advanced,
}

impl Level {
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Level::Beginner => ("Beginner", "Beginner"),
            Level::Intermediate => ("Intermediate", "Gevorderd"),
            Level::Advanced => ("Advanced", "Expert"),
        }
    }
}

/// One ball of a drill, as a change from the grid point's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ball {
    point: u8,
    /// Height (`ud`); `None` keeps the default 2000.
    height: Option<u16>,
    /// Added to the point's default speed (98, 106, 114 or 122 by row).
    speed: i8,
    /// Seconds × 10 until the next ball.
    interval: u8,
    /// −6..=+6; negative is backspin.
    spin: i8,
    /// Ball speed as the app shows it (km/h); 0 plays it at [`DRILL_KMH`] like every other
    /// drill ball. Set with [`Ball::kmh`] by drills written with their own speeds.
    kmh: u8,
}

impl Ball {
    /// This ball at its own speed (km/h as the app shows it) instead of [`DRILL_KMH`].
    pub(crate) const fn kmh(self, kmh: u8) -> Ball {
        Ball { kmh, ..self }
    }
}

const fn ball(point: u8, interval: u8) -> Ball {
    Ball { point, height: None, speed: 0, interval, spin: 0, kmh: 0 }
}

pub(crate) const fn shaped(point: u8, height: u16, speed: i8, interval: u8, spin: i8) -> Ball {
    Ball { point, height: Some(height), speed, interval, spin, kmh: 0 }
}

/// A spot on the court in metres, as seen by the players facing the net: `x` from the
/// centre line (negative is left; doubles sidelines at ±5.49), `y` from the net (baseline
/// at 11.89). For the machine, `y` is measured from the net into the far half.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
}

pub(crate) const fn at(x: f32, y: f32) -> Spot {
    Spot { x, y }
}

/// Centre of the far baseline, about 1 m behind it. The grid's aim values assume this
/// spot: moved sideways, every ball lands off target.
pub const MACHINE: Spot = at(0.0, 12.9);

const HALF_LENGTH: f32 = 11.885;
const HALF_DOUBLES: f32 = 5.485;
const HALF_SINGLES: f32 = 4.115;
const SERVICE: f32 = 6.4;

/// The court seen from above, machine side at the top, as an SVG document.
pub fn court_svg(d: &Drill, dutch: bool) -> String {
    let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        format!(r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"/>"#)
    };
    let mut s = format!(
        r##"<svg class="court" viewBox="-7 -15 14 30" role="img" xmlns="http://www.w3.org/2000/svg"><rect x="-7" y="-15" width="14" height="30" rx=".4" fill="#2f6e3f"/><g stroke="#fff" stroke-width=".1" fill="none"><rect x="{}" y="{}" width="{}" height="{}"/>"##,
        -HALF_DOUBLES, -HALF_LENGTH, 2.0 * HALF_DOUBLES, 2.0 * HALF_LENGTH
    );
    for x in [-HALF_SINGLES, HALF_SINGLES] {
        s += &line(x, -HALF_LENGTH, x, HALF_LENGTH);
    }
    for y in [-SERVICE, SERVICE] {
        s += &line(-HALF_SINGLES, y, HALF_SINGLES, y);
    }
    s += &line(0.0, -SERVICE, 0.0, SERVICE);
    s += &line(0.0, -HALF_LENGTH, 0.0, -HALF_LENGTH + 0.3);
    s += &line(0.0, HALF_LENGTH, 0.0, HALF_LENGTH - 0.3);
    s += r##"</g><line x1="-6.2" y1="0" x2="6.2" y2="0" stroke="#ddd" stroke-width=".2" stroke-dasharray=".25 .15"/>"##;
    let m = d.machine;
    s += &format!(
        r##"<rect x="{}" y="{}" width="1.4" height="1" rx=".15" fill="#e67e22" stroke="#000" stroke-width=".08"/>"##,
        m.x - 0.7,
        -m.y - 0.5
    );
    s += &ball_path(d);
    let timing = Timing::of(d);
    let who = receivers(d);
    let shots = shots(d);
    s += &return_path(&timing, &who, &shots, dutch);
    for (i, p) in d.players.iter().enumerate() {
        let fill = PLAYER_COLOURS[i.min(PLAYER_COLOURS.len() - 1)];
        // Keyframes (time, spot): start, then for each of this player's balls run from
        // where they last hit to where they hit this one, and back to the start at the end.
        let mut keys = vec![(0.0, *p)];
        let mut here = *p;
        let mut free = 0.0f32;
        for j in (0..d.balls.len()).filter(|j| who[*j] == i) {
            let hit_at = timing.starts[j] + FLIGHT;
            let depart = (free + 0.15).min(hit_at - 0.4).max(keys.last().unwrap().0 + 0.01);
            let spot = shots[j].hit;
            keys.push((depart, here));
            keys.push((hit_at.max(depart + 0.01), spot));
            here = spot;
            free = hit_at;
        }
        let home = timing.total - LOOP_REST + 0.3;
        let last_t = keys.last().unwrap().0;
        keys.push((home.max(last_t + 0.01), here));
        keys.push(((timing.total - 0.2).max(home + 0.01), *p));
        keys.push((timing.total, *p));
        let values: Vec<String> = keys.iter().map(|(_, q)| format!("{} {}", q.x, q.y)).collect();
        let times: Vec<String> =
            keys.iter().map(|(t, _)| format!("{:.4}", (t / timing.total).clamp(0.0, 1.0))).collect();
        s += &format!(
            r##"<g transform="translate({x} {y})"><animateTransform attributeName="transform" type="translate" dur="{dur}s" repeatCount="indefinite" values="{values}" keyTimes="{times}"/><circle r=".6" fill="{fill}" stroke="#fff" stroke-width=".08"/><text font-size=".8" font-family="system-ui,sans-serif" font-weight="700" fill="#fff" text-anchor="middle" dominant-baseline="central">{n}</text></g>"##,
            x = p.x,
            y = p.y,
            dur = timing.total,
            values = values.join(";"),
            times = times.join(";"),
            n = i + 1
        );
    }
    s + "</svg>"
}

/// Where a grid point (1..=28) lands, roughly: seven columns across the singles court,
/// four rows from short to deep. Only for the drawing; the machine aims by its own values.
fn landing(point: u8) -> Spot {
    const DEPTHS: [f32; 4] = [3.0, 5.5, 8.0, 10.5];
    let i = point.clamp(1, 28) - 1;
    at((i % 7) as f32 * 1.2 - 3.6, DEPTHS[(i / 7) as usize])
}

/// Marker colours of player 1 and player 2.
pub const PLAYER_COLOURS: [&str; 2] = ["#2b6cb0", "#b7791f"];

/// Which player (index into `players`) each ball is for: as listed in the drill, if it is;
/// otherwise in singles always the one player;
/// in doubles the player starting on the side the ball lands, and a ball through the middle
/// goes to whoever had the ball before (the first ball to player 1).
fn receivers(d: &Drill) -> Vec<usize> {
    if !d.receivers.is_empty() {
        return d.receivers.to_vec();
    }
    let mut prev = 0;
    d.balls
        .iter()
        .map(|b| {
            let x = landing(b.point).x;
            if d.players.len() > 1 && x.abs() > 0.1 {
                prev = d
                    .players
                    .iter()
                    .position(|p| p.x.signum() == x.signum())
                    .unwrap_or(prev);
            }
            prev
        })
        .collect()
}

/// Seconds of animation per second of drill interval.
const ANIMATION_PACE: f32 = 0.6;
/// Flight time of the yellow ball from the machine to where it lands.
const FLIGHT: f32 = 0.7;
/// Rest at the end of each loop, so the order restarts visibly.
const LOOP_REST: f32 = 1.5;

/// Animated yellow balls flying from the machine to each landing spot in play order, each
/// leaving a numbered mark, looping forever.
struct Timing {
    /// When the machine fires each ball, in seconds of animation.
    starts: Vec<f32>,
    /// Length of one loop.
    total: f32,
}

impl Timing {
    fn of(d: &Drill) -> Timing {
        let gap = |b: &Ball| (b.interval as f32 / 10.0 * ANIMATION_PACE).max(FLIGHT + 0.3);
        let starts: Vec<f32> = d
            .balls
            .iter()
            .scan(0.0, |t, b| {
                let start = *t;
                *t += gap(b);
                Some(start)
            })
            .collect();
        let last = d.balls.last().map_or(0.0, gap);
        let total = starts.last().copied().unwrap_or(0.0) + last + LOOP_REST;
        Timing { starts, total }
    }
}

/// How a ball is played. Drills may list these per ball; [`Stroke::Groundstroke`] and
/// [`Stroke::Volley`] become forehand or backhand by where the ball comes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    Groundstroke,
    Forehand,
    /// Not used by the library yet; there for drills that need to force it.
    #[allow(dead_code)]
    Backhand,
    Volley,
    SwingVolley,
    Smash,
}

/// What the animation shows for one ball: where it is hit, with which stroke, and where to.
struct Shot {
    hit: Spot,
    /// English and Dutch name of the stroke.
    name: (&'static str, &'static str),
    /// Where to play it, in the far half (`y` negative, as drawn).
    target: Spot,
}

/// Works out each ball's shot. Low, firm balls are volleyed near the net; high balls are
/// smashed (lobs) or taken out of the air (floaters, shoulder-high balls) in front of where
/// they would land; the rest are played after the bounce, behind it. Forehand or backhand
/// assumes right-handers: a player on the left half takes balls up to the middle on the
/// forehand, a player on the right half takes the middle on the backhand. Every shot goes
/// crosscourt, deep from the baseline and angled from the net.
fn shots(d: &Drill) -> Vec<Shot> {
    let who = receivers(d);
    d.balls
        .iter()
        .enumerate()
        .map(|(j, b)| {
            let l = landing(b.point);
            let height = b.height.unwrap_or(2000);
            let kind = d.strokes.get(j).copied().unwrap_or(if height <= 1600 && b.speed > 0 {
                Stroke::Volley
            } else if height >= 3500 {
                Stroke::Smash
            } else if height >= 2500 {
                Stroke::SwingVolley
            } else {
                Stroke::Groundstroke
            });
            let (y, depth) = match kind {
                Stroke::Volley => (2.5, -7.0),
                Stroke::Smash | Stroke::SwingVolley => ((l.y - 2.0).max(2.0), -8.0),
                _ => ((l.y + 2.5).min(12.5), -10.0),
            };
            let y = match d.hit_depths.get(j) {
                Some(&depth) if depth > 0.0 => depth,
                _ => y,
            };
            let hit = at(l.x, y);
            let start = d.players.get(who[j]).copied().unwrap_or(MACHINE);
            let backhand_below = if start.x < -1.0 { -1.8 } else if start.x > 1.0 { 1.8 } else { -0.6 };
            let backhand = hit.x < backhand_below;
            let name = match kind {
                Stroke::Forehand => ("Forehand", "Forehand"),
                Stroke::Backhand => ("Backhand", "Backhand"),
                Stroke::Groundstroke if backhand => ("Backhand", "Backhand"),
                Stroke::Groundstroke => ("Forehand", "Forehand"),
                Stroke::Volley if backhand => ("Backhand volley", "Backhandvolley"),
                Stroke::Volley => ("Forehand volley", "Forehandvolley"),
                Stroke::SwingVolley => ("Swing volley", "Swingvolley"),
                Stroke::Smash => ("Smash", "Smash"),
            };
            let side = if hit.x.abs() > 0.5 { hit.x.signum() } else if start.x.abs() > 0.5 { start.x.signum() } else { 1.0 };
            Shot { hit, name, target: at(-side * 3.0, depth) }
        })
        .collect()
}

/// Seconds the return line and the stroke name stay up after the hit.
const RETURN_SHOWN: f32 = 1.4;
/// Flight time of the return.
const RETURN_FLIGHT: f32 = 0.6;

/// For each ball, once it is hit: the stroke's name under the player and a ball in the
/// player's colour flying along a dashed line to where it should go.
fn return_path(timing: &Timing, who: &[usize], shots: &[Shot], dutch: bool) -> String {
    let total = timing.total;
    let k = |t: f32| format!("{:.4}", (t / total).clamp(0.0, 1.0));
    let mut s = String::new();
    for (j, shot) in shots.iter().enumerate() {
        let colour = PLAYER_COLOURS[who[j].min(PLAYER_COLOURS.len() - 1)];
        let hit_at = timing.starts[j] + FLIGHT;
        let (h, t) = (shot.hit, shot.target);
        let show = format!(
            r##"<animate attributeName="opacity" dur="{total}s" repeatCount="indefinite" values="0;0;1;1;0;0" keyTimes="0;{};{};{};{};1"/>"##,
            k(hit_at - 0.25),
            k(hit_at - 0.24),
            k(hit_at + RETURN_SHOWN),
            k(hit_at + RETURN_SHOWN + 0.01)
        );
        s += &format!(
            r##"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{colour}" stroke-width=".14" stroke-dasharray=".35 .2" opacity="0">{show}</line>"##,
            h.x, h.y, t.x, t.y
        );
        s += &format!(
            r##"<circle r=".26" fill="{colour}" stroke="#fff" stroke-width=".06" opacity="0" cx="{hx}" cy="{hy}"><animate attributeName="cx" dur="{total}s" repeatCount="indefinite" values="{hx};{hx};{tx};{tx}" keyTimes="0;{a};{b};1"/><animate attributeName="cy" dur="{total}s" repeatCount="indefinite" values="{hy};{hy};{ty};{ty}" keyTimes="0;{a};{b};1"/>{show}</circle>"##,
            hx = h.x,
            hy = h.y,
            tx = t.x,
            ty = t.y,
            a = k(hit_at),
            b = k(hit_at + RETURN_FLIGHT),
        );
        s += &format!(
            r##"<text x="{}" y="{}" font-size="1.05" font-family="system-ui,sans-serif" font-weight="700" fill="#fff" stroke="#000" stroke-width=".24" paint-order="stroke" text-anchor="middle" opacity="0">{}{show}</text>"##,
            // Kept clear of the edges: the longest name ("Backhandvolley") is about 8.5 wide.
            h.x.clamp(-2.6, 2.6),
            (h.y + 1.5).min(14.4),
            if dutch { shot.name.1 } else { shot.name.0 }
        );
    }
    s
}

fn ball_path(d: &Drill) -> String {
    let Timing { starts, total } = Timing::of(d);
    let k = |t: f32| format!("{:.4}", (t / total).clamp(0.0, 1.0));
    let eps = 0.01;
    let (mx, my) = (d.machine.x, -d.machine.y);
    let mut s = String::new();
    for (i, ((b, &start), &who)) in d.balls.iter().zip(&starts).zip(&receivers(d)).enumerate() {
        let l = landing(b.point);
        let ring = PLAYER_COLOURS[who.min(PLAYER_COLOURS.len() - 1)];
        let land = start + FLIGHT;
        let (a, b_, c, e) = (k(start), k(land), k(land + 0.35), k(land + eps));
        s += &format!(
            r##"<g opacity="0"><animate attributeName="opacity" dur="{total}s" repeatCount="indefinite" values="0;0;1;1" keyTimes="0;{b_};{e};1"/><circle cx="{x}" cy="{y}" r=".42" fill="#f4e04d" stroke="{ring}" stroke-width=".14"/><text x="{x}" y="{y}" font-size=".55" font-family="system-ui,sans-serif" font-weight="700" fill="#000" text-anchor="middle" dominant-baseline="central">{n}</text></g>"##,
            x = l.x,
            y = l.y,
            n = i + 1
        );
        s += &format!(
            r##"<circle r=".3" fill="#ffeb3b" stroke="#000" stroke-width=".05" opacity="0" cx="{mx}" cy="{my}"><animate attributeName="cx" dur="{total}s" repeatCount="indefinite" values="{mx};{mx};{x};{x}" keyTimes="0;{a};{b_};1"/><animate attributeName="cy" dur="{total}s" repeatCount="indefinite" values="{my};{my};{y};{y}" keyTimes="0;{a};{b_};1"/><animate attributeName="opacity" dur="{total}s" repeatCount="indefinite" values="0;0;1;1;0;0" keyTimes="0;{a};{a2};{b_};{c};1"/></circle>"##,
            x = l.x,
            y = l.y,
            a2 = k(start + eps),
        );
    }
    s
}

/// Difficulty 1..=5. Each drill is written at [`NORMAL`]; every step up feeds the
/// next ball 0.5 s sooner, every step down later. Speed never changes with difficulty.
pub const DIFFICULTIES: [(u8, &str, &str); 5] = [
    (1, "Very easy", "Heel makkelijk"),
    (2, "Easy", "Makkelijk"),
    (3, "Normal", "Normaal"),
    (4, "Hard", "Moeilijk"),
    (5, "Very hard", "Heel moeilijk"),
];
pub const NORMAL: u8 = 3;
/// Interval change per difficulty step, in tenths of a second.
const INTERVAL_STEP: i16 = 5;
/// Ball speed of every drill ball, as the app shows it (km/h); the machine value is 30 more.
/// It is the same at every difficulty, so difficulty only changes the gap between balls.
/// A drill written with its own speeds sets them per ball ([`Ball::kmh`]).
pub const DRILL_KMH: u8 = 100;

/// A drill. Library drills borrow `'static` data; a generated one borrows from its owner
/// (see `builder::Generated`).
pub struct Drill<'a> {
    pub key: &'static str,
    pub name: (&'static str, &'static str),
    pub description: (&'static str, &'static str),
    pub level: Level,
    /// Written for two players on one side of the net.
    pub doubles: bool,
    pub pause: DrillPause,
    pub(crate) balls: &'a [Ball],
    /// Where to put the machine on the far side.
    pub machine: Spot,
    /// Where each player starts: the player who gets the first ball, then the partner.
    pub players: &'a [Spot],
    /// Which player (index into `players`) takes each ball; empty to work it out from
    /// where the balls land (see [`receivers`]).
    pub(crate) receivers: &'a [usize],
    /// The stroke for each ball; empty to work it out from each ball's height and speed
    /// and where it lands (see [`shots`]).
    pub(crate) strokes: &'a [Stroke],
    /// How far from the net each ball is hit, in metres; empty, or 0.0 for a ball, to work
    /// it out from the stroke (see [`shots`]).
    pub(crate) hit_depths: &'a [f32],
}

impl Drill<'_> {
    /// Play order as grid points.
    pub fn points(&self) -> Vec<u8> {
        self.balls.iter().map(|b| b.point).collect()
    }

    /// Settings for each point the drill uses at `difficulty` (1..=5), clamped to the machine's ranges.
    pub fn params_at(&self, difficulty: u8) -> Vec<(u8, DrillPoint)> {
        let step = difficulty.clamp(1, 5) as i16 - NORMAL as i16;
        let defaults = DrillPoint::defaults();
        self.balls
            .iter()
            .map(|b| {
                let d = defaults[(b.point - 1) as usize];
                let p = DrillPoint {
                    lr: d.lr,
                    ud: b.height.unwrap_or(d.ud),
                    speed: if b.kmh > 0 { b.kmh } else { DRILL_KMH } + 30,
                    interval: (b.interval as i16 - INTERVAL_STEP * step).max(0) as u8,
                    spin: (50 + 5 * b.spin as i16) as u8,
                };
                (b.point, p.clamped())
            })
            .collect()
    }
}

/// Shortest and longest gap between balls in `params`, in tenths of a second.
pub fn interval_range(params: &[(u8, DrillPoint)]) -> (u8, u8) {
    let it = params.iter().map(|(_, p)| p.interval);
    (it.clone().min().unwrap_or(0), it.max().unwrap_or(0))
}

pub const LIBRARY: &[Drill<'static>] = &[
    Drill {
        key: "warmup",
        name: ("Warm-up rally", "Warming-up rally"),
        description: (
            "Calm balls just left and right of centre. Find your rhythm on both sides before anything faster.",
            "Rustige ballen net links en rechts van het midden. Vind je ritme aan beide kanten voordat het sneller gaat.",
        ),
        level: Level::Beginner,
        doubles: false,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[ball(17, 50), ball(19, 50)],
    },
    Drill {
        key: "deep",
        name: ("Deep consistency", "Diep en constant"),
        description: (
            "Deep balls with light topspin to both halves of the baseline. Aim every reply deep crosscourt.",
            "Diepe ballen met lichte topspin naar beide helften van de achterlijn. Speel elke bal diep cross terug.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(23, 2000, 0, 40, 2), shaped(27, 2000, 0, 40, 2)],
    },
    Drill {
        key: "corners",
        name: ("Corner to corner", "Hoek naar hoek"),
        description: (
            "Deep balls to both corners. Recover to the centre mark after every shot.",
            "Diepe ballen naar beide hoeken. Herstel na elke slag naar het midden.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(22, 2000, 0, 35, 1), shaped(28, 2000, 0, 35, 1)],
    },
    Drill {
        key: "runaround",
        name: ("Run-around forehand", "Rondlopen voor de forehand"),
        description: (
            "Two balls to the left of centre, then one wide right. Right-handers: run around the backhand for inside-out forehands, then chase the wide forehand.",
            "Twee ballen links van het midden, dan één wijd rechts. Rechtshandigen: loop om de backhand heen voor inside-out forehands en haal dan de wijde forehand.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[Stroke::Forehand, Stroke::Forehand, Stroke::Forehand],
        hit_depths: &[],
        balls: &[ball(24, 45), ball(24, 45), ball(28, 45)],
    },
    Drill {
        key: "approach",
        name: ("Approach and volley", "Aanvallen en volleren"),
        description: (
            "A short sliced ball to approach on, then two firm, low balls to volley left and right. A long pause gives time to get back to the baseline.",
            "Een korte slice om op aan te vallen, dan twee stevige, lage ballen om links en rechts te volleren. Een lange pauze geeft tijd om terug te gaan naar de achterlijn.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::Long,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(4, 2000, 0, 50, -3), shaped(16, 1500, 10, 30, 0), shaped(20, 1500, 10, 30, 0)],
    },
    Drill {
        key: "firststrike",
        name: ("First strike", "Eerste klap"),
        description: (
            "Start on the baseline and work your way in. A deep ball in the middle: hit it early to a corner. A shorter, slower ball to the forehand: step in and go for the winner. A floater in the middle: take it out of the air with a swing volley. A short lob: smash it away. A long pause gives time to walk back.",
            "Begin op de achterlijn en werk naar voren. Een diepe bal in het midden: neem hem vroeg en speel hem naar een hoek. Een kortere, tragere bal op de forehand: stap in en ga voor de winner. Een zwevende bal in het midden: sla hem uit de lucht met een swing volley. Een korte lob: smash hem weg. Een lange pauze geeft tijd om terug te lopen.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::Long,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(25, 2000, 0, 40, 1),
            shaped(13, 2000, -4, 35, 0),
            shaped(18, 2800, -6, 35, 0),
            shaped(11, 4000, -6, 50, 0),
        ],
    },
    Drill {
        key: "janny",
        name: ("Janny drill", "Janny-drill"),
        description: (
            "Play close to the net. A very short ball on the left: run in and play it before it bounces twice, then volley the next ball on the left right at the net. Then the same on the right: a very short ball, followed by a volley close to the net.",
            "Speel dicht bij het net. Een heel korte bal links: ren erop af en speel hem voordat hij twee keer stuit, volleer dan de volgende bal links vlak bij het net. Daarna hetzelfde rechts: een heel korte bal, gevolgd door een volley dicht op het net.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 6.4)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(2, 1500, -20, 30, -3),
            shaped(9, 1500, 5, 35, 0),
            shaped(6, 1500, -20, 30, -3),
            shaped(13, 1500, 5, 35, 0),
        ],
    },
    Drill {
        key: "lobsmash",
        name: ("Lob and smash", "Lob en smash"),
        description: (
            "High, slow lobs left and right of centre. Stand near the net, turn sideways and smash.",
            "Hoge, langzame lobs links en rechts van het midden. Sta dicht bij het net, draai zijwaarts en smash.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 3.0)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(10, 4000, -6, 60, 0), shaped(12, 4000, -6, 60, 0)],
    },
    Drill {
        key: "topspin",
        name: ("Heavy topspin defence", "Verdedigen tegen topspin"),
        description: (
            "High, deep balls with heavy topspin to left, centre and right. Hold your ground and take the ball before it climbs out of reach.",
            "Hoge, diepe ballen met veel topspin naar links, midden en rechts. Blijf staan en neem de bal voordat hij te hoog opspringt.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 13.0)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(22, 2600, 0, 45, 5), shaped(25, 2600, 0, 45, 5), shaped(28, 2600, 0, 45, 5)],
    },
    Drill {
        key: "slice",
        name: ("Low slice handling", "Lage slice verwerken"),
        description: (
            "Low, skidding backspin balls to mid-court left and right. Bend your knees and lift the ball over the net.",
            "Lage, doorschietende ballen met backspin naar het midden van de baan, links en rechts. Buig door je knieën en til de bal over het net.",
        ),
        level: Level::Intermediate,
        doubles: false,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(9, 1600, 0, 45, -4), shaped(13, 1600, 0, 45, -4)],
    },
    Drill {
        key: "figure8",
        name: ("Figure of eight", "Achtje"),
        description: (
            "Deep left, short centre, deep right, short centre. Train moving forward and back as well as side to side.",
            "Diep links, kort midden, diep rechts, kort midden. Train naar voren en naar achteren, en van links naar rechts.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[ball(22, 40), ball(4, 40), ball(28, 40), ball(4, 40)],
    },
    Drill {
        key: "pressure",
        name: ("Pressure feed", "Onder druk"),
        description: (
            "Six faster balls all over the court, then a long pause. Play every ball back deep, however you get there.",
            "Zes snellere ballen over de hele baan, dan een lange pauze. Speel elke bal diep terug, hoe je er ook komt.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::Long,
        machine: MACHINE,
        players: &[at(0.0, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(22, 2000, 5, 30, 1),
            shaped(26, 2000, 5, 30, 1),
            shaped(17, 2000, 5, 30, 1),
            shaped(28, 2000, 5, 30, 1),
            shaped(24, 2000, 5, 30, 1),
            shaped(20, 2000, 5, 30, 1),
        ],
    },
    // Doubles: two players on the receiving side. Left and right are the halves of the court.
    Drill {
        key: "doubleswarmup",
        name: ("Doubles warm-up", "Warming-up dubbelspel"),
        description: (
            "Both players on the baseline, one per half. Calm, slower balls alternate to the left and right player, each to the middle of their half. Rally them back easily to find your rhythm.",
            "Beide spelers op de achterlijn, één per helft. Rustige, langzamere ballen wisselen naar de linker- en rechterspeler, elk naar het midden van zijn helft. Speel ze ontspannen terug om in je ritme te komen.",
        ),
        level: Level::Beginner,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(-2.7, 12.5), at(2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(16, 2000, -6, 50, 0), shaped(20, 2000, -6, 50, 0)],
    },
    Drill {
        key: "middle",
        name: ("Down the middle", "Door het midden"),
        description: (
            "Both players on the baseline. Calm balls through the middle. Call who takes each one; usually the player with the forehand in the middle.",
            "Beide spelers op de achterlijn. Rustige ballen door het midden. Roep wie hem neemt; meestal de speler met de forehand in het midden.",
        ),
        level: Level::Beginner,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(-2.7, 12.5), at(2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[ball(25, 50), ball(18, 50)],
    },
    Drill {
        key: "crosscourt",
        name: ("Crosscourt pair", "Cross met z’n tweeën"),
        description: (
            "Both players on the baseline, one per half. Deep balls alternate right and left; each player drives their ball back crosscourt, as on a return of serve.",
            "Beide spelers op de achterlijn, één per helft. Diepe ballen wisselen rechts en links; elke speler slaat zijn bal cross terug, zoals bij een return.",
        ),
        level: Level::Intermediate,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(2.7, 12.5), at(-2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(27, 2000, 0, 40, 1), shaped(23, 2000, 0, 40, 1)],
    },
    Drill {
        key: "oneupback",
        name: ("One up, one back", "Eén voor, één achter"),
        description: (
            "Baseline player on the right, net player on the left. A deep ball for the baseline player, then a firm, low ball for the net player to volley. Swap sides after each set.",
            "Achterspeler rechts, netspeler links. Een diepe bal voor de achterspeler, dan een stevige, lage bal voor de netspeler om te volleren. Wissel na elke serie van kant.",
        ),
        level: Level::Intermediate,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(2.7, 12.5), at(-2.7, 3.0)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(27, 2000, 0, 35, 1), shaped(16, 1500, 10, 40, 0)],
    },
    Drill {
        key: "poach",
        name: ("Poach and cover", "Onderscheppen en dekken"),
        description: (
            "Net player starts on the left and crosses to poach a firm ball through the middle. The partner switches behind them and covers the deep ball to the left that follows.",
            "De netspeler begint links en steekt over om een stevige bal door het midden te onderscheppen. De partner wisselt erachter langs en dekt de diepe bal naar links die volgt.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(-2.7, 3.0), at(2.7, 12.5)],
        receivers: &[0, 1],
        strokes: &[],
        hit_depths: &[],
        balls: &[shaped(18, 1500, 10, 40, 0), shaped(22, 2000, 0, 45, 1)],
    },
    Drill {
        key: "netpair",
        name: ("Both at the net", "Samen aan het net"),
        description: (
            "Both players at the net. Fast, low balls left, middle, right, middle. Keep the volleys low and agree who takes the middle ball.",
            "Beide spelers aan het net. Snelle, lage ballen links, midden, rechts, midden. Houd de volleys laag en spreek af wie de middelste bal neemt.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(-2.7, 3.0), at(2.7, 3.0)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(16, 1500, 10, 25, 0),
            shaped(18, 1500, 10, 25, 0),
            shaped(20, 1500, 10, 25, 0),
            shaped(18, 1500, 10, 25, 0),
        ],
    },
    Drill {
        key: "turbo",
        name: ("Turbo doubles", "Turbo dubbel"),
        description: (
            "Both players start on the baseline, one per half. The right player gets a deep forehand, sprints in to volley a low or normal ball on the right about 1 m from the net, then backpedals to 2–3 m from the net for a smash. Then the left player gets the same three balls on the left.",
            "Beide spelers beginnen op de achterlijn, één per helft. De rechterspeler krijgt een diepe forehand, sprint naar voren voor een lage of normale volley rechts, ongeveer een meter achter het net, en loopt dan achteruit terug tot 2 à 3 meter achter het net voor een smash. Daarna krijgt de linkerspeler dezelfde drie ballen links.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(2.7, 12.5), at(-2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[0.0, 1.0, 2.5, 0.0, 1.0, 2.5],
        balls: &[
            shaped(27, 2000, 0, 50, 1),
            shaped(6, 1500, 5, 40, 0),
            shaped(13, 4000, -6, 45, 0),
            shaped(24, 2000, 0, 50, 1),
            shaped(2, 1500, 5, 40, 0),
            shaped(9, 4000, -6, 45, 0),
        ],
    },
    Drill {
        key: "storm",
        name: ("Storm the net", "Stormloop naar het net"),
        description: (
            "Both players on the baseline, one per half. A short, sliced ball in the middle: attack it with the forehand and both move in together. Then a firm volley to the right, a low volley to the left, and a high, soft ball in the middle to put away. Never back off; finish every point at the net.",
            "Beide spelers op de achterlijn, één per helft. Een korte bal met slice in het midden: val aan met de forehand en ga samen naar voren. Dan een stevige volley rechts, een lage volley links en een hoge, zachte bal in het midden om af te maken. Nooit terugwijken; maak elk punt af aan het net.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(-2.7, 12.5), at(2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(11, 2000, -6, 35, -2),
            shaped(20, 1500, 5, 30, 0),
            shaped(16, 1500, 5, 30, 0),
            shaped(18, 3200, -8, 45, 0),
        ],
    },
    Drill {
        key: "kanon",
        name: ("The Cannon of Steenwijk", "Het Kanon van Steenwijk"),
        description: (
            "Both players on the baseline, one per half. The left player first: a deep ball on the left, backhand crosscourt. Then a shorter ball: move in, take it about 1.5 m inside the baseline and attack with a forehand crosscourt from left to right. Then close in to 2–3 m from the net for a ball through the middle at shoulder height: hammer it out of the air into a corner or straight ahead. Then the right player gets the same three balls, mirrored on the right half.",
            "Beide spelers op de achterlijn, één per helft. Eerst de linkerspeler: een diepe bal links, backhand cross. Dan een kortere bal: loop in, neem hem zo’n 1,5 meter voor de baseline en val aan met een forehand cross van links naar rechts. Loop daarna op tot 2 à 3 meter voor het net voor een bal door het midden op schouderhoogte: ram die in één keer uit de lucht naar een hoek of rechtdoor. Daarna krijgt de rechterspeler dezelfde drie ballen, gespiegeld op de rechterhelft.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::Long,
        machine: MACHINE,
        players: &[at(-2.7, 12.5), at(2.7, 12.5)],
        receivers: &[],
        strokes: &[],
        hit_depths: &[],
        balls: &[
            shaped(23, 2000, 0, 40, 1),
            shaped(17, 2000, -4, 35, 0),
            shaped(11, 2500, 0, 50, 0),
            shaped(27, 2000, 0, 40, 1),
            shaped(19, 2000, -4, 35, 0),
            shaped(11, 2500, 0, 50, 0),
        ],
    },
    Drill {
        key: "killattack",
        name: ("Kill and Attack", "Kill and Attack"),
        description: (
            "Both players start 1 m behind the baseline, player 1 on the left and player 2 on the right. Player 1 gets a backhand in the far left corner, a forehand just left of the middle and a short ball 2 m inside the baseline: attack it. Then player 2 gets the same, mirrored: a backhand 1 m right of the middle, a ball into the far right corner and a short ball. All low and fast with topspin. Then to the net: player 1 swing-volleys 2 m from the net, volleys 2 m left and a ball just right of the middle; player 2 swing-volleys and volleys on the right and the middle ball. Finally one smash each, 2–3 m from the net. 2.5 s between balls, then the drill starts again.",
            "Beide spelers beginnen 1 meter achter de achterlijn, speler 1 links en speler 2 rechts. Speler 1 krijgt een backhand in de linkerhoek, een forehand net links van het midden en een korte bal 2 meter binnen de achterlijn: val aan. Daarna krijgt speler 2 hetzelfde, gespiegeld: een backhand 1 meter rechts van het midden, een bal in de rechterhoek en een korte bal. Alles laag en snel met topspin. Dan naar het net: speler 1 speelt een swingvolley 2 meter voor het net, een volley 2 meter links en een bal net rechts van het midden; speler 2 een swingvolley en volley rechts en de middenbal. Tot slot ieder één smash, 2 à 3 meter voor het net. 2,5 s tussen de ballen, daarna begint de oefening opnieuw.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        // 1 m behind the baseline.
        players: &[at(-2.7, 12.9), at(2.7, 12.9)],
        receivers: &[0, 0, 0, 1, 1, 1, 0, 0, 0, 1, 1, 1, 0, 1],
        strokes: &[
            Stroke::Backhand, Stroke::Forehand, Stroke::Groundstroke,
            Stroke::Backhand, Stroke::Forehand, Stroke::Groundstroke,
            Stroke::SwingVolley, Stroke::Volley, Stroke::Volley,
            Stroke::SwingVolley, Stroke::Volley, Stroke::Volley,
            Stroke::Smash, Stroke::Smash,
        ],
        // Short balls 2 m inside the baseline, swing volleys 2 m and volleys 1 m from the
        // net, smashes 2–3 m from the net.
        hit_depths: &[0.0, 0.0, 9.9, 0.0, 0.0, 9.9, 2.0, 1.0, 1.0, 2.0, 1.0, 1.0, 2.5, 2.5],
        // Written by the user with its own speeds: groundstrokes 90/100 km/h at height 900
        // with topspin 3, volleys 80 km/h at 1300 with topspin 2, smashes 65 km/h at 2500 with
        // backspin 2. The middle volley (point 4) is the same ball for both players. The
        // machine cannot pick a random spot, so each smash has a fixed one.
        balls: &[
            shaped(22, 900, 0, 25, 3).kmh(90),
            shaped(24, 900, 0, 25, 3).kmh(100),
            shaped(17, 900, 0, 25, 3).kmh(90),
            shaped(26, 900, 0, 25, 3).kmh(90),
            shaped(28, 900, 0, 25, 3).kmh(100),
            shaped(19, 900, 0, 25, 3).kmh(90),
            shaped(3, 1300, 0, 25, 2).kmh(80),
            shaped(2, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(5, 1300, 0, 25, 2).kmh(80),
            shaped(6, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(9, 2500, 0, 25, -2).kmh(65),
            shaped(13, 2500, 0, 25, -2).kmh(65),
        ],
    },
    Drill {
        key: "killattack2",
        name: ("Kill and Attack 2", "Kill and Attack 2"),
        description: (
            "A variant of Kill and Attack: each player gets 2 forehands, 1 backhand, 2 swing volleys and 2 smashes. Both start 1 m behind the baseline, player 1 on the left and player 2 on the right. Player 1: a forehand through the middle, a backhand in the far left corner and a short ball to attack with the forehand. Player 2: a forehand in the far right corner, a backhand 1 m right of the middle and a short ball to attack with the forehand. Then both move in for two swing volleys each, 2 m from the net, and finish with two smashes each, 2–3 m from the net. 2.5 s between balls, then the drill starts again.",
            "Een variant van Kill and Attack: elke speler krijgt 2 forehands, 1 backhand, 2 swingvolleys en 2 smashes. Beide beginnen 1 meter achter de achterlijn, speler 1 links en speler 2 rechts. Speler 1: een forehand door het midden, een backhand in de linkerhoek en een korte bal om met de forehand aan te vallen. Speler 2: een forehand in de rechterhoek, een backhand 1 meter rechts van het midden en een korte bal om met de forehand aan te vallen. Dan lopen beiden in voor elk twee swingvolleys, 2 meter voor het net, en tot slot elk twee smashes, 2 à 3 meter voor het net. 2,5 s tussen de ballen, daarna begint de oefening opnieuw.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        // 1 m behind the baseline.
        players: &[at(-2.7, 12.9), at(2.7, 12.9)],
        receivers: &[0, 0, 0, 1, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        strokes: &[
            Stroke::Forehand, Stroke::Backhand, Stroke::Forehand,
            Stroke::Forehand, Stroke::Backhand, Stroke::Forehand,
            Stroke::SwingVolley, Stroke::SwingVolley,
            Stroke::SwingVolley, Stroke::SwingVolley,
            Stroke::Smash, Stroke::Smash,
            Stroke::Smash, Stroke::Smash,
        ],
        hit_depths: &[0.0, 0.0, 9.9, 0.0, 0.0, 9.9, 2.0, 2.0, 2.0, 2.0, 2.5, 2.5, 2.5, 2.5],
        // Kill and Attack's settings per stroke: groundstrokes 90/100 km/h at height 900 with
        // topspin 3, swing volleys 80 km/h at 1300 with topspin 2, smashes 65 km/h at 2500
        // with backspin 2. Each smash pair uses two spots, as the machine cannot pick a
        // random one.
        balls: &[
            shaped(25, 900, 0, 25, 3).kmh(100),
            shaped(22, 900, 0, 25, 3).kmh(90),
            shaped(17, 900, 0, 25, 3).kmh(90),
            shaped(28, 900, 0, 25, 3).kmh(100),
            shaped(26, 900, 0, 25, 3).kmh(90),
            shaped(20, 900, 0, 25, 3).kmh(90),
            shaped(3, 1300, 0, 25, 2).kmh(80),
            shaped(2, 1300, 0, 25, 2).kmh(80),
            shaped(5, 1300, 0, 25, 2).kmh(80),
            shaped(6, 1300, 0, 25, 2).kmh(80),
            shaped(9, 2500, 0, 25, -2).kmh(65),
            shaped(10, 2500, 0, 25, -2).kmh(65),
            shaped(13, 2500, 0, 25, -2).kmh(65),
            shaped(12, 2500, 0, 25, -2).kmh(65),
        ],
    },
    Drill {
        key: "killattack3",
        name: ("Kill and Attack 3", "Kill and Attack 3"),
        description: (
            "Kill and Attack as ping-pong: the balls alternate between the players on every ball, so neither can rest. Both start 1 m behind the baseline, player 1 on the left and player 2 on the right. Each gets a backhand and a forehand from the baseline, then a short ball to attack with the forehand, then moves in for three volleys (the last one through the middle for both) and one smash 2–3 m from the net. 2.5 s between balls, 5 s between your own balls, then the drill starts again.",
            "Kill and Attack als pingpong: de ballen gaan om en om naar de spelers, dus niemand kan rusten. Beide beginnen 1 meter achter de achterlijn, speler 1 links en speler 2 rechts. Elk krijgt een backhand en een forehand vanaf de achterlijn, dan een korte bal om met de forehand aan te vallen, loopt dan in voor drie volleys (de laatste voor beiden door het midden) en één smash 2 à 3 meter voor het net. 2,5 s tussen de ballen, 5 s tussen je eigen ballen, daarna begint de oefening opnieuw.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(-2.7, 12.9), at(2.7, 12.9)],
        receivers: &[0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
        strokes: &[
            Stroke::Backhand, Stroke::Forehand,
            Stroke::Forehand, Stroke::Backhand,
            Stroke::Forehand, Stroke::Forehand,
            Stroke::Volley, Stroke::Volley,
            Stroke::Volley, Stroke::Volley,
            Stroke::Volley, Stroke::Volley,
            Stroke::Smash, Stroke::Smash,
        ],
        hit_depths: &[0.0, 0.0, 0.0, 0.0, 9.9, 9.9, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.5, 2.5],
        // Kill and Attack's settings per stroke type; the middle volley (point 4) is the
        // same ball for both players.
        balls: &[
            shaped(22, 900, 0, 25, 3).kmh(90),
            shaped(28, 900, 0, 25, 3).kmh(100),
            shaped(24, 900, 0, 25, 3).kmh(100),
            shaped(26, 900, 0, 25, 3).kmh(90),
            shaped(17, 900, 0, 25, 3).kmh(90),
            shaped(20, 900, 0, 25, 3).kmh(90),
            shaped(3, 1300, 0, 25, 2).kmh(80),
            shaped(5, 1300, 0, 25, 2).kmh(80),
            shaped(2, 1300, 0, 25, 2).kmh(80),
            shaped(6, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(9, 2500, 0, 25, -2).kmh(65),
            shaped(13, 2500, 0, 25, -2).kmh(65),
        ],
    },
    Drill {
        key: "killattack4",
        name: ("Kill and Attack 4", "Kill and Attack 4"),
        description: (
            "Kill and Attack as a net war: less baseline, more net. Both start 1 m behind the baseline, player 1 on the left and player 2 on the right. Each attacks a short ball with the forehand and follows it in with a swing volley from mid-court. Then six volleys, alternating: one close in, one wide and one through the middle each. Finish with two smashes each: the first 2–3 m from the net, the second a deeper lob taken about 4 m from the net. 2.5 s between balls, then the drill starts again.",
            "Kill and Attack als netgevecht: minder achterlijn, meer net. Beide beginnen 1 meter achter de achterlijn, speler 1 links en speler 2 rechts. Elk valt een korte bal aan met de forehand en loopt door voor een swingvolley vanaf het midden van de baan. Dan zes volleys om en om: elk één dicht bij het net, één wijd en één door het midden. Tot slot elk twee smashes: de eerste 2 à 3 meter voor het net, de tweede een diepere lob, genomen op zo’n 4 meter van het net. 2,5 s tussen de ballen, daarna begint de oefening opnieuw.",
        ),
        level: Level::Advanced,
        doubles: true,
        pause: DrillPause::None,
        machine: MACHINE,
        players: &[at(-2.7, 12.9), at(2.7, 12.9)],
        receivers: &[0, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
        strokes: &[
            Stroke::Forehand, Stroke::SwingVolley,
            Stroke::Forehand, Stroke::SwingVolley,
            Stroke::Volley, Stroke::Volley,
            Stroke::Volley, Stroke::Volley,
            Stroke::Volley, Stroke::Volley,
            Stroke::Smash, Stroke::Smash,
            Stroke::Smash, Stroke::Smash,
        ],
        hit_depths: &[9.9, 4.0, 9.9, 4.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.5, 2.5, 4.0, 4.0],
        // Kill and Attack's settings per stroke type. Volleys: close in (3, 5), wide (1, 7)
        // and the shared middle ball (4). The second smash of each player is a deeper lob.
        balls: &[
            shaped(17, 900, 0, 25, 3).kmh(90),
            shaped(10, 1300, 0, 25, 2).kmh(80),
            shaped(20, 900, 0, 25, 3).kmh(90),
            shaped(12, 1300, 0, 25, 2).kmh(80),
            shaped(3, 1300, 0, 25, 2).kmh(80),
            shaped(5, 1300, 0, 25, 2).kmh(80),
            shaped(1, 1300, 0, 25, 2).kmh(80),
            shaped(7, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(4, 1300, 0, 25, 2).kmh(80),
            shaped(9, 2500, 0, 25, -2).kmh(65),
            shaped(13, 2500, 0, 25, -2).kmh(65),
            shaped(16, 2500, 0, 25, -2).kmh(65),
            shaped(19, 2500, 0, 25, -2).kmh(65),
        ],
    },
    Drill {
        key: "lobswitch",
        name: ("Lob and switch", "Lob en wissel"),
        description: (
            "Both players at the net. High lobs over the left and right player. The partner crosses behind to chase the lob while the lobbed player switches sides.",
            "Beide spelers aan het net. Hoge lobs over de linker- en rechterspeler. De partner loopt erachter langs om de lob te halen en de gelobde speler wisselt van kant.",
        ),
        level: Level::Intermediate,
        doubles: true,
        pause: DrillPause::Short,
        machine: MACHINE,
        players: &[at(-2.7, 3.0), at(2.7, 3.0)],
        receivers: &[1, 0],
        strokes: &[Stroke::Groundstroke, Stroke::Groundstroke],
        hit_depths: &[],
        balls: &[shaped(23, 3800, -10, 60, 0), shaped(27, 3800, -10, 60, 0)],
    },
    Drill {
        key: "nucleair",
        name: ("Nucleair Tennis", "Nucleair Tennis"),
        description: (
            "Fully offensive from both sides. Very fast, low balls land about half a metre inside the baseline: heavy topspin to the forehand and backhand, then attacking slices into each corner. Stand inside the baseline and take every ball early.",
            "Volledig aanvallend aan beide kanten. Zeer snelle, lage ballen komen ongeveer een halve meter voor de achterlijn neer: zware topspin op forehand en backhand, daarna aanvallende slices in elke hoek. Sta binnen de achterlijn en neem elke bal vroeg.",
        ),
        level: Level::Advanced,
        doubles: false,
        pause: DrillPause::None,
        machine: MACHINE,
        // Inside the baseline, taking each ball early just after the bounce.
        players: &[at(0.0, 11.5)],
        receivers: &[],
        strokes: &[Stroke::Groundstroke, Stroke::Groundstroke, Stroke::Groundstroke, Stroke::Groundstroke],
        hit_depths: &[11.2, 11.2, 11.2, 11.2],
        // Deepest row, low (height 16–17) and near the machine's top speed; topspin +6 to
        // the forehand and backhand side, slice −5 into the right and left corners.
        balls: &[
            shaped(26, 1700, 16, 30, 6),
            shaped(22, 1600, 18, 30, -5),
            shaped(24, 1700, 16, 30, 6),
            shaped(28, 1600, 18, 30, -5),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::MAX_DRILL_SHOTS;

    #[test]
    fn drills_fit_the_machine() {
        for d in LIBRARY {
            assert!(!d.balls.is_empty() && d.balls.len() <= MAX_DRILL_SHOTS, "{}: ball count", d.key);
            for b in d.balls {
                assert!((1..=28).contains(&b.point), "{}: point {}", d.key, b.point);
                assert!((-6..=6).contains(&b.spin), "{}: spin", d.key);
            }
            // Out-of-range values would be clamped silently; keep the library exact.
            for (id, p) in d.params_at(NORMAL) {
                assert_eq!(p, p.clamped(), "{}: point {id} out of range", d.key);
                let grid = DrillPoint::defaults()[(id - 1) as usize];
                assert_eq!(p.lr, grid.lr, "{}: aim comes from the grid", d.key);
            }
        }
    }

    /// Settings belong to the point, so a point used twice must be described the same way.
    #[test]
    fn repeated_points_agree() {
        for d in LIBRARY {
            for (level, ..) in DIFFICULTIES {
                let params = d.params_at(level);
                for (id, p) in &params {
                    assert!(params.iter().all(|(j, q)| j != id || q == p), "{}: point {id} differs", d.key);
                }
            }
        }
    }

    #[test]
    fn difficulty_never_eases_with_level() {
        for d in LIBRARY {
            for w in DIFFICULTIES.windows(2) {
                for ((_, easier), (_, harder)) in d.params_at(w[0].0).iter().zip(d.params_at(w[1].0)) {
                    assert!(harder.interval <= easier.interval && harder.speed >= easier.speed, "{}", d.key);
                    assert_eq!(harder, harder.clamped(), "{}: clamped", d.key);
                }
            }
            // Easiest and hardest must actually differ in tempo.
            let (easy, hard) = (d.params_at(1), d.params_at(5));
            assert!(easy.iter().zip(&hard).any(|((_, a), (_, b))| a.interval > b.interval), "{}", d.key);
        }
    }

    #[test]
    fn has_singles_and_doubles() {
        assert!(LIBRARY.iter().any(|d| d.doubles) && LIBRARY.iter().any(|d| !d.doubles));
    }

    #[test]
    fn spots_are_on_the_court() {
        for d in LIBRARY {
            assert_eq!(d.players.len(), if d.doubles { 2 } else { 1 }, "{}: players", d.key);
            assert!(d.receivers.is_empty() || d.receivers.len() == d.balls.len(), "{}: receivers", d.key);
            assert!(d.receivers.iter().all(|&r| r < d.players.len()), "{}: receivers", d.key);
            assert!(d.strokes.is_empty() || d.strokes.len() == d.balls.len(), "{}: strokes", d.key);
            assert!(d.hit_depths.is_empty() || d.hit_depths.len() == d.balls.len(), "{}: hit depths", d.key);
            for p in d.players.iter().chain([&d.machine]) {
                assert!(p.x.abs() <= HALF_DOUBLES && (0.0..=14.0).contains(&p.y), "{}: {p:?}", d.key);
            }
        }
    }

    #[test]
    fn animations_are_well_formed() {
        for d in LIBRARY {
            let svg = court_svg(d, false) + &court_svg(d, true);
            for part in svg.split("keyTimes=\"").skip(1) {
                let times: Vec<f32> =
                    part.split('"').next().unwrap().split(';').map(|t| t.parse().unwrap()).collect();
                assert_eq!(times[0], 0.0, "{}", d.key);
                assert_eq!(*times.last().unwrap(), 1.0, "{}", d.key);
                assert!(times.windows(2).all(|w| w[0] <= w[1]), "{}: {times:?}", d.key);
            }
            for part in svg.split(" values=\"").skip(1).zip(svg.split("keyTimes=\"").skip(1)) {
                let n = |s: &str| s.split('"').next().unwrap().split(';').count();
                assert_eq!(n(part.0), n(part.1), "{}: values vs keyTimes", d.key);
            }
        }
    }

    /// The Kill and Attack drills play their own speeds (machine value = km/h + 30), 2.5 s
    /// apart, with a fixed stroke mix per player; every other drill stays at DRILL_KMH.
    #[test]
    fn own_speeds_are_kept() {
        // key, speeds in play order, per player [forehand, backhand, volley, swing volley, smash]
        // (`None`: strokes worked out by the animation, not listed).
        let own: [(&str, [u8; 14], Option<[usize; 5]>); 4] = [
            ("killattack", [90, 100, 90, 90, 100, 90, 80, 80, 80, 80, 80, 80, 65, 65], None),
            ("killattack2", [100, 90, 90, 100, 90, 90, 80, 80, 80, 80, 65, 65, 65, 65], Some([2, 1, 0, 2, 2])),
            ("killattack3", [90, 100, 100, 90, 90, 90, 80, 80, 80, 80, 80, 80, 65, 65], Some([2, 1, 3, 0, 1])),
            ("killattack4", [90, 80, 90, 80, 80, 80, 80, 80, 80, 80, 65, 65, 65, 65], Some([1, 0, 3, 1, 2])),
        ];
        for (key, want, mix) in own {
            let d = LIBRARY.iter().find(|d| d.key == key).unwrap();
            let speeds: Vec<u8> = d.params_at(NORMAL).iter().map(|(_, p)| p.speed - 30).collect();
            assert_eq!(speeds, want, "{key}");
            assert!(d.params_at(NORMAL).iter().all(|(_, p)| p.interval == 25), "{key}");
            let Some(mix) = mix else { continue };
            for player in 0..2 {
                let count = |s: Stroke| (0..d.balls.len()).filter(|&j| d.receivers[j] == player && d.strokes[j] == s).count();
                let got = [Stroke::Forehand, Stroke::Backhand, Stroke::Volley, Stroke::SwingVolley, Stroke::Smash].map(count);
                assert_eq!(got, mix, "{key}: player {}", player + 1);
            }
        }
        for other in LIBRARY.iter().filter(|o| !own.iter().any(|(k, ..)| *k == o.key)) {
            assert!(other.params_at(NORMAL).iter().all(|(_, p)| p.speed == DRILL_KMH + 30), "{}", other.key);
        }
    }

    #[test]
    fn keys_are_unique() {
        for (i, d) in LIBRARY.iter().enumerate() {
            assert!(LIBRARY[i + 1..].iter().all(|e| e.key != d.key), "duplicate key {}", d.key);
        }
    }
}
