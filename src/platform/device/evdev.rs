//! Reads the rM2's pen digitizer and touchscreen straight from evdev.
//!
//! Each device gets a blocking reader thread that turns raw kernel events into
//! [`InputEvent`]s in screen coordinates. Raw axes are scaled using the ranges the
//! kernel reports (`EVIOCGABS`), so nothing depends on hard-coded digitizer sizes.

use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::Point;
use crate::input::{InputEvent, PenEnd, Phase};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

// Event types and codes from <linux/input-event-codes.h>.
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0x00;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_PRESSURE: u16 = 0x18;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const BTN_TOOL_PEN: u16 = 0x140;
const BTN_TOOL_RUBBER: u16 = 0x141;
const BTN_TOUCH: u16 = 0x14a;
const KEY_POWER: u16 = 116;
/// Key event values: 0 release, 1 press, 2 auto-repeat.
const KEY_PRESS: i32 = 1;

/// `struct input_event`: two native longs of timestamp, then type, code, value.
const EVENT_SIZE: usize = 2 * std::mem::size_of::<std::ffi::c_long>() + 8;
const TIMESTAMP_SIZE: usize = EVENT_SIZE - 8;

const SYSFS_INPUT: &str = "/sys/class/input";
const PEN_NAME_HINTS: [&str; 2] = ["wacom", "digitizer"];
const TOUCH_NAME_HINTS: [&str; 2] = ["pt_mt", "touch"];
/// The rM2's power button is the i.MX7 `snvs-powerkey`.
const POWER_KEY_NAME_HINTS: [&str; 1] = ["powerkey"];

struct RawEvent {
    kind: u16,
    code: u16,
    value: i32,
}

fn parse_event(bytes: &[u8; EVENT_SIZE]) -> RawEvent {
    let field = &bytes[TIMESTAMP_SIZE..];
    RawEvent {
        kind: u16::from_ne_bytes([field[0], field[1]]),
        code: u16::from_ne_bytes([field[2], field[3]]),
        value: i32::from_ne_bytes([field[4], field[5], field[6], field[7]]),
    }
}

/// The span of one absolute axis, as reported by the kernel.
#[derive(Debug, Clone, Copy)]
pub struct AxisRange {
    pub min: i32,
    pub max: i32,
}

impl AxisRange {
    /// Maps a raw value to 0.0..=1.0.
    fn normalize(self, value: i32) -> f32 {
        let span = (self.max - self.min).max(1) as f32;
        ((value - self.min) as f32 / span).clamp(0.0, 1.0)
    }
}

/// `EVIOCGABS(axis)` = `_IOR('E', 0x40 + axis, struct input_absinfo)`.
fn axis_range(file: &File, axis: u16) -> std::io::Result<AxisRange> {
    const IOC_READ: u32 = 2;
    const INPUT_IOCTL_TYPE: u32 = b'E' as u32;
    const EVIOCGABS_BASE: u32 = 0x40;
    #[repr(C)]
    #[derive(Default)]
    struct InputAbsInfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }
    let size = std::mem::size_of::<InputAbsInfo>() as u32;
    let request = (IOC_READ << 30) | (size << 16) | (INPUT_IOCTL_TYPE << 8) | (EVIOCGABS_BASE + axis as u32);
    let mut info = InputAbsInfo::default();
    // SAFETY: EVIOCGABS writes exactly one input_absinfo into the buffer we pass.
    let result = unsafe { libc::ioctl(file.as_raw_fd(), request as _, &mut info as *mut InputAbsInfo) };
    if result < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(AxisRange { min: info.minimum, max: info.maximum })
}

/// Finds `/dev/input/eventN` whose kernel name contains one of `hints`.
pub fn find_device(hints: &[&str]) -> Option<PathBuf> {
    let entries = std::fs::read_dir(SYSFS_INPUT).ok()?;
    let mut candidates: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let node = entry.file_name().to_string_lossy().into_owned();
            node.starts_with("event").then_some(())?;
            let name = std::fs::read_to_string(entry.path().join("device/name")).ok()?.to_lowercase();
            Some((name, Path::new("/dev/input").join(node)))
        })
        .collect();
    candidates.sort_by(|a, b| a.1.cmp(&b.1));
    candidates.into_iter().find(|(name, _)| hints.iter().any(|hint| name.contains(hint))).map(|(_, path)| path)
}

pub fn find_pen() -> Option<PathBuf> {
    find_device(&PEN_NAME_HINTS)
}

pub fn find_touch() -> Option<PathBuf> {
    find_device(&TOUCH_NAME_HINTS)
}

pub fn find_power_key() -> Option<PathBuf> {
    find_device(&POWER_KEY_NAME_HINTS)
}

/// How the digitizer's axes sit relative to the portrait screen. The rM2's Wacom
/// panel is mounted rotated: its X axis runs down the screen and its Y axis across.
#[derive(Debug, Clone, Copy)]
pub struct PenGeometry {
    pub across: AxisRange,
    pub down: AxisRange,
    pub pressure: AxisRange,
}

impl PenGeometry {
    fn to_screen(self, raw_x: i32, raw_y: i32) -> Point {
        Point::new(
            self.across.normalize(raw_y) * SCREEN_WIDTH as f32,
            (1.0 - self.down.normalize(raw_x)) * SCREEN_HEIGHT as f32,
        )
    }
}

/// Turns pen evdev frames into pen events. Pure state machine, so it is testable.
pub struct PenDecoder {
    geometry: PenGeometry,
    raw: (i32, i32),
    raw_pressure: i32,
    rubber: bool,
    in_range: bool,
    touching: bool,
    was_touching: bool,
    last_sent: Option<Point>,
    /// Where the hovering tip was last reported, while it hovers.
    last_hover: Option<Point>,
}

impl PenDecoder {
    pub fn new(geometry: PenGeometry) -> Self {
        Self { geometry, raw: (0, 0), raw_pressure: 0, rubber: false, in_range: false, touching: false, was_touching: false, last_sent: None, last_hover: None }
    }

    /// Whether the pen is hovering or touching; touch input is ignored meanwhile.
    pub fn in_range(&self) -> bool {
        self.in_range
    }

    fn feed(&mut self, event: &RawEvent) -> Option<InputEvent> {
        match (event.kind, event.code) {
            (EV_ABS, ABS_X) => self.raw.0 = event.value,
            (EV_ABS, ABS_Y) => self.raw.1 = event.value,
            (EV_ABS, ABS_PRESSURE) => self.raw_pressure = event.value,
            (EV_KEY, BTN_TOOL_PEN) => self.in_range = event.value != 0 || self.rubber,
            (EV_KEY, BTN_TOOL_RUBBER) => {
                self.rubber = event.value != 0;
                self.in_range = self.rubber;
            }
            (EV_KEY, BTN_TOUCH) => self.touching = event.value != 0,
            (EV_SYN, SYN_REPORT) => return self.frame(),
            _ => {}
        }
        None
    }

    fn frame(&mut self) -> Option<InputEvent> {
        let pos = self.geometry.to_screen(self.raw.0, self.raw.1);
        let phase = match (self.was_touching, self.touching) {
            (false, true) => Phase::Down,
            (true, true) if self.last_sent == Some(pos) => return None,
            (true, true) => Phase::Move,
            (true, false) => Phase::Up,
            (false, false) => return self.hover(pos),
        };
        self.last_hover = None;
        self.was_touching = self.touching;
        self.last_sent = self.touching.then_some(pos);
        let end = if self.rubber { PenEnd::Eraser } else { PenEnd::Tip };
        Some(InputEvent::Pen { phase, pos, pressure: self.geometry.pressure.normalize(self.raw_pressure), end })
    }

    /// The tip moving above the screen, or leaving it. The eraser end never hovers.
    fn hover(&mut self, pos: Point) -> Option<InputEvent> {
        let hovering = (self.in_range && !self.rubber).then_some(pos);
        if hovering == self.last_hover {
            return None;
        }
        self.last_hover = hovering;
        Some(InputEvent::Hover { pos: hovering })
    }
}

/// The rM2 touch panel reports X across the screen and Y upside down.
#[derive(Debug, Clone, Copy)]
pub struct TouchGeometry {
    pub across: AxisRange,
    pub down: AxisRange,
}

impl TouchGeometry {
    fn to_screen(self, raw_x: i32, raw_y: i32) -> Point {
        Point::new(
            self.across.normalize(raw_x) * SCREEN_WIDTH as f32,
            (1.0 - self.down.normalize(raw_y)) * SCREEN_HEIGHT as f32,
        )
    }
}

/// After the pen leaves the screen, touches are still treated as the writing
/// hand for this long: the palm often lifts a moment after the pen.
const PALM_GRACE: std::time::Duration = std::time::Duration::from_millis(700);

/// Whether the pen is at the screen, shared between the pen and touch threads.
pub struct PenPresence {
    near: AtomicBool,
    /// When the pen last left, in ms since `clock` (0: never).
    left_at_ms: AtomicU64,
    clock: std::time::Instant,
}

impl PenPresence {
    pub fn new() -> Self {
        Self { near: AtomicBool::new(false), left_at_ms: AtomicU64::new(0), clock: std::time::Instant::now() }
    }

    fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn update(&self, near: bool) {
        let was_near = self.near.swap(near, Ordering::Relaxed);
        if was_near && !near {
            // +1 keeps "left at the very start" distinct from "never left".
            self.left_at_ms.store(self.now_ms() + 1, Ordering::Relaxed);
        }
    }

    /// True while the pen is in hover range of the screen.
    pub fn is_near(&self) -> bool {
        self.near.load(Ordering::Relaxed)
    }

    /// True while the pen is near or has only just left: any touch then is the
    /// hand holding the pen, not a deliberate finger.
    fn writing_hand_likely(&self) -> bool {
        if self.near.load(Ordering::Relaxed) {
            return true;
        }
        let left_at = self.left_at_ms.load(Ordering::Relaxed);
        left_at != 0 && self.now_ms() < left_at + PALM_GRACE.as_millis() as u64
    }
}

/// A finger landing, lifting, or turning out to be a palm; gestures are worked
/// out in `touch.rs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Contact {
    Down { slot: i32, pos: Point },
    /// A finger already down has moved.
    Move { slot: i32, pos: Point },
    /// Every finger that moved in this report has been sent: gestures that
    /// compare fingers (pinches) look now, never at half-updated positions.
    MovesDone,
    Up { slot: i32, pos: Point },
    /// A contact already reported as Down is the writing hand after all.
    Cancel { slot: i32 },
}

/// What the reader threads send to the main loop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RawInput {
    Event(InputEvent),
    Contact(Contact),
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    raw: (i32, i32),
    /// Where the last report put the finger, to send moves only when it moves.
    reported: (i32, i32),
    tracking: bool,
    was_tracking: bool,
    /// The writing hand, not a finger: reports nothing more.
    palm: bool,
    /// Largest contact size seen, logged to tune palm detection.
    largest_size: i32,
}

/// Follows every finger (multitouch protocol B) and reports landings and lifts.
/// Touches while the pen is near (or just after) are palms and never reported;
/// a finger that is down when the pen arrives is cancelled.
pub struct TouchDecoder {
    geometry: TouchGeometry,
    current: i32,
    slots: std::collections::BTreeMap<i32, Slot>,
}

impl TouchDecoder {
    pub fn new(geometry: TouchGeometry) -> Self {
        Self { geometry, current: 0, slots: Default::default() }
    }

    fn feed(&mut self, event: &RawEvent, writing_hand_likely: bool, out: &mut Vec<Contact>) {
        const NO_TRACKING_ID: i32 = -1;
        let slot = self.slots.entry(self.current).or_default();
        match (event.kind, event.code) {
            (EV_ABS, ABS_MT_SLOT) => self.current = event.value,
            (EV_ABS, ABS_MT_TRACKING_ID) => slot.tracking = event.value != NO_TRACKING_ID,
            (EV_ABS, ABS_MT_POSITION_X) => slot.raw.0 = event.value,
            (EV_ABS, ABS_MT_POSITION_Y) => slot.raw.1 = event.value,
            (EV_ABS, ABS_MT_TOUCH_MAJOR) => slot.largest_size = slot.largest_size.max(event.value),
            (EV_SYN, SYN_REPORT) => self.frame(writing_hand_likely, out),
            _ => {}
        }
    }

    fn frame(&mut self, writing_hand_likely: bool, out: &mut Vec<Contact>) {
        let reported_before = out.len();
        for (&id, slot) in self.slots.iter_mut() {
            let pos = self.geometry.to_screen(slot.raw.0, slot.raw.1);
            match (slot.was_tracking, slot.tracking) {
                (false, true) => {
                    slot.palm = writing_hand_likely;
                    slot.largest_size = 0;
                    if !slot.palm {
                        out.push(Contact::Down { slot: id, pos });
                    }
                }
                (true, true) if writing_hand_likely && !slot.palm => {
                    slot.palm = true;
                    out.push(Contact::Cancel { slot: id });
                }
                (true, true) if !slot.palm && slot.raw != slot.reported => out.push(Contact::Move { slot: id, pos }),
                (true, false) => {
                    eprintln!("marginalia: touch size {} ({})", slot.largest_size, if slot.palm { "palm" } else { "finger" });
                    if !slot.palm {
                        out.push(Contact::Up { slot: id, pos });
                    }
                }
                _ => {}
            }
            slot.was_tracking = slot.tracking;
            slot.reported = slot.raw;
        }
        if out[reported_before..].iter().any(|contact| matches!(contact, Contact::Move { .. })) {
            out.push(Contact::MovesDone);
        }
    }
}

fn read_events(mut file: File, mut on_event: impl FnMut(&RawEvent) -> bool) {
    let mut buffer = [0u8; EVENT_SIZE];
    while file.read_exact(&mut buffer).is_ok() {
        if !on_event(&parse_event(&buffer)) {
            return;
        }
    }
}

/// Starts the pen reader thread. `pen` is shared with the touch reader.
pub fn spawn_pen(path: &Path, events: Sender<RawInput>, pen: Arc<PenPresence>) -> anyhow::Result<()> {
    let file = File::open(path)?;
    let geometry = PenGeometry { across: axis_range(&file, ABS_Y)?, down: axis_range(&file, ABS_X)?, pressure: axis_range(&file, ABS_PRESSURE)? };
    eprintln!("marginalia: pen {} {geometry:?}", path.display());
    let mut decoder = PenDecoder::new(geometry);
    std::thread::Builder::new().name("pen".into()).spawn(move || {
        read_events(file, |raw| {
            let event = decoder.feed(raw);
            pen.update(decoder.in_range());
            event.is_none_or(|event| events.send(RawInput::Event(event)).is_ok())
        })
    })?;
    Ok(())
}

pub fn spawn_touch(path: &Path, events: Sender<RawInput>, pen: Arc<PenPresence>) -> anyhow::Result<()> {
    let file = File::open(path)?;
    let geometry = TouchGeometry { across: axis_range(&file, ABS_MT_POSITION_X)?, down: axis_range(&file, ABS_MT_POSITION_Y)? };
    eprintln!("marginalia: touch {} {geometry:?}", path.display());
    let mut decoder = TouchDecoder::new(geometry);
    std::thread::Builder::new().name("touch".into()).spawn(move || {
        let mut contacts = Vec::new();
        read_events(file, |raw| {
            decoder.feed(raw, pen.writing_hand_likely(), &mut contacts);
            contacts.drain(..).all(|contact| events.send(RawInput::Contact(contact)).is_ok())
        })
    })?;
    Ok(())
}

/// Starts the power button reader thread. systemd-logind is set to ignore the
/// button on the rM2, so Marginalia is the only one acting on it.
pub fn spawn_power_key(path: &Path, events: Sender<RawInput>) -> anyhow::Result<()> {
    let file = File::open(path)?;
    eprintln!("marginalia: power button {}", path.display());
    std::thread::Builder::new().name("power".into()).spawn(move || {
        read_events(file, |raw| {
            let pressed = raw.kind == EV_KEY && raw.code == KEY_POWER && raw.value == KEY_PRESS;
            !pressed || events.send(RawInput::Event(InputEvent::PowerButton)).is_ok()
        })
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: AxisRange = AxisRange { min: 0, max: 1000 };

    fn raw(kind: u16, code: u16, value: i32) -> RawEvent {
        RawEvent { kind, code, value }
    }

    fn pen_frame(decoder: &mut PenDecoder, x: i32, y: i32, touching: bool) -> Option<InputEvent> {
        decoder.feed(&raw(EV_KEY, BTN_TOOL_PEN, 1));
        decoder.feed(&raw(EV_ABS, ABS_X, x));
        decoder.feed(&raw(EV_ABS, ABS_Y, y));
        decoder.feed(&raw(EV_ABS, ABS_PRESSURE, 500));
        decoder.feed(&raw(EV_KEY, BTN_TOUCH, touching as i32));
        decoder.feed(&raw(EV_SYN, SYN_REPORT, 0))
    }

    #[test]
    fn pen_frames_become_down_move_up_in_screen_space() {
        let mut decoder = PenDecoder::new(PenGeometry { across: RANGE, down: RANGE, pressure: RANGE });
        assert!(matches!(pen_frame(&mut decoder, 500, 500, false), Some(InputEvent::Hover { pos: Some(_) })), "hovering is not drawing");
        let Some(InputEvent::Pen { phase: Phase::Down, pos, pressure, end: PenEnd::Tip }) = pen_frame(&mut decoder, 1000, 0, true) else { panic!() };
        assert_eq!((pos.x, pos.y), (0.0, 0.0), "raw X runs up the screen, raw Y across");
        assert!((pressure - 0.5).abs() < 1e-6);
        assert!(matches!(pen_frame(&mut decoder, 0, 1000, true), Some(InputEvent::Pen { phase: Phase::Move, .. })));
        assert_eq!(pen_frame(&mut decoder, 0, 1000, true), None, "unchanged position is not resent");
        assert!(matches!(pen_frame(&mut decoder, 0, 1000, false), Some(InputEvent::Pen { phase: Phase::Up, .. })));
    }

    #[test]
    fn hovering_reports_moves_and_leaving() {
        let mut decoder = PenDecoder::new(PenGeometry { across: RANGE, down: RANGE, pressure: RANGE });
        assert!(matches!(pen_frame(&mut decoder, 500, 500, false), Some(InputEvent::Hover { pos: Some(_) })));
        assert_eq!(pen_frame(&mut decoder, 500, 500, false), None, "unchanged hover is not resent");
        assert!(matches!(pen_frame(&mut decoder, 600, 500, false), Some(InputEvent::Hover { pos: Some(_) })));
        decoder.feed(&raw(EV_KEY, BTN_TOOL_PEN, 0));
        assert_eq!(decoder.feed(&raw(EV_SYN, SYN_REPORT, 0)), Some(InputEvent::Hover { pos: None }), "out of range");
        assert_eq!(decoder.feed(&raw(EV_SYN, SYN_REPORT, 0)), None);
    }

    #[test]
    fn eraser_end_is_reported() {
        let mut decoder = PenDecoder::new(PenGeometry { across: RANGE, down: RANGE, pressure: RANGE });
        decoder.feed(&raw(EV_KEY, BTN_TOOL_RUBBER, 1));
        decoder.feed(&raw(EV_KEY, BTN_TOUCH, 1));
        assert!(matches!(decoder.feed(&raw(EV_SYN, SYN_REPORT, 0)), Some(InputEvent::Pen { end: PenEnd::Eraser, .. })));
    }

    #[test]
    fn fingers_land_and_lift_per_slot_and_palms_are_ignored() {
        let mut decoder = TouchDecoder::new(TouchGeometry { across: RANGE, down: RANGE });
        let mut out = Vec::new();
        let mut touch = |decoder: &mut TouchDecoder, slot: i32, id: Option<i32>, pen_near: bool| {
            out.clear();
            let mut events = vec![raw(EV_ABS, ABS_MT_SLOT, slot)];
            events.extend(id.map(|id| raw(EV_ABS, ABS_MT_TRACKING_ID, id)));
            events.extend([raw(EV_ABS, ABS_MT_POSITION_X, 250), raw(EV_ABS, ABS_MT_POSITION_Y, 1000), raw(EV_SYN, SYN_REPORT, 0)]);
            for event in events {
                decoder.feed(&event, pen_near, &mut out);
            }
            out.clone()
        };
        assert_eq!(touch(&mut decoder, 0, Some(7), true), vec![], "palm while the pen hovers");
        assert_eq!(touch(&mut decoder, 0, Some(-1), false), vec![], "the palm's lift is swallowed too");
        let landed = touch(&mut decoder, 0, Some(8), false);
        let [Contact::Down { slot: 0, pos }] = landed.as_slice() else { panic!("{landed:?}") };
        assert_eq!((pos.x, pos.y), (SCREEN_WIDTH as f32 / 4.0, 0.0), "touch Y is upside down");
        assert!(matches!(touch(&mut decoder, 1, Some(9), false).as_slice(), [Contact::Down { slot: 1, .. }]), "second finger");
        assert!(matches!(touch(&mut decoder, 0, Some(-1), false).as_slice(), [Contact::Up { slot: 0, .. }]));
        assert_eq!(touch(&mut decoder, 1, None, true), vec![Contact::Cancel { slot: 1 }], "the pen arrived: it was a palm");
        assert_eq!(touch(&mut decoder, 1, Some(-1), false), vec![], "a cancelled contact's lift is swallowed");
    }
}
