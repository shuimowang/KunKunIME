//! An uninterrupted left Ctrl + either Windows key, confirmed on the final
//! release. Only modifier pairing, time and focus identity are retained.
use std::time::Duration;

pub(crate) const LEFT_CTRL: u8 = 1;
pub(crate) const LEFT_WIN: u8 = 2;
pub(crate) const RIGHT_WIN: u8 = 4;
const TAP_LIMIT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VoiceFocus {
    pub token: u64,
    pub generation: u64,
    pub window: usize,
    pub control: usize,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Chord {
    held: u8,
    first_down: u32,
    focus: Option<VoiceFocus>,
    paired: bool,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub mask_win_release: bool,
    pub trigger: Option<VoiceFocus>,
}

impl Chord {
    pub fn interrupt(&mut self) {
        self.focus = None;
    }

    pub fn pending(&self) -> bool {
        self.held != 0
    }

    pub fn accepting_partner(&self, bit: u8) -> bool {
        self.focus.is_some() && !self.paired && self.held != 0 && self.held & bit == 0
    }

    pub fn key(&mut self, bit: u8, down: bool, time: u32, focus: Option<VoiceFocus>) -> Decision {
        let mut result = Decision::default();
        if self.held == 0 {
            if down {
                self.first_down = time;
                self.paired = false;
                self.focus = focus;
            }
        } else if focus != self.focus
            || time.wrapping_sub(self.first_down) > TAP_LIMIT.as_millis() as u32
        {
            self.interrupt();
        }
        if down {
            if self.held & bit != 0 {
                return result;
            } // auto-repeat
            if self.paired || (bit != LEFT_CTRL && self.held & (LEFT_WIN | RIGHT_WIN) != 0) {
                self.interrupt();
            } // re-press or both Windows keys
            self.held |= bit;
            if self.held == LEFT_CTRL | LEFT_WIN || self.held == LEFT_CTRL | RIGHT_WIN {
                self.paired = true;
            }
        } else if self.held & bit != 0 {
            self.held &= !bit;
            if self.paired && self.focus.is_some() {
                result.mask_win_release = bit != LEFT_CTRL;
                if self.held == 0 {
                    result.trigger = self.focus;
                }
            }
            if self.held == 0 {
                self.focus = None;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const F: Option<VoiceFocus> = Some(VoiceFocus {
        token: 9,
        generation: 43,
        window: 67,
        control: 68,
    });

    #[test]
    fn voice_chord_release_orders_and_both_win_keys() {
        for win in [LEFT_WIN, RIGHT_WIN] {
            for (first, second) in [(LEFT_CTRL, win), (win, LEFT_CTRL)] {
                for (up, last) in [(first, second), (second, first)] {
                    let mut s = Chord::default();
                    for (k, t) in [(first, 1), (second, 2), (second, 3)] {
                        assert_eq!(s.key(k, true, t, F), Decision::default());
                    }
                    assert_eq!(
                        s.key(up, false, 4, F),
                        Decision {
                            mask_win_release: up == win,
                            trigger: None
                        }
                    );
                    assert_eq!(
                        s.key(last, false, 5, F),
                        Decision {
                            mask_win_release: last == win,
                            trigger: F
                        }
                    );
                    assert_eq!(s.key(last, false, 6, F), Decision::default());
                }
            }
        }
    }

    #[test]
    fn voice_chord_cancel_on_other_input_or_stale_focus() {
        for case in 0..8 {
            let mut s = Chord::default();
            s.key(LEFT_CTRL, true, 1, F);
            s.key(LEFT_WIN, true, 2, F);
            match case {
                0 => s.interrupt(), // a third key or mouse button
                1 => {
                    s.key(RIGHT_WIN, true, 3, F);
                }
                2 => {
                    s.key(LEFT_CTRL, false, 3, F);
                    s.key(LEFT_CTRL, true, 4, F);
                }
                3 => {
                    s.key(LEFT_CTRL, true, 3, None);
                }
                4 => {
                    s.key(
                        LEFT_CTRL,
                        true,
                        3,
                        F.map(|f| VoiceFocus {
                            generation: f.generation + 1,
                            ..f
                        }),
                    );
                }
                5 => {
                    s.key(
                        LEFT_CTRL,
                        true,
                        3,
                        F.map(|f| VoiceFocus {
                            window: f.window + 1,
                            ..f
                        }),
                    );
                }
                6 => {
                    s.key(
                        LEFT_CTRL,
                        true,
                        3,
                        F.map(|f| VoiceFocus {
                            token: f.token + 1,
                            ..f
                        }),
                    );
                }
                _ => {
                    s.key(LEFT_CTRL, true, 503, F);
                }
            }
            let release = if case == 7 { 505 } else { 10 };
            assert_eq!(s.key(LEFT_WIN, false, release, F), Decision::default());
            assert_eq!(s.key(LEFT_CTRL, false, release + 1, F), Decision::default());
        }
        for key in [LEFT_CTRL, LEFT_WIN, RIGHT_WIN] {
            let mut s = Chord::default();
            s.key(key, true, 1, F);
            assert_eq!(s.key(key, false, 2, F), Decision::default());
        }
        let mut no_focus = Chord::default();
        no_focus.key(LEFT_CTRL, true, 1, None);
        no_focus.key(LEFT_WIN, true, 2, F);
        assert_eq!(no_focus.key(LEFT_WIN, false, 3, F), Decision::default());
        assert_eq!(no_focus.key(LEFT_CTRL, false, 4, F), Decision::default());

        let mut both_win = Chord::default();
        both_win.key(LEFT_WIN, true, 1, F);
        both_win.key(RIGHT_WIN, true, 2, F);
        both_win.key(RIGHT_WIN, false, 3, F);
        both_win.key(LEFT_CTRL, true, 4, F);
        assert_eq!(both_win.key(LEFT_WIN, false, 5, F), Decision::default());
        assert_eq!(both_win.key(LEFT_CTRL, false, 6, F), Decision::default());
    }
}
