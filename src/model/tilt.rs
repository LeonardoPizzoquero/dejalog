//! How much less likely an answer is when it leads to values already turned down.

use super::math::{squash, stretch};

/// States of the answers no and yes: what is known about the values each leads to.
/// State 0 means that nothing is known.
pub type States = [usize; 2];

/// A learned shift of the final odds, one per state.
pub struct Tilt {
    pub shifts: Vec<f32>,
    evidence: Vec<f32>,
}

impl Tilt {
    pub fn new(states: usize) -> Self {
        Tilt { shifts: vec![0.0; states], evidence: vec![0.0; states] }
    }

    #[inline]
    pub fn apply(&self, p: f32, [no, yes]: States) -> f32 {
        if no | yes == 0 {
            p
        } else {
            squash(stretch(p) + self.shifts[yes] - self.shifts[no])
        }
    }

    #[inline]
    pub fn learn(&mut self, p: f32, [no, yes]: States, value: bool) {
        let error = value as u32 as f32 - p;
        for (state, error) in [(no, -error), (yes, error)] {
            if state > 0 {
                self.evidence[state] = (self.evidence[state] + p * (1.0 - p)).min(500.0);
                let step = error / (self.evidence[state] + 3.0);
                self.shifts[state] = (self.shifts[state] + step).clamp(-8.0, 4.0);
            }
        }
    }
}
