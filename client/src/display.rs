//! Window policy and host-confirmed display transitions. Only the transport
//! thread sends encrypted display requests and media offers.
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub hz: u32,
}

impl Mode {
    pub fn encode(self) -> crate::wire::Result<Vec<u8>> {
        crate::wire::virtual_display(self.width, self.height, self.scale, self.hz)
    }
}

#[cfg(target_os = "linux")]
mod policy {
    use super::*;

    pub struct WindowPolicy {
        sent: Mode,
        dynamic: bool,
        background: Option<u32>,
        candidate: Option<(Mode, Instant)>,
        last_change: Option<Instant>,
    }

    impl WindowPolicy {
        pub fn new(sent: Mode, dynamic: bool, background: Option<u32>) -> Self {
            Self {
                sent,
                dynamic,
                background,
                candidate: None,
                last_change: None,
            }
        }

        pub fn update(&mut self, geometry: [i32; 6], now: Instant) -> Option<Mode> {
            let [_, _, focused, visible, w, h] = geometry;
            let mut next = self.sent;
            let foreground = focused != 0 && visible != 0;
            if let Some(cap) = self.background {
                next.hz = if foreground {
                    60
                } else if visible == 0 {
                    1
                } else {
                    cap
                };
            }
            if self.dynamic && visible != 0 && w >= 320 && h >= 200 {
                // Use logical GLFW dimensions. Scaling the framebuffer again
                // would double the scale on a HiDPI viewer.
                let factor = (3840.0 / (w as f64 * next.scale))
                    .min(2160.0 / (h as f64 * next.scale))
                    .min(1.0);
                let even = |n: i32| ((n as f64 * factor) as u32 & !1).max(2);
                next.width = even(w);
                next.height = even(h);
            }
            // Restore the fast path immediately, even during a resize drag.
            if foreground && self.sent.hz != 60 {
                next = Mode {
                    hz: 60,
                    ..self.sent
                };
            } else if next == self.sent {
                self.candidate = None;
                return None;
            } else {
                let since = match self.candidate {
                    Some((candidate, since)) if candidate == next => since,
                    _ => {
                        self.candidate = Some((next, now));
                        return None;
                    }
                };
                if now.duration_since(since) < Duration::from_millis(300)
                    || self
                        .last_change
                        .is_some_and(|t| now.duration_since(t) < Duration::from_millis(750))
                {
                    return None;
                }
            }
            self.candidate = None;
            self.last_change = Some(now);
            self.sent = next;
            Some(next)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Layout {
        pub logical: (u32, u32),
        pub backing: (u32, u32),
    }

    pub struct Session {
        backing: (u32, u32),
        pub hz: u32,
        pending: Option<Instant>,
    }

    impl Session {
        pub fn new(backing: (u32, u32)) -> Self {
            Self {
                backing,
                hz: 60,
                pending: None,
            }
        }

        pub fn requested(&mut self, mode: Mode, now: Instant) {
            self.hz = mode.hz;
            self.pending = Some(now);
        }

        // A geometry change requires a fresh 0x1c, including unsolicited
        // changes. A rate-only request can return an identical layout or
        // no layout at all. In that case re-offer once after a short grace.
        pub fn reoffer(&mut self, layout: Option<Layout>, now: Instant) -> bool {
            if let Some(layout) = layout {
                let changed = self.backing != layout.backing;
                self.backing = layout.backing;
                return self.pending.take().is_some() || changed;
            }
            if self
                .pending
                .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(1))
            {
                self.pending = None;
                return true;
            }
            false
        }
    }
}
#[cfg(target_os = "linux")]
pub use policy::*;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    const INITIAL: Mode = Mode {
        width: 1920,
        height: 1080,
        scale: 2.,
        hz: 60,
    };

    #[test]
    fn drag_is_coalesced_and_clamped_without_repeating_the_request() {
        let start = Instant::now();
        let mut policy = WindowPolicy::new(INITIAL, true, None);
        let mut update =
            |ms, w, h| policy.update([0, 0, 1, 1, w, h], start + Duration::from_millis(ms));
        assert_eq!(update(0, 1300, 800), None);
        assert_eq!(update(250, 3000, 2000), None);
        assert_eq!(update(540, 3000, 2000), None);
        assert_eq!(
            update(550, 3000, 2000),
            Some(Mode {
                width: 1620,
                height: 1080,
                ..INITIAL
            })
        );
        assert_eq!(update(3000, 3000, 2000), None);
        assert_eq!(update(3100, 0, 0), None);
        assert_eq!(update(4000, 0, 0), None);
    }

    #[test]
    fn rate_changes_preserve_geometry_and_restore_immediately() {
        let start = Instant::now();
        let mut policy = WindowPolicy::new(INITIAL, false, Some(5));
        let mut update =
            |ms, f, v| policy.update([0, 0, f, v, 800, 600], start + Duration::from_millis(ms));
        assert_eq!(update(0, 0, 1), None);
        assert_eq!(update(100, 1, 1), None);
        assert_eq!(update(200, 0, 1), None);
        assert_eq!(update(500, 0, 1), Some(Mode { hz: 5, ..INITIAL }));
        assert_eq!(update(600, 0, 0), None);
        assert_eq!(update(1300, 0, 0), Some(Mode { hz: 1, ..INITIAL }));
        assert_eq!(update(1301, 1, 1), Some(INITIAL));
        assert_eq!(update(3000, 1, 1), None);
    }

    #[test]
    fn host_fallback_and_duplicate_layout_do_not_loop() {
        let start = Instant::now();
        let mut session = Session::new((3840, 2160));
        session.requested(
            Mode {
                width: 1600,
                height: 900,
                ..INITIAL
            },
            start,
        );
        assert!(!session.reoffer(None, start));
        let fallback = Layout {
            logical: (1280, 720),
            backing: (2560, 1440),
        };
        assert!(session.reoffer(Some(fallback), start));
        assert!(!session.reoffer(Some(fallback), start));
        assert!(!session.reoffer(None, start + Duration::from_secs(2)));
        session.requested(Mode { hz: 5, ..INITIAL }, start);
        assert!(session.reoffer(None, start + Duration::from_secs(1)));
        assert!(!session.reoffer(None, start + Duration::from_secs(2)));
        assert!(session.reoffer(
            Some(Layout {
                logical: (1920, 1080),
                backing: (3840, 2160)
            }),
            start + Duration::from_secs(3)
        ));
    }
}
