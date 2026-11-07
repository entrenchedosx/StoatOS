//! PS/2 mouse protocol decoding and pointer tracking.

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Set of pressed buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons(u8);

impl Buttons {
    pub const fn none() -> Self {
        Buttons(0)
    }

    const fn mask(button: Button) -> u8 {
        match button {
            Button::Left => 1,
            Button::Right => 2,
            Button::Middle => 4,
        }
    }

    pub const fn contains(self, button: Button) -> bool {
        self.0 & Self::mask(button) != 0
    }

    pub const fn left(self) -> bool {
        self.contains(Button::Left)
    }

    pub const fn right(self) -> bool {
        self.contains(Button::Right)
    }

    pub const fn middle(self) -> bool {
        self.contains(Button::Middle)
    }

    pub const fn any(self) -> bool {
        self.0 != 0
    }

    pub fn set(&mut self, button: Button, down: bool) {
        if down {
            self.0 |= Self::mask(button);
        } else {
            self.0 &= !Self::mask(button);
        }
    }
}

/// One decoded mouse packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawMouse {
    /// Horizontal motion, positive to the right.
    pub dx: i16,
    /// Vertical motion in *screen* orientation, positive downwards.
    pub dy: i16,
    /// Wheel motion, positive when scrolled up (away from the user).
    pub wheel: i8,
    pub buttons: Buttons,
}

/// Incremental decoder for the standard 3-byte PS/2 protocol and the 4-byte
/// IntelliMouse (wheel) extension.
#[derive(Debug)]
pub struct MouseDecoder {
    packet: [u8; 4],
    len: usize,
    has_wheel: bool,
}

impl MouseDecoder {
    pub const fn new(has_wheel: bool) -> Self {
        Self { packet: [0; 4], len: 0, has_wheel }
    }

    /// Switches between 3- and 4-byte packets (after the device ID changes).
    pub fn set_wheel(&mut self, has_wheel: bool) {
        self.has_wheel = has_wheel;
        self.len = 0;
    }

    /// Whether 4-byte packets are expected.
    pub fn has_wheel(&self) -> bool {
        self.has_wheel
    }

    /// Discards a partially received packet.
    pub fn resync(&mut self) {
        self.len = 0;
    }

    /// Consumes one byte; returns a packet when it completes one.
    pub fn feed(&mut self, byte: u8) -> Option<RawMouse> {
        // Bit 3 of the first byte is always 1. Anything else at a packet
        // boundary means we are out of sync: drop bytes until we see one.
        if self.len == 0 && byte & 0x08 == 0 {
            return None;
        }
        self.packet[self.len] = byte;
        self.len += 1;
        let need = if self.has_wheel { 4 } else { 3 };
        if self.len < need {
            return None;
        }
        self.len = 0;

        let flags = self.packet[0];
        let overflow = flags & 0xC0 != 0;
        // 9-bit two's-complement deltas: the sign bits live in the flags byte.
        let dx = i16::from(self.packet[1]) - ((i16::from(flags) << 4) & 0x100);
        let dy = i16::from(self.packet[2]) - ((i16::from(flags) << 3) & 0x100);
        let wheel = if self.has_wheel {
            // Low nibble is a signed 4-bit value; positive means towards the user.
            let z = ((self.packet[3] & 0x0F) ^ 0x08) as i8 - 8;
            -z
        } else {
            0
        };

        let mut buttons = Buttons::none();
        buttons.set(Button::Left, flags & 1 != 0);
        buttons.set(Button::Right, flags & 2 != 0);
        buttons.set(Button::Middle, flags & 4 != 0);
        Some(RawMouse {
            // PS/2 reports "up" as positive; screens grow downwards.
            dx: if overflow { 0 } else { dx },
            dy: if overflow { 0 } else { -dy },
            wheel,
            buttons,
        })
    }
}

/// What happened to the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    /// The pointer moved. With a button held this is a drag.
    Move,
    ButtonDown(Button),
    ButtonUp(Button),
    /// Wheel scrolled by this many notches, positive = up.
    Scroll(i32),
}

/// A pointer event at an absolute screen position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerEvent {
    pub kind: PointerKind,
    pub x: i32,
    pub y: i32,
    /// Buttons held *after* this event.
    pub buttons: Buttons,
}

impl PointerEvent {
    /// A move with at least one button held.
    pub fn is_drag(&self) -> bool {
        self.kind == PointerKind::Move && self.buttons.any()
    }
}

/// A report from an absolute pointing device (a tablet, or the emulator's
/// `vmmouse`): where the host pointer is, rather than how far it moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbsoluteMouse {
    /// Horizontal position, `0..=0xFFFF` across the whole screen.
    pub x: u32,
    /// Vertical position, `0..=0xFFFF` down the whole screen.
    pub y: u32,
    /// Wheel notches since the previous report, positive when scrolled up.
    pub wheel: i32,
    pub buttons: Buttons,
}

/// Up to five events produced by one packet (move, three buttons, wheel).
#[derive(Clone, Copy, Debug)]
pub struct PointerEvents {
    items: [PointerEvent; 5],
    len: usize,
}

impl PointerEvents {
    fn new() -> Self {
        let blank = PointerEvent { kind: PointerKind::Move, x: 0, y: 0, buttons: Buttons::none() };
        Self { items: [blank; 5], len: 0 }
    }

    fn push(&mut self, event: PointerEvent) {
        self.items[self.len] = event;
        self.len += 1;
    }

    pub fn as_slice(&self) -> &[PointerEvent] {
        &self.items[..self.len]
    }

    pub fn iter(&self) -> core::slice::Iter<'_, PointerEvent> {
        self.as_slice().iter()
    }
}

/// Pointer speed is expressed in sixteenths: 16 = one device count per pixel.
pub const SPEED_UNIT: i32 = 16;

/// Absolute pointer position derived from relative mouse packets, confined to
/// the screen.
#[derive(Debug)]
pub struct Pointer {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    buttons: Buttons,
    speed: i32,
    rem_x: i32,
    rem_y: i32,
}

impl Pointer {
    /// Creates a pointer centred on a `width` x `height` screen.
    pub fn new(width: i32, height: i32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        Self { x: width / 2, y: height / 2, width, height, buttons: Buttons::none(), speed: SPEED_UNIT, rem_x: 0, rem_y: 0 }
    }

    /// Changes the screen size, keeping the pointer inside it.
    pub fn set_bounds(&mut self, width: i32, height: i32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.x = self.x.clamp(0, self.width - 1);
        self.y = self.y.clamp(0, self.height - 1);
    }

    /// Sets pointer speed in [`SPEED_UNIT`] sixteenths (clamped to 4..=64).
    pub fn set_speed(&mut self, speed: i32) {
        self.speed = speed.clamp(4, 64);
    }

    pub fn speed(&self) -> i32 {
        self.speed
    }

    pub fn position(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    pub fn buttons(&self) -> Buttons {
        self.buttons
    }

    /// Applies a packet and returns the resulting events, in order: move,
    /// button changes (left, right, middle), scroll.
    pub fn apply(&mut self, raw: RawMouse) -> PointerEvents {
        let mut out = PointerEvents::new();

        let scaled_x = i32::from(raw.dx) * self.speed + self.rem_x;
        let scaled_y = i32::from(raw.dy) * self.speed + self.rem_y;
        let (step_x, step_y) = (scaled_x / SPEED_UNIT, scaled_y / SPEED_UNIT);
        self.rem_x = scaled_x % SPEED_UNIT;
        self.rem_y = scaled_y % SPEED_UNIT;

        let (old_x, old_y) = (self.x, self.y);
        self.x = (self.x + step_x).clamp(0, self.width - 1);
        self.y = (self.y + step_y).clamp(0, self.height - 1);
        // Motion pushing against an edge must not bank up and delay the
        // return stroke.
        if self.x != old_x + step_x {
            self.rem_x = 0;
        }
        if self.y != old_y + step_y {
            self.rem_y = 0;
        }
        if (self.x, self.y) != (old_x, old_y) {
            out.push(PointerEvent { kind: PointerKind::Move, x: self.x, y: self.y, buttons: self.buttons });
        }

        for button in [Button::Left, Button::Right, Button::Middle] {
            let now = raw.buttons.contains(button);
            if now != self.buttons.contains(button) {
                self.buttons.set(button, now);
                let kind = if now { PointerKind::ButtonDown(button) } else { PointerKind::ButtonUp(button) };
                out.push(PointerEvent { kind, x: self.x, y: self.y, buttons: self.buttons });
            }
        }

        if raw.wheel != 0 {
            out.push(PointerEvent { kind: PointerKind::Scroll(i32::from(raw.wheel)), x: self.x, y: self.y, buttons: self.buttons });
        }
        out
    }
}

impl Pointer {
    /// Applies an absolute report and returns the resulting events in the same
    /// order as [`apply`](Self::apply): move, button changes, scroll.
    ///
    /// The position is the report's fraction of the screen, so a pointer that
    /// has been driven by a relative device is simply replaced by the host's
    /// position; nothing accumulates and nothing drifts.
    pub fn apply_absolute(&mut self, report: AbsoluteMouse) -> PointerEvents {
        let mut out = PointerEvents::new();
        let scale = |value: u32, size: i32| -> i32 {
            // value / 65536 of the screen, so 0xFFFF lands on the last pixel.
            ((u64::from(value.min(0xFFFF)) * size as u64) >> 16) as i32
        };
        let (old_x, old_y) = (self.x, self.y);
        self.x = scale(report.x, self.width).clamp(0, self.width - 1);
        self.y = scale(report.y, self.height).clamp(0, self.height - 1);
        self.rem_x = 0;
        self.rem_y = 0;
        if (self.x, self.y) != (old_x, old_y) {
            out.push(PointerEvent { kind: PointerKind::Move, x: self.x, y: self.y, buttons: self.buttons });
        }
        for button in [Button::Left, Button::Right, Button::Middle] {
            let now = report.buttons.contains(button);
            if now != self.buttons.contains(button) {
                self.buttons.set(button, now);
                let kind = if now { PointerKind::ButtonDown(button) } else { PointerKind::ButtonUp(button) };
                out.push(PointerEvent { kind, x: self.x, y: self.y, buttons: self.buttons });
            }
        }
        if report.wheel != 0 {
            out.push(PointerEvent { kind: PointerKind::Scroll(report.wheel), x: self.x, y: self.y, buttons: self.buttons });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn absolute(x: u32, y: u32) -> AbsoluteMouse {
        AbsoluteMouse { x, y, wheel: 0, buttons: Buttons::none() }
    }

    #[test]
    fn absolute_reports_map_to_the_whole_screen() {
        let mut pointer = Pointer::new(1280, 800);
        // Corners and centre.
        pointer.apply_absolute(absolute(0, 0));
        assert_eq!(pointer.position(), (0, 0));
        pointer.apply_absolute(absolute(0xFFFF, 0xFFFF));
        assert_eq!(pointer.position(), (1279, 799));
        pointer.apply_absolute(absolute(0x8000, 0x8000));
        assert_eq!(pointer.position(), (640, 400));
        // Every pixel column is reachable exactly: the harness-style inverse
        // of the mapping lands back on the same pixel.
        for column in [0, 1, 7, 639, 640, 1278, 1279] {
            let report = ((column as u64 * 2 + 1) * 65536 / (1280 * 2)) as u32;
            pointer.apply_absolute(absolute(report, 0));
            assert_eq!(pointer.position().0, column, "report {report}");
        }
    }

    #[test]
    fn absolute_motion_replaces_any_relative_position() {
        let mut pointer = Pointer::new(800, 600);
        pointer.apply(RawMouse { dx: 50, dy: 50, wheel: 0, buttons: Buttons::none() });
        let events = pointer.apply_absolute(absolute(0x4000, 0x4000));
        assert_eq!(pointer.position(), (200, 150));
        assert_eq!(events.as_slice().len(), 1);
        assert_eq!(events.as_slice()[0].kind, PointerKind::Move);
        // The same position again produces no event.
        assert!(pointer.apply_absolute(absolute(0x4000, 0x4000)).as_slice().is_empty());
    }

    #[test]
    fn absolute_reports_generate_button_and_wheel_events_in_order() {
        let mut pointer = Pointer::new(1000, 1000);
        pointer.apply_absolute(absolute(0, 0)); // the pointer starts at the centre
        let mut buttons = Buttons::none();
        buttons.set(Button::Left, true);
        let events = pointer.apply_absolute(AbsoluteMouse { x: 0x8000, y: 0x8000, wheel: 2, buttons });
        let kinds: Vec<PointerKind> = events.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [PointerKind::Move, PointerKind::ButtonDown(Button::Left), PointerKind::Scroll(2)]);
        // The button event happens at the new position and reports the held buttons.
        assert!(events.as_slice()[1].buttons.left());
        assert_eq!((events.as_slice()[1].x, events.as_slice()[1].y), (500, 500));
        // Releasing without moving produces only the release.
        let release = pointer.apply_absolute(absolute(0x8000, 0x8000));
        assert_eq!(release.as_slice().len(), 1);
        assert_eq!(release.as_slice()[0].kind, PointerKind::ButtonUp(Button::Left));
    }

    #[test]
    fn out_of_range_absolute_values_stay_on_screen() {
        let mut pointer = Pointer::new(640, 480);
        pointer.apply_absolute(absolute(u32::MAX, u32::MAX));
        assert_eq!(pointer.position(), (639, 479));
        let mut tiny = Pointer::new(1, 1);
        tiny.apply_absolute(absolute(0xFFFF, 0xFFFF));
        assert_eq!(tiny.position(), (0, 0));
    }

    fn packet(flags: u8, dx: u8, dy: u8) -> [u8; 3] {
        [flags | 0x08, dx, dy]
    }

    fn decode3(bytes: &[u8]) -> Vec<RawMouse> {
        let mut d = MouseDecoder::new(false);
        bytes.iter().filter_map(|&b| d.feed(b)).collect()
    }

    #[test]
    fn decodes_positive_motion_and_flips_y() {
        // dx=+5, dy=+3 in PS/2 terms (up) -> screen dy = -3.
        let pkts = decode3(&packet(0, 5, 3));
        assert_eq!(pkts, [RawMouse { dx: 5, dy: -3, wheel: 0, buttons: Buttons::none() }]);
    }

    #[test]
    fn decodes_negative_motion_with_sign_bits() {
        // dx = -2 (0xFE + sign bit 0x10), dy = -1 (0xFF + sign bit 0x20).
        let pkts = decode3(&packet(0x30, 0xFE, 0xFF));
        assert_eq!((pkts[0].dx, pkts[0].dy), (-2, 1));
        // dx = -256 needs the sign bit with a zero low byte.
        let pkts = decode3(&packet(0x10, 0x00, 0x00));
        assert_eq!(pkts[0].dx, -256);
    }

    #[test]
    fn decodes_buttons() {
        let p = decode3(&packet(0b101, 0, 0))[0];
        assert!(p.buttons.left() && !p.buttons.right() && p.buttons.middle());
    }

    #[test]
    fn overflow_packets_do_not_move() {
        let p = decode3(&packet(0x40 | 0x10, 0x80, 0x10))[0];
        assert_eq!((p.dx, p.dy), (0, 0));
    }

    #[test]
    fn resynchronises_on_garbage() {
        // Stray bytes without bit 3 at a packet boundary are skipped.
        let mut bytes = vec![0x00, 0x01, 0x02];
        bytes.extend_from_slice(&packet(1, 7, 0));
        let pkts = decode3(&bytes);
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].dx, 7);
        assert!(pkts[0].buttons.left());
    }

    #[test]
    fn wheel_packets() {
        let mut d = MouseDecoder::new(true);
        let mut out = Vec::new();
        // Z = -1 (0xF -> low nibble 0b1111) means scrolled away from the user = up.
        for b in [0x08, 0, 0, 0x0F, 0x08, 0, 0, 0x01] {
            out.extend(d.feed(b));
        }
        assert_eq!(out[0].wheel, 1, "scroll up is positive");
        assert_eq!(out[1].wheel, -1, "scroll down is negative");
    }

    #[test]
    fn pointer_clamps_to_screen() {
        let mut p = Pointer::new(100, 50);
        assert_eq!(p.position(), (50, 25));
        p.apply(RawMouse { dx: 500, dy: 500, ..Default::default() });
        assert_eq!(p.position(), (99, 49));
        p.apply(RawMouse { dx: -1000, dy: -1000, ..Default::default() });
        assert_eq!(p.position(), (0, 0));
    }

    #[test]
    fn pointer_emits_ordered_events() {
        let mut p = Pointer::new(200, 200);
        let mut buttons = Buttons::none();
        buttons.set(Button::Left, true);
        let ev = p.apply(RawMouse { dx: 10, dy: -4, wheel: 2, buttons });
        let kinds: Vec<_> = ev.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [PointerKind::Move, PointerKind::ButtonDown(Button::Left), PointerKind::Scroll(2)]);
        assert_eq!(ev.as_slice()[0].x, 110);
        assert_eq!(ev.as_slice()[0].y, 96);
        // Subsequent motion with the button held is a drag.
        let ev = p.apply(RawMouse { dx: 3, dy: 0, wheel: 0, buttons });
        assert!(ev.as_slice()[0].is_drag());
        // Release.
        let ev = p.apply(RawMouse::default());
        assert_eq!(ev.as_slice().len(), 1);
        assert_eq!(ev.as_slice()[0].kind, PointerKind::ButtonUp(Button::Left));
    }

    #[test]
    fn no_event_when_nothing_changes() {
        let mut p = Pointer::new(10, 10);
        assert!(p.apply(RawMouse::default()).as_slice().is_empty());
        p.apply(RawMouse { dx: -50, dy: 0, ..Default::default() });
        // Pinned against the left edge: further pushes produce no events.
        assert!(p.apply(RawMouse { dx: -5, ..Default::default() }).as_slice().is_empty());
    }

    #[test]
    fn speed_scaling_keeps_fractions() {
        let mut p = Pointer::new(1000, 1000);
        p.set_speed(8); // half speed
        let start = p.position().0;
        for _ in 0..10 {
            p.apply(RawMouse { dx: 1, ..Default::default() });
        }
        assert_eq!(p.position().0 - start, 5, "ten half-speed counts move five pixels");
        p.set_speed(24); // 1.5x
        let start = p.position().0;
        for _ in 0..10 {
            p.apply(RawMouse { dx: 1, ..Default::default() });
        }
        assert_eq!(p.position().0 - start, 15);
    }

    #[test]
    fn edge_push_does_not_bank_motion() {
        let mut p = Pointer::new(10, 10);
        p.apply(RawMouse { dx: 100, ..Default::default() }); // pinned right
        let ev = p.apply(RawMouse { dx: -1, ..Default::default() });
        assert_eq!(ev.as_slice()[0].x, 8, "first move left starts from the edge immediately");
    }
}
