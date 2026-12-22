#[derive(Default)]
pub(crate) struct ShakeDetector {
    stroke_start: Option<f64>,
    extreme: f64,
    direction: f64,
    turns: Vec<f64>,
    fired: bool,
}

impl ShakeDetector {
    pub(crate) const fn new() -> Self {
        Self {
            stroke_start: None,
            extreme: 0.,
            direction: 0.,
            turns: Vec::new(),
            fired: false,
        }
    }

    pub(crate) fn down(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn drag(&mut self, x: f64, time: f64) -> bool {
        if self.fired {
            return false;
        }
        let Some(start) = self.stroke_start else {
            self.stroke_start = Some(x);
            self.extreme = x;
            return false;
        };
        if self.direction == 0. {
            if (x - start).abs() >= 10. {
                self.direction = (x - start).signum();
                self.extreme = x;
            }
            return false;
        }
        let displacement = (x - self.extreme) * self.direction;
        if displacement >= 0. {
            self.extreme = x;
        }
        if displacement > -10. {
            return false;
        }
        let stroke = (self.extreme - start).abs();
        self.stroke_start = Some(self.extreme);
        self.extreme = x;
        self.direction = -self.direction;
        self.turns.retain(|turn| time - *turn <= 0.5);
        if stroke >= 40. {
            self.turns.push(time);
        }
        self.fired = self.turns.len() >= 3;
        self.fired
    }

    pub(crate) fn up(&mut self) -> bool {
        let fired = self.fired;
        *self = Self::default();
        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_three_horizontal_turns_in_half_a_second() {
        let mut shake = ShakeDetector::default();
        shake.down();
        let mut fired = false;
        for (index, x) in [0., 45., 39., 0., 41., 0., 45., 0., 45., 0.]
            .iter()
            .copied()
            .enumerate()
        {
            fired |= shake.drag(x, index as f64 * 0.05);
        }
        assert!(fired);
        assert!(!shake.drag(50., 0.6));
        assert!(shake.up());
        assert!(!shake.up());
    }

    #[test]
    fn ignores_short_strokes_and_slow_turns() {
        let mut shake = ShakeDetector::default();
        shake.down();
        for (index, x) in [0., 20., 10., 30., 20., 40., 30.]
            .iter()
            .copied()
            .enumerate()
        {
            assert!(!shake.drag(x, index as f64 * 0.2));
        }
        assert!(!shake.up());
    }

    #[test]
    fn fires_once_until_the_mouse_button_is_released() {
        let mut shake = ShakeDetector::default();
        shake.down();
        let samples = [0., 45., 0., 45., 0., 45., 0.];
        let mut fired = 0;
        for (index, x) in samples.iter().copied().enumerate() {
            if shake.drag(x, index as f64 * 0.05) {
                fired += 1;
            }
        }
        assert_eq!(fired, 1);
        assert!(shake.up());
    }
}
