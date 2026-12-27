use crate::config::{ActionKind, Config, Edge};
use crate::raw_input::{TouchContact, TouchFrame};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum GestureEvent {
    /// Positive direction = Up (for vertical edges) or Right (for horizontal edges).
    Step { edge: Edge, direction: i32 },
    /// Fired when an active gesture finishes (finger lifted or cancelled).
    End { edge: Edge },
}

#[derive(Debug, Clone)]
enum State {
    Idle,
    Arming {
        edge: Edge,
        contact_id: u32,
        start_x: f32,
        start_y: f32,
    },
    Active {
        edge: Edge,
        contact_id: u32,
        last_axis: f32,
        accum: f32,
    },
    /// Touch started outside an edge zone or swiped inward; ignore until finger lifts.
    Ignored,
    /// Two or more fingers touched down; ignore until all fingers lift.
    MultiTouchWait,
}

pub struct GestureEngine {
    state: State,
    last_event_time: Instant,
    enabled: bool,
    inspect_mode: bool,
}

impl GestureEngine {
    pub fn new(enabled: bool, inspect_mode: bool) -> Self {
        Self {
            state: State::Idle,
            last_event_time: Instant::now(),
            enabled,
            inspect_mode,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Option<GestureEvent> {
        self.enabled = enabled;
        if !enabled {
            return self.reset();
        }
        None
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn should_suppress_cursor(&self, config: &Config) -> bool {
        if !self.enabled || !config.general.suppress_cursor {
            return false;
        }
        matches!(self.state, State::Arming { .. } | State::Active { .. })
    }

    pub fn is_arming(&self) -> bool {
        matches!(self.state, State::Arming { .. })
    }

    pub fn check_timeout(&mut self, config: &Config) -> Option<GestureEvent> {
        if matches!(self.state, State::Arming { .. } | State::Active { .. }) {
            let timeout = Duration::from_millis(config.general.safety_timeout_ms.max(100));
            if self.last_event_time.elapsed() > timeout {
                if self.inspect_mode {
                    println!("[GESTURE] Safety timeout -> Idle");
                }
                return self.reset();
            }
        }
        None
    }

    pub fn reset(&mut self) -> Option<GestureEvent> {
        let end_evt = match self.state {
            State::Active { edge, .. } => Some(GestureEvent::End { edge }),
            _ => None,
        };
        self.state = State::Idle;
        end_evt
    }

    pub fn process_frame(&mut self, frame: &TouchFrame, config: &Config) -> Vec<GestureEvent> {
        self.last_event_time = Instant::now();
        let mut events = Vec::new();

        if !self.enabled {
            if let Some(evt) = self.reset() {
                events.push(evt);
            }
            return events;
        }

        // Active touching fingers in this frame
        let active: Vec<TouchContact> = frame
            .contacts
            .iter()
            .copied()
            .filter(|c| c.tip_down)
            .collect();

        if self.inspect_mode {
            if active.is_empty() {
                println!("[TOUCH] lifted (0 active)");
            } else {
                for c in &active {
                    println!(
                        "[TOUCH] id={} x={:.3} y={:.3} conf={}",
                        c.id, c.x, c.y, c.confident
                    );
                }
            }
        }

        // All fingers lifted -> reset state cleanly
        if active.is_empty() {
            if let Some(evt) = self.reset() {
                events.push(evt);
            }
            return events;
        }

        // Multi-touch (2+ fingers) -> immediately yield to native Windows gestures
        if active.len() > 1 {
            if let Some(evt) = self.reset() {
                events.push(evt);
            }
            self.state = State::MultiTouchWait;
            return events;
        }

        let touch = active[0];

        match self.state.clone() {
            State::MultiTouchWait | State::Ignored => {}

            State::Idle => {
                if let Some(edge) = detect_edge_zone(touch.x, touch.y, config) {
                    if self.inspect_mode {
                        println!(
                            "[GESTURE] Arming on {} edge (x={:.3}, y={:.3})",
                            edge.name(),
                            touch.x,
                            touch.y
                        );
                    }
                    self.state = State::Arming {
                        edge,
                        contact_id: touch.id,
                        start_x: touch.x,
                        start_y: touch.y,
                    };
                } else {
                    self.state = State::Ignored;
                }
            }

            State::Arming {
                edge,
                contact_id,
                start_x,
                start_y,
            } => {
                if touch.id != contact_id {
                    self.state = State::Ignored;
                    return events;
                }

                let dx = touch.x - start_x;
                let dy = touch.y - start_y;
                let thresh = config.general.activation_threshold.max(0.005);

                let (along, across) = if edge.is_vertical() {
                    (dy.abs(), dx.abs())
                } else {
                    (dx.abs(), dy.abs())
                };

                // Check if user swiped inward out of the edge band before locking in
                let still_in_zone = is_within_edge_band(touch.x, touch.y, edge, config, 1.35);
                if !still_in_zone || (across >= thresh && across > along * 1.1) {
                    if self.inspect_mode {
                        println!("[GESTURE] Cancelled arming on {} edge -> normal cursor", edge.name());
                    }
                    self.state = State::Ignored;
                    return events;
                }

                if along >= thresh && along >= across * 1.1 {
                    let axis = if edge.is_vertical() { touch.y } else { touch.x };
                    if self.inspect_mode {
                        println!("[GESTURE] Activated {} edge!", edge.name());
                    }
                    // Seed initial delta from start so the first step responds quickly
                    let edge_cfg = config.edge(edge);
                    let mut initial_delta = if edge.is_vertical() {
                        -(touch.y - start_y)
                    } else {
                        touch.x - start_x
                    };
                    if edge_cfg.invert {
                        initial_delta = -initial_delta;
                    }

                    let mut accum = initial_delta;
                    let step = edge_cfg.step_size.max(0.005);
                    while accum >= step {
                        accum -= step;
                        events.push(GestureEvent::Step { edge, direction: 1 });
                    }
                    while accum <= -step {
                        accum += step;
                        events.push(GestureEvent::Step {
                            edge,
                            direction: -1,
                        });
                    }

                    self.state = State::Active {
                        edge,
                        contact_id,
                        last_axis: axis,
                        accum,
                    };
                }
            }

            State::Active {
                edge,
                contact_id,
                last_axis,
                mut accum,
            } => {
                if touch.id != contact_id {
                    if let Some(evt) = self.reset() {
                        events.push(evt);
                    }
                    self.state = State::Ignored;
                    return events;
                }

                let edge_cfg = config.edge(edge);
                let axis = if edge.is_vertical() { touch.y } else { touch.x };

                // Vertical edges: sliding UP (decreasing y) is +1
                // Horizontal edges: sliding RIGHT (increasing x) is +1
                let mut delta = if edge.is_vertical() {
                    -(axis - last_axis)
                } else {
                    axis - last_axis
                };
                if edge_cfg.invert {
                    delta = -delta;
                }

                accum += delta;
                let step = edge_cfg.step_size.max(0.005);

                while accum >= step {
                    accum -= step;
                    events.push(GestureEvent::Step { edge, direction: 1 });
                }
                while accum <= -step {
                    accum += step;
                    events.push(GestureEvent::Step {
                        edge,
                        direction: -1,
                    });
                }

                self.state = State::Active {
                    edge,
                    contact_id,
                    last_axis: axis,
                    accum,
                };
            }
        }

        events
    }
}

fn edge_is_active(edge: Edge, config: &Config) -> bool {
    let cfg = config.edge(edge);
    cfg.enabled && cfg.action != ActionKind::None && cfg.zone_size > 0.0
}

fn detect_edge_zone(x: f32, y: f32, config: &Config) -> Option<Edge> {
    let dz = config.general.corner_deadzone.clamp(0.0, 0.25);

    if edge_is_active(Edge::Right, config)
        && x >= (1.0 - config.edges.right.zone_size)
        && y >= dz
        && y <= (1.0 - dz)
    {
        return Some(Edge::Right);
    }
    if edge_is_active(Edge::Left, config)
        && x <= config.edges.left.zone_size
        && y >= dz
        && y <= (1.0 - dz)
    {
        return Some(Edge::Left);
    }
    if edge_is_active(Edge::Top, config)
        && y <= config.edges.top.zone_size
        && x >= dz
        && x <= (1.0 - dz)
    {
        return Some(Edge::Top);
    }
    None
}

fn is_within_edge_band(x: f32, y: f32, edge: Edge, config: &Config, slack: f32) -> bool {
    let z = (config.edge(edge).zone_size * slack).min(0.45);
    match edge {
        Edge::Left => x <= z,
        Edge::Right => x >= (1.0 - z),
        Edge::Top => y <= z,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_one(id: u32, x: f32, y: f32) -> TouchFrame {
        TouchFrame {
            contacts: vec![TouchContact {
                id,
                x,
                y,
                tip_down: true,
                confident: true,
            }],
        }
    }

    fn frame_empty() -> TouchFrame {
        TouchFrame { contacts: vec![] }
    }

    #[test]
    fn right_edge_slide_up_triggers_volume_steps() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        // Touch down on right edge (x = 0.95, y = 0.70)
        let evts = engine.process_frame(&frame_one(1, 0.95, 0.70), &cfg);
        assert!(evts.is_empty());
        assert!(engine.should_suppress_cursor(&cfg));

        // Slide up past activation threshold + several steps
        let evts = engine.process_frame(&frame_one(1, 0.95, 0.60), &cfg);
        assert!(engine.should_suppress_cursor(&cfg));
        assert!(evts
            .iter()
            .all(|e| matches!(e, GestureEvent::Step { edge: Edge::Right, direction: 1 })));
        assert!(evts.len() >= 3);

        // Lift finger -> End event and cursor released
        let evts = engine.process_frame(&frame_empty(), &cfg);
        assert!(matches!(evts.as_slice(), [GestureEvent::End { edge: Edge::Right }]));
        assert!(!engine.should_suppress_cursor(&cfg));
    }

    #[test]
    fn inward_swipe_from_edge_cancels_arming() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        engine.process_frame(&frame_one(1, 0.94, 0.50), &cfg);
        assert!(engine.should_suppress_cursor(&cfg));

        // User drags left toward center of pad
        let evts = engine.process_frame(&frame_one(1, 0.80, 0.50), &cfg);
        assert!(evts.is_empty());
        assert!(!engine.should_suppress_cursor(&cfg));
    }

    #[test]
    fn center_touch_entering_edge_never_triggers() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        engine.process_frame(&frame_one(1, 0.50, 0.50), &cfg);
        assert!(!engine.should_suppress_cursor(&cfg));

        // Drag into right edge and up -> must remain ignored
        let evts = engine.process_frame(&frame_one(1, 0.96, 0.30), &cfg);
        assert!(evts.is_empty());
        assert!(!engine.should_suppress_cursor(&cfg));
    }

    #[test]
    fn second_finger_aborts_active_edge_gesture() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        engine.process_frame(&frame_one(1, 0.95, 0.60), &cfg);
        engine.process_frame(&frame_one(1, 0.95, 0.50), &cfg);
        assert!(engine.should_suppress_cursor(&cfg));

        // Second finger arrives
        let two = TouchFrame {
            contacts: vec![
                TouchContact { id: 1, x: 0.95, y: 0.48, tip_down: true, confident: true },
                TouchContact { id: 2, x: 0.50, y: 0.50, tip_down: true, confident: true },
            ],
        };
        let evts = engine.process_frame(&two, &cfg);
        assert!(matches!(evts.as_slice(), [GestureEvent::End { edge: Edge::Right }]));
        assert!(!engine.should_suppress_cursor(&cfg));
    }

    #[test]
    fn corner_deadzone_prevents_activation() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        // Top-right corner (x=0.97, y=0.02) is within corner_deadzone (0.06)
        engine.process_frame(&frame_one(1, 0.97, 0.02), &cfg);
        assert!(!engine.should_suppress_cursor(&cfg));
    }

    #[test]
    fn bottom_edge_is_ignored() {
        let cfg = Config::default();
        let mut engine = GestureEngine::new(true, false);

        let evts = engine.process_frame(&frame_one(1, 0.50, 0.96), &cfg);
        assert!(evts.is_empty());
        assert!(!engine.should_suppress_cursor(&cfg));

        let evts = engine.process_frame(&frame_one(1, 0.80, 0.96), &cfg);
        assert!(evts.is_empty());
        assert!(!engine.should_suppress_cursor(&cfg));
    }
}
