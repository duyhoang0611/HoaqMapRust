//! Native HoaqMapRust camera-aim & sensitivity engine.
//!
//! Replaces the old CastKey aim logic completely with a clean, resolution-independent
//! 1:1 mouse-to-touch camera engine:
//! - Independent `sens_x` / `sens_y` in clean screen-fraction units (`1.0` = `0.0005` screen width/count).
//! - Aspect-aware vertical scaling so equal X/Y sensitivity produces equal physical glass travel.
//! - Zero artificial flick speed cap (only hardware-glitch sanity clamp).
//! - Atomic 1-packet contact swap (`slot 1 <-> slot 3`) at runway edges: zero dead frames, zero rubber-band.
//! - Safe right-side anchor clamp so fresh `UITouchPhaseBegan` never touches the joystick or iOS edge bar.
//! - Instant axis-reversal flush: reversing direction drops any leftover carry immediately.
//! - Gentle idle recenter (only after 1500 ms idle, large drift, and neither LMB nor RMB held).

use std::time::{Duration, Instant};

/// Normalized screen width travelled per raw mouse count when `sens_x = 1.0`.
/// At `sens_x = 1.0`, 1000 raw counts sweep exactly half the screen width (`0.50`).
pub const BASE_SCREEN_SPAN_PER_COUNT: f64 = 0.0005;

/// Sanity clamp on raw delta counts per tick to discard corrupt USB/driver spike packets.
pub const MAX_RAW_COUNTS_PER_TICK: f64 = 2000.0;

/// Smallest raw delta considered real movement.
pub const MOTION_EPS: f64 = 1e-4;

/// Active drag runway kept away from iOS Control Center, Home Bar, and edge-swipe gestures.
#[cfg(test)]
pub const RUNWAY_MIN_X: f64 = 0.08;
#[cfg(test)]
pub const RUNWAY_MAX_X: f64 = 0.94;
#[cfg(test)]
pub const RUNWAY_MIN_Y: f64 = 0.06;
#[cfg(test)]
pub const RUNWAY_MAX_Y: f64 = 0.94;

/// Minimum allowed size for the user-configurable camera-rotation limit box.
pub const MIN_ZONE_SPAN_X: f64 = 0.16;
pub const MIN_ZONE_SPAN_Y: f64 = 0.20;

/// Default right-side camera limit box (matches user request: right half of screen).
pub const DEFAULT_ZONE_MIN_X: f64 = 0.50;
pub const DEFAULT_ZONE_MAX_X: f64 = 0.95;
pub const DEFAULT_ZONE_MIN_Y: f64 = 0.06;
pub const DEFAULT_ZONE_MAX_Y: f64 = 0.94;

/// 2D exclusion hitbox around `mouse_left` so camera drags never trigger or block the fire button.
pub const FIRE_CLEAR_X: f64 = 0.075;
pub const FIRE_CLEAR_Y: f64 = 0.10;
pub const ANCHOR_EDGE_PAD_X: f64 = 0.04;
pub const ANCHOR_EDGE_PAD_Y: f64 = 0.06;

/// Camera-rotation limit rectangle and anchor clamp bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraZone {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
    pub anchor_min_x: f64,
    pub anchor_max_x: f64,
    pub anchor_min_y: f64,
    pub anchor_max_y: f64,
    pub fire_pos: Option<(f64, f64)>,
}

impl CameraZone {
    pub fn hits_fire(&self, x: f64, y: f64) -> bool {
        if let Some((fx, fy)) = self.fire_pos {
            (x - fx).abs() < FIRE_CLEAR_X && (y - fy).abs() < FIRE_CLEAR_Y
        } else {
            false
        }
    }

    pub fn clamp_anchor(&self, x: f64, y: f64) -> (f64, f64) {
        let mut ax = x.clamp(self.anchor_min_x, self.anchor_max_x);
        let mut ay = y.clamp(self.anchor_min_y, self.anchor_max_y);
        if self.hits_fire(ax, ay) {
            if let Some((fx, fy)) = self.fire_pos {
                // Nudge vertically away from fire button first, or horizontally if tighter.
                let up_y = (fy - FIRE_CLEAR_Y - 0.02).clamp(self.min_y + 0.02, self.max_y - 0.02);
                let dn_y = (fy + FIRE_CLEAR_Y + 0.02).clamp(self.min_y + 0.02, self.max_y - 0.02);
                let lt_x = (fx - FIRE_CLEAR_X - 0.02).clamp(self.min_x + 0.02, self.max_x - 0.02);
                if !self.hits_fire(ax, up_y) {
                    ay = up_y;
                } else if !self.hits_fire(ax, dn_y) {
                    ay = dn_y;
                } else if !self.hits_fire(lt_x, ay) {
                    ax = lt_x;
                }
            }
        }
        (ax, ay)
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    pub fn is_valid_point(&self, x: f64, y: f64) -> bool {
        self.contains(x, y) && !self.hits_fire(x, y)
    }
}

/// Minimum idle margin kept between post-swap carry landing point and runway boundary.
const SWAP_EDGE_MARGIN: f64 = 0.04;
/// Edge inset for directional opposite-side reset points (maximizes sweep distance per swap).
const RESET_PAD_X: f64 = 0.04;
const RESET_PAD_Y: f64 = 0.12;

/// Quiet idle recenter threshold: never triggers mid-fight or while aiming/firing.
pub const IDLE_RECENTER_DELAY: Duration = Duration::from_millis(1500);
pub const IDLE_RECENTER_MIN_DRIFT: f64 = 0.25;

pub const LOOK_SLOT_A: usize = 1;
pub const LOOK_SLOT_B: usize = 3;

/// Frame-rate-independent leaky-bucket delta filter.
/// Conserves 100% of total displacement; `smoothing = 0.0` is pure zero-lag 1:1 pass-through.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawDeltaFilter {
    carry_x: f64,
    carry_y: f64,
}

impl RawDeltaFilter {
    pub fn new() -> Self {
        Self {
            carry_x: 0.0,
            carry_y: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.carry_x = 0.0;
        self.carry_y = 0.0;
    }

    pub fn filter(&mut self, dx: f64, dy: f64, smoothing: f64, dt_secs: f64) -> (f64, f64) {
        let s = smoothing.clamp(0.0, 1.0);
        if s <= 0.001 {
            self.carry_x = 0.0;
            self.carry_y = 0.0;
            return (dx, dy);
        }
        // Drop accumulated lag immediately when the user snaps opposite on an axis.
        if dx * self.carry_x < 0.0 {
            self.carry_x = 0.0;
        }
        if dy * self.carry_y < 0.0 {
            self.carry_y = 0.0;
        }
        self.carry_x += dx;
        self.carry_y += dy;
        let tau = (s * 0.016).max(0.0005);
        let alpha = (1.0 - (-dt_secs.clamp(0.0005, 0.05) / tau).exp()).clamp(0.08, 1.0);
        let out_x = self.carry_x * alpha;
        let out_y = self.carry_y * alpha;
        self.carry_x -= out_x;
        self.carry_y -= out_y;
        if self.carry_x.abs() < 0.01 {
            self.carry_x = 0.0;
        }
        if self.carry_y.abs() < 0.01 {
            self.carry_y = 0.0;
        }
        (out_x, out_y)
    }

    #[cfg(test)]
    pub fn filter_120hz(&mut self, dx: f64, dy: f64, smoothing: f64) -> (f64, f64) {
        self.filter(dx, dy, smoothing, 1.0 / 120.0)
    }
}

/// Parameters fed per tick into `AimEngine::step`.
#[derive(Debug, Clone, Copy)]
pub struct AimParams {
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub sens_x: f64,
    pub sens_y: f64,
    pub invert_y: bool,
    pub mouse_accel: bool,
    /// Display aspect ratio (`long_side / short_side`), e.g. `2.165` on iPhone 11.
    pub aspect: f64,
    pub is_landscape: bool,
    /// User-configurable right-side camera-rotation limit rectangle (0..=1 normalized).
    pub zone_min_x: f64,
    pub zone_max_x: f64,
    pub zone_min_y: f64,
    pub zone_max_y: f64,
    /// Normalized position of `mouse_left` fire button so camera drags never enter its hitbox.
    pub fire_pos: Option<(f64, f64)>,
    /// When `true`, blocks idle recenter so ADS/firing drags are never interrupted.
    pub block_idle_recenter: bool,
}

impl AimParams {
    /// Returns the normalized right-side camera-rotation zone with 2D fire-button exclusion.
    pub fn camera_zone(&self) -> CameraZone {
        let min_x = self.zone_min_x.clamp(0.28, 0.98 - MIN_ZONE_SPAN_X);
        let max_x = self.zone_max_x.clamp(min_x + MIN_ZONE_SPAN_X, 0.98);
        let min_y = self.zone_min_y.clamp(0.02, 0.98 - MIN_ZONE_SPAN_Y);
        let max_y = self.zone_max_y.clamp(min_y + MIN_ZONE_SPAN_Y, 0.98);

        let anchor_min_x = (min_x + ANCHOR_EDGE_PAD_X).min(max_x - 0.02);
        let anchor_max_x = (max_x - ANCHOR_EDGE_PAD_X).max(anchor_min_x);
        let anchor_min_y = (min_y + ANCHOR_EDGE_PAD_Y).min(max_y - 0.02);
        let anchor_max_y = (max_y - ANCHOR_EDGE_PAD_Y).max(anchor_min_y);

        CameraZone {
            min_x,
            max_x,
            min_y,
            max_y,
            anchor_min_x,
            anchor_max_x,
            anchor_min_y,
            anchor_max_y,
            fire_pos: self.fire_pos,
        }
    }

    #[cfg(test)]
    pub fn safe_anchor(&self) -> (f64, f64) {
        self.camera_zone().clamp_anchor(self.anchor_x, self.anchor_y)
    }

    /// Converts raw mouse counts `(dx, dy)` to normalized screen displacement `(du, dv)`.
    /// Equal `sens_x == sens_y` yields identical physical distance on glass across both axes.
    pub fn counts_to_norm(&self, dx: f64, dy: f64) -> (f64, f64) {
        let clamped_x = dx.clamp(-MAX_RAW_COUNTS_PER_TICK, MAX_RAW_COUNTS_PER_TICK);
        let clamped_y = dy.clamp(-MAX_RAW_COUNTS_PER_TICK, MAX_RAW_COUNTS_PER_TICK);
        let accel = if self.mouse_accel {
            1.0 + (clamped_x.hypot(clamped_y) / 60.0).min(1.2)
        } else {
            1.0
        };
        let safe_aspect = self.aspect.clamp(1.0, 4.0);
        let screen_ratio = if self.is_landscape {
            safe_aspect
        } else {
            1.0 / safe_aspect
        };
        let y_sign = if self.invert_y { -1.0 } else { 1.0 };
        let du = clamped_x * accel * self.sens_x.clamp(0.05, 10.0) * BASE_SCREEN_SPAN_PER_COUNT;
        let dv = clamped_y
            * accel
            * self.sens_y.clamp(0.05, 10.0)
            * BASE_SCREEN_SPAN_PER_COUNT
            * screen_ratio
            * y_sign;
        (du, dv)
    }
}

/// Output of one `AimEngine::step` update.
#[derive(Debug, Clone, Copy)]
pub struct AimOutput {
    pub active_slot: usize,
    pub inactive_slot: usize,
    pub pos: (f64, f64),
}

/// Stateful camera-look touch controller using atomic 1-packet slot swaps (`1 <-> 3`).
#[derive(Debug, Clone)]
pub struct AimEngine {
    active: bool,
    active_slot: usize,
    pos: (f64, f64),
    virtual_pos: (f64, f64),
    pending_carry: (f64, f64),
    last_motion: Instant,
    swap_count: u32,
}

impl AimEngine {
    pub fn new(anchor_x: f64, anchor_y: f64) -> Self {
        let ax = anchor_x.clamp(DEFAULT_ZONE_MIN_X, DEFAULT_ZONE_MAX_X);
        let ay = anchor_y.clamp(DEFAULT_ZONE_MIN_Y, DEFAULT_ZONE_MAX_Y);
        Self {
            active: false,
            active_slot: LOOK_SLOT_A,
            pos: (ax, ay),
            virtual_pos: (0.0, 0.0),
            pending_carry: (0.0, 0.0),
            last_motion: Instant::now(),
            swap_count: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn active_slot(&self) -> usize {
        self.active_slot
    }

    pub fn inactive_slot(&self) -> usize {
        if self.active_slot == LOOK_SLOT_A {
            LOOK_SLOT_B
        } else {
            LOOK_SLOT_A
        }
    }

    #[cfg(test)]
    pub fn virtual_pos(&self) -> (f64, f64) {
        self.virtual_pos
    }

    pub fn has_pending_carry(&self) -> bool {
        self.pending_carry.0.abs() > 1e-9 || self.pending_carry.1.abs() > 1e-9
    }

    pub fn take_swaps(&mut self) -> u32 {
        let n = self.swap_count;
        self.swap_count = 0;
        n
    }

    /// Places the look contact cleanly down on `LOOK_SLOT_A` inside `camera_zone`.
    pub fn activate_in_zone(&mut self, anchor_x: f64, anchor_y: f64, zone: &CameraZone) -> AimOutput {
        let (ax, ay) = zone.clamp_anchor(anchor_x, anchor_y);
        self.active = true;
        self.active_slot = LOOK_SLOT_A;
        self.pos = (ax, ay);
        self.virtual_pos = (0.0, 0.0);
        self.pending_carry = (0.0, 0.0);
        self.last_motion = Instant::now();
        self.swap_count = 0;
        AimOutput {
            active_slot: self.active_slot,
            inactive_slot: self.inactive_slot(),
            pos: self.pos,
        }
    }

    /// Lifts camera control and clears all accumulated carry.
    pub fn reset_in_zone(&mut self, anchor_x: f64, anchor_y: f64, zone: &CameraZone) {
        let (ax, ay) = zone.clamp_anchor(anchor_x, anchor_y);
        self.active = false;
        self.active_slot = LOOK_SLOT_A;
        self.pos = (ax, ay);
        self.virtual_pos = (0.0, 0.0);
        self.pending_carry = (0.0, 0.0);
        self.swap_count = 0;
    }

    #[cfg(test)]
    pub fn activate(&mut self, anchor_x: f64, anchor_y: f64) -> AimOutput {
        let z = CameraZone {
            min_x: RUNWAY_MIN_X,
            max_x: RUNWAY_MAX_X,
            min_y: RUNWAY_MIN_Y,
            max_y: RUNWAY_MAX_Y,
            anchor_min_x: 0.44,
            anchor_max_x: 0.80,
            anchor_min_y: 0.18,
            anchor_max_y: 0.82,
            fire_pos: None,
        };
        self.activate_in_zone(anchor_x, anchor_y, &z)
    }

    /// Advances the look finger by `(dx, dy)` raw mouse counts strictly inside `params.camera_zone()`.
    /// At zone boundaries, performs an atomic 1-packet slot swap (`1 <-> 3`) back to `anchor`
    /// while carrying the step inside post-swap headroom so the next tick resumes seamlessly.
    pub fn step(&mut self, dx: f64, dy: f64, params: &AimParams) -> AimOutput {
        let zone = params.camera_zone();
        let (anchor_x, anchor_y) = zone.clamp_anchor(params.anchor_x, params.anchor_y);
        if !self.active {
            return self.activate_in_zone(params.anchor_x, params.anchor_y, &zone);
        }

        let now = Instant::now();
        let has_raw = dx.abs() > MOTION_EPS || dy.abs() > MOTION_EPS;
        let (du, dv) = if has_raw {
            params.counts_to_norm(dx, dy)
        } else {
            (0.0, 0.0)
        };

        if has_raw {
            self.virtual_pos.0 += du;
            self.virtual_pos.1 += dv;
            // Reversing direction on an axis discards any stale carry immediately (1:1 snap feel).
            if du * self.pending_carry.0 < 0.0 {
                self.pending_carry.0 = 0.0;
            }
            if dv * self.pending_carry.1 < 0.0 {
                self.pending_carry.1 = 0.0;
            }
        }

        let total_du = du + self.pending_carry.0;
        let total_dv = dv + self.pending_carry.1;
        self.pending_carry = (0.0, 0.0);

        if total_du.abs() > 1e-7 || total_dv.abs() > 1e-7 {
            self.last_motion = now;
            let next_x = self.pos.0 + total_du;
            let next_y = self.pos.1 + total_dv;

            let hit_edge = !zone.is_valid_point(next_x, next_y);

            if hit_edge {
                // Atomic 1-packet swap to the opposite clear side of the camera zone
                // along the current drag direction to maximize sweep runway per swap.
                let mut reset_x = if total_du > 1e-4 {
                    (zone.min_x + RESET_PAD_X).min(anchor_x)
                } else if total_du < -1e-4 {
                    (zone.max_x - RESET_PAD_X).max(anchor_x)
                } else {
                    anchor_x
                };
                let mut reset_y = if total_dv > 1e-4 {
                    (zone.min_y + RESET_PAD_Y).min(anchor_y)
                } else if total_dv < -1e-4 {
                    (zone.max_y - RESET_PAD_Y).max(anchor_y)
                } else {
                    anchor_y
                };
                if zone.hits_fire(reset_x, reset_y) {
                    reset_x = anchor_x;
                    reset_y = anchor_y;
                }

                self.active_slot = self.inactive_slot();
                self.pos = (reset_x, reset_y);
                self.swap_count = self.swap_count.saturating_add(1);

                // Bound carry to at most half the remaining runway from (reset_x, reset_y)
                // so fast continuous sweeps never bounce into back-to-back swaps every tick.
                let max_pos_x = ((zone.max_x - reset_x - SWAP_EDGE_MARGIN) * 0.5).max(0.02);
                let max_neg_x = ((reset_x - zone.min_x - SWAP_EDGE_MARGIN) * 0.5).max(0.02);
                let max_pos_y = ((zone.max_y - reset_y - SWAP_EDGE_MARGIN) * 0.5).max(0.02);
                let max_neg_y = ((reset_y - zone.min_y - SWAP_EDGE_MARGIN) * 0.5).max(0.02);
                self.pending_carry = (
                    total_du.clamp(-max_neg_x, max_pos_x),
                    total_dv.clamp(-max_neg_y, max_pos_y),
                );
            } else {
                self.pos = (next_x, next_y);
            }
        } else if !params.block_idle_recenter {
            let drift = (self.pos.0 - anchor_x)
                .abs()
                .max((self.pos.1 - anchor_y).abs());
            if drift > IDLE_RECENTER_MIN_DRIFT && self.last_motion.elapsed() >= IDLE_RECENTER_DELAY {
                self.active_slot = self.inactive_slot();
                self.pos = (anchor_x, anchor_y);
                self.last_motion = now;
                self.swap_count = self.swap_count.saturating_add(1);
            }
        } else if !zone.is_valid_point(self.pos.0, self.pos.1) {
            // If profile fire button or camera zone moved while locked, immediately pull clear.
            self.active_slot = self.inactive_slot();
            self.pos = (anchor_x, anchor_y);
            self.last_motion = now;
            self.swap_count = self.swap_count.saturating_add(1);
        }

        AimOutput {
            active_slot: self.active_slot,
            inactive_slot: self.inactive_slot(),
            pos: self.pos,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landscape_params() -> AimParams {
        AimParams {
            anchor_x: 0.65,
            anchor_y: 0.50,
            sens_x: 1.0,
            sens_y: 0.65,
            invert_y: false,
            mouse_accel: false,
            aspect: 2.165,
            is_landscape: true,
            zone_min_x: 0.32,
            zone_max_x: 0.94,
            zone_min_y: 0.06,
            zone_max_y: 0.94,
            fire_pos: None,
            block_idle_recenter: false,
        }
    }

    #[test]
    fn test_filter_raw_bypass_and_conservation() {
        let mut f = RawDeltaFilter::new();
        assert_eq!(f.filter_120hz(15.0, -7.5, 0.0), (15.0, -7.5));
        assert_eq!(f.filter_120hz(0.0, 0.0, 0.0), (0.0, 0.0));

        let mut sum_x = 0.0;
        let (x0, _) = f.filter_120hz(20.0, 0.0, 0.6);
        assert!(x0 > 0.0 && x0 < 20.0);
        sum_x += x0;
        for _ in 0..40 {
            let (xi, _) = f.filter_120hz(0.0, 0.0, 0.6);
            sum_x += xi;
        }
        assert!((sum_x - 20.0).abs() < 0.05);

        // Instant reversal discards stale carry
        let _ = f.filter_120hz(50.0, 0.0, 0.8);
        let (rev, _) = f.filter_120hz(-10.0, 0.0, 0.8);
        assert!(rev < 0.0);
    }

    #[test]
    fn test_aspect_corrected_equal_physical_travel() {
        let mut p = landscape_params();
        p.sens_x = 1.0;
        p.sens_y = 1.0;
        let (du, dv) = p.counts_to_norm(100.0, 100.0);
        // On a 2.165:1 screen, normalized Y travel is 2.165x normalized X travel = equal glass px.
        assert!((du - 0.05).abs() < 1e-12);
        assert!((dv / du - 2.165).abs() < 1e-12);
    }

    #[test]
    fn test_anchor_clamped_to_right_camera_zone() {
        let p = AimParams {
            anchor_x: 0.10, // mistakenly placed on left joystick
            anchor_y: 0.98, // mistakenly placed on iOS home bar
            zone_min_x: 0.50,
            zone_max_x: 0.95,
            zone_min_y: 0.06,
            zone_max_y: 0.94,
            ..landscape_params()
        };
        let z = p.camera_zone();
        let (ax, ay) = p.safe_anchor();
        assert!(ax >= z.anchor_min_x && ay <= z.anchor_max_y);
        assert!(z.contains(ax, ay));
    }

    #[test]
    fn test_no_artificial_flick_cap_and_atomic_edge_swap() {
        let p = landscape_params();
        let mut engine = AimEngine::new(p.anchor_x, p.anchor_y);
        let o0 = engine.activate(p.anchor_x, p.anchor_y);
        assert_eq!(o0.active_slot, LOOK_SLOT_A);
        assert_eq!(o0.pos, (0.65, 0.50));

        // Large single flick inside runway (400 counts = 0.20 > old 0.16 cap) lands in ONE tick!
        let o1 = engine.step(400.0, 0.0, &p);
        assert_eq!(o1.active_slot, LOOK_SLOT_A);
        assert!((o1.pos.0 - 0.85).abs() < 1e-12);
        assert!(!engine.has_pending_carry());

        // Cross RUNWAY_MAX_X (0.94): atomic 1-packet swap to slot 3 at opposite side of zone.
        let o2 = engine.step(300.0, 0.0, &p);
        assert_eq!(o2.active_slot, LOOK_SLOT_B);
        assert_eq!(o2.inactive_slot, LOOK_SLOT_A);
        assert!(o2.pos.0 <= p.camera_zone().min_x + RESET_PAD_X + 1e-9);
        assert!(engine.has_pending_carry());
        assert_eq!(engine.take_swaps(), 1);

        // Next tick flushes carry cleanly WITHOUT bouncing into another swap.
        let o3 = engine.step(0.0, 0.0, &p);
        assert_eq!(o3.active_slot, LOOK_SLOT_B);
        assert!(o3.pos.0 > o2.pos.0 && o3.pos.0 <= RUNWAY_MAX_X - SWAP_EDGE_MARGIN + 1e-9);
        assert!(!engine.has_pending_carry());
        assert_eq!(engine.take_swaps(), 0);
        assert!((engine.virtual_pos().0 - 0.35).abs() < 1e-12);
    }

    #[test]
    fn test_continuous_right_sweep_with_right_fire_button_has_low_swaps() {
        let p = AimParams {
            anchor_x: 0.654,
            anchor_y: 0.566,
            fire_pos: Some((0.816, 0.701)),
            ..landscape_params()
        };
        let mut engine = AimEngine::new(p.anchor_x, p.anchor_y);
        let z = p.camera_zone();
        engine.activate_in_zone(p.anchor_x, p.anchor_y, &z);
        // 10 consecutive ticks of +80 counts (+0.04 each = +0.40 total) must trigger <= 2 swaps, NOT 8+!
        for _ in 0..10 {
            let o = engine.step(80.0, 0.0, &p);
            assert!(z.contains(o.pos.0, o.pos.1));
        }
        let swaps = engine.take_swaps();
        assert!(swaps <= 2, "expected <= 2 swaps during +0.40 sweep, got {swaps}");
    }

    #[test]
    fn test_idle_recenter_respects_firing_and_swap_is_atomic() {
        let mut p = landscape_params();
        let mut engine = AimEngine::new(p.anchor_x, p.anchor_y);
        engine.activate(p.anchor_x, p.anchor_y);
        // Drift 0.28 > IDLE_RECENTER_MIN_DRIFT (0.25)
        let o1 = engine.step(-560.0, 0.0, &p);
        assert_eq!(o1.active_slot, LOOK_SLOT_A);
        assert!((o1.pos.0 - 0.37).abs() < 1e-12);

        // Force elapsed past IDLE_RECENTER_DELAY
        engine.last_motion = Instant::now() - Duration::from_millis(1600);
        p.block_idle_recenter = true;
        let blocked = engine.step(0.0, 0.0, &p);
        assert_eq!(blocked.active_slot, LOOK_SLOT_A);
        assert_eq!(blocked.pos, o1.pos);

        // Release fire/ADS -> atomic swap straight back to anchor (zero dead tick!)
        p.block_idle_recenter = false;
        let rec = engine.step(0.0, 0.0, &p);
        assert_eq!(rec.active_slot, LOOK_SLOT_B);
        assert_eq!(rec.pos, (p.anchor_x, p.anchor_y));
        assert_eq!(engine.take_swaps(), 1);
    }

    #[test]
    fn test_camera_zone_separates_left_and_right_fire_buttons() {
        let left = AimParams {
            zone_min_x: 0.50,
            zone_max_x: 0.95,
            fire_pos: Some((0.14, 0.58)),
            ..landscape_params()
        };
        let zl = left.camera_zone();
        assert!(zl.min_x >= 0.50);
        assert!(!zl.is_valid_point(0.14, 0.58));

        // Right-side camera zone allows aiming at (0.8888, 0.5009) while excluding fire button (0.8254, 0.7140)
        let right = AimParams {
            anchor_x: 0.8888,
            anchor_y: 0.5009,
            zone_min_x: 0.50,
            zone_max_x: 0.95,
            fire_pos: Some((0.8254, 0.7140)),
            ..landscape_params()
        };
        let zr = right.camera_zone();
        assert!(zr.is_valid_point(0.8888, 0.5009));
        assert!(!zr.is_valid_point(0.8254, 0.7140));
        assert!(zr.hits_fire(0.8254, 0.7140));
    }
}
