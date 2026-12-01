use stoat_input::{Button, Buttons, Key, PointerKind};
use stoat_ui::UiEvent;

/// Persistent held state and per-frame edges. Auto-repeat never generates a
/// second press edge. Focus loss and queue overflow release every held input.
pub struct InputState {
    down: [bool; Key::COUNT],
    pressed: [bool; Key::COUNT],
    released: [bool; Key::COUNT],
    pub focused: bool,
    pub buttons: Buttons,
    pub buttons_pressed: Buttons,
    pub buttons_released: Buttons,
    pub pointer: Option<(i32, i32)>,
    /// Difference between delivered client coordinates, not raw relative input.
    /// Movement stops at desktop/window edges; there is no pointer lock yet.
    pub pointer_delta: (i32, i32),
    pub scroll: i32,
    pub overflow_count: u64,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            down: [false; Key::COUNT],
            pressed: [false; Key::COUNT],
            released: [false; Key::COUNT],
            focused: false,
            buttons: Buttons::none(),
            buttons_pressed: Buttons::none(),
            buttons_released: Buttons::none(),
            pointer: None,
            pointer_delta: (0, 0),
            scroll: 0,
            overflow_count: 0,
        }
    }
}

impl InputState {
    /// Clear edges before polling a new frame's events. Held state persists.
    pub fn begin_frame(&mut self) {
        self.pressed.fill(false);
        self.released.fill(false);
        self.buttons_pressed = Buttons::none();
        self.buttons_released = Buttons::none();
        self.pointer_delta = (0, 0);
        self.scroll = 0;
    }

    pub fn down(&self, key: Key) -> bool {
        self.down[key as usize]
    }

    pub fn pressed(&self, key: Key) -> bool {
        self.pressed[key as usize]
    }

    pub fn released(&self, key: Key) -> bool {
        self.released[key as usize]
    }

    pub fn handle(&mut self, event: UiEvent) {
        match event {
            UiEvent::Key(event) => {
                let index = event.key as usize;
                if event.pressed && !self.down[index] && !event.repeat {
                    self.pressed[index] = true;
                }
                if !event.pressed && self.down[index] {
                    self.released[index] = true;
                }
                self.down[index] = event.pressed;
            }
            UiEvent::Pointer(event) => {
                for button in [Button::Left, Button::Right, Button::Middle] {
                    let before = self.buttons.contains(button);
                    let after = event.buttons.contains(button);
                    if after && !before {
                        self.buttons_pressed.set(button, true);
                    }
                    if before && !after {
                        self.buttons_released.set(button, true);
                    }
                }
                self.buttons = event.buttons;
                if let Some((x, y)) = self.pointer {
                    self.pointer_delta.0 = self.pointer_delta.0.saturating_add(event.x.saturating_sub(x));
                    self.pointer_delta.1 = self.pointer_delta.1.saturating_add(event.y.saturating_sub(y));
                }
                self.pointer = Some((event.x, event.y));
                if let PointerKind::Scroll(amount) = event.kind {
                    self.scroll = self.scroll.saturating_add(amount);
                }
            }
            UiEvent::FocusChanged(focused) => {
                self.focused = focused;
                if !focused {
                    self.release_all();
                }
            }
            UiEvent::Overflow(count) => {
                self.overflow_count = self.overflow_count.saturating_add(u64::from(count));
                self.release_all();
            }
            UiEvent::PointerLeft => {
                self.release_buttons();
                self.pointer = None;
            }
            UiEvent::Close => self.release_all(),
            _ => {}
        }
    }

    pub fn release_all(&mut self) {
        self.pressed.fill(false);
        for index in 0..Key::COUNT {
            self.released[index] |= self.down[index];
            self.down[index] = false;
        }
        self.release_buttons();
        self.pointer = None;
        self.pointer_delta = (0, 0);
        self.scroll = 0;
    }

    fn release_buttons(&mut self) {
        self.buttons_pressed = Buttons::none();
        for button in [Button::Left, Button::Right, Button::Middle] {
            if self.buttons.contains(button) {
                self.buttons_released.set(button, true);
            }
        }
        self.buttons = Buttons::none();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::{KeyEvent, Modifiers, PointerEvent};

    fn key(key: Key, pressed: bool, repeat: bool) -> UiEvent {
        UiEvent::Key(KeyEvent { key, pressed, repeat, modifiers: Modifiers::empty(), character: None })
    }

    #[test]
    fn edges_ignore_repeat_and_focus_loss_releases_all() {
        let mut input = InputState::default();
        input.handle(key(Key::W, true, false));
        assert!(input.down(Key::W) && input.pressed(Key::W));
        input.begin_frame();
        input.handle(key(Key::W, true, true));
        assert!(input.down(Key::W) && !input.pressed(Key::W));
        input.handle(UiEvent::FocusChanged(false));
        assert!(!input.down(Key::W) && input.released(Key::W));
        assert!(!input.pressed(Key::W));
        input.begin_frame();
        assert!(!input.released(Key::W));
    }

    #[test]
    fn overflow_cannot_leave_buttons_or_keys_stuck() {
        let mut input = InputState::default();
        input.handle(key(Key::Space, true, false));
        let mut buttons = Buttons::none();
        buttons.set(Button::Left, true);
        input.handle(UiEvent::Pointer(PointerEvent { x: 10, y: 15, buttons, kind: PointerKind::ButtonDown(Button::Left) }));
        input.handle(UiEvent::Overflow(3));
        assert!(!input.down(Key::Space));
        assert!(input.released(Key::Space));
        assert!(!input.buttons.any());
        assert!(input.buttons_released.left());
        assert_eq!(input.overflow_count, 3);
    }

    #[test]
    fn reentering_pointer_does_not_add_a_jump() {
        let mut input = InputState::default();
        let event = |x, y| UiEvent::Pointer(PointerEvent { x, y, buttons: Buttons::none(), kind: PointerKind::Move });
        input.handle(event(10, 15));
        input.handle(event(13, 11));
        assert_eq!(input.pointer_delta, (3, -4));
        input.begin_frame();
        input.handle(UiEvent::PointerLeft);
        input.handle(event(100, 80));
        assert_eq!(input.pointer_delta, (0, 0));
    }

    #[test]
    fn pointer_exit_releases_buttons_without_releasing_keyboard() {
        let mut input = InputState::default();
        input.handle(key(Key::W, true, false));
        let mut buttons = Buttons::none();
        buttons.set(Button::Right, true);
        input.handle(UiEvent::Pointer(PointerEvent { x: 10, y: 15, buttons, kind: PointerKind::ButtonDown(Button::Right) }));
        input.handle(UiEvent::PointerLeft);
        assert!(input.down(Key::W));
        assert!(!input.buttons.any());
        assert!(input.buttons_released.right());
        assert!(!input.buttons_pressed.any());
    }
}
