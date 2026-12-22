//! Logistic mixing: weighs many predictions by how well each did in similar situations.

use super::math::squash;

#[derive(Clone, Copy)]
struct WeightSet<const I: usize> {
    weights: [f32; I],
    uses: f32,
}

/// One weight set is selected for every decision.
struct Mixer<const I: usize> {
    sets: Vec<WeightSet<I>>,
    selected: usize,
    output: f32,
}

/// How fast a mixer learns.
#[derive(Clone, Copy)]
pub struct Learning {
    pub rate: f32,
    /// Extra rate for weight sets that were rarely used.
    pub young: f32,
    /// Errors below this teach nothing.
    pub cut: f32,
}

impl<const I: usize> Mixer<I> {
    fn new(sets: usize, weight: f32) -> Self {
        Mixer { sets: vec![WeightSet { weights: [weight; I], uses: 0.0 }; sets], selected: 0, output: 0.5 }
    }

    /// Returns log odds. Fastest when the number of inputs is a multiple of 8.
    #[inline]
    fn mix(&mut self, inputs: &[f32; I], set: usize) -> f32 {
        self.selected = set;
        let weights = &self.sets[set].weights;
        let mut lanes = [0f32; 8];
        let (mut w, mut x) = (weights.chunks_exact(8), inputs.chunks_exact(8));
        for (w, x) in w.by_ref().zip(x.by_ref()) {
            for (lane, (w, x)) in lanes.iter_mut().zip(w.iter().zip(x)) {
                *lane += w * x;
            }
        }
        let mut sum: f32 = lanes.iter().sum();
        for (w, x) in w.remainder().iter().zip(x.remainder()) {
            sum += w * x;
        }
        self.output = squash(sum);
        sum
    }

    #[inline]
    fn learn(&mut self, inputs: &[f32; I], value: f32, how: Learning) {
        let set = &mut self.sets[self.selected];
        let error = value - self.output;
        let step = error * (how.rate + how.young / (1.0 + set.uses * 0.033));
        set.uses += 1.0;
        if error.abs() < how.cut {
            return;
        }
        for (w, x) in set.weights.iter_mut().zip(inputs) {
            *w += step * x;
        }
    }
}

const TOP_MIXERS: usize = 3;

/// `S` mixers that select their weights by different contexts, and three small ones on top, averaged.
pub struct MixerStack<const I: usize, const S: usize> {
    base: [Mixer<I>; S],
    top: [Mixer<S>; TOP_MIXERS],
    middle: [f32; S],
}

impl<const I: usize, const S: usize> MixerStack<I, S> {
    pub fn new(base_sets: [usize; S], top_sets: [usize; TOP_MIXERS], weight: f32) -> Self {
        MixerStack {
            base: base_sets.map(|n| Mixer::new(n, weight)),
            top: top_sets.map(|n| Mixer::new(n, 1.0 / S as f32)),
            middle: [0.0; S],
        }
    }

    #[inline]
    pub fn mix(&mut self, inputs: &[f32; I], base: [usize; S], top: [usize; TOP_MIXERS]) -> f32 {
        self.start_fresh_sets(base);
        for (out, (mixer, set)) in self.middle.iter_mut().zip(self.base.iter_mut().zip(base)) {
            *out = mixer.mix(inputs, set).clamp(-12.0, 12.0);
        }
        // the first one on top is general: the others start as a copy of it
        let general = self.top[0].sets[top[0]].weights;
        let mut sum = 0.0;
        for (k, (mixer, set)) in self.top.iter_mut().zip(top).enumerate() {
            if k > 0 && mixer.sets[set].uses == 0.0 {
                mixer.sets[set].weights = general;
            }
            sum += mixer.mix(&self.middle, set);
        }
        sum / TOP_MIXERS as f32
    }

    /// A weight set used for the first time starts from the most experienced one.
    #[inline]
    fn start_fresh_sets(&mut self, selected: [usize; S]) {
        let (mut best, mut most, mut fresh) = (0, -1.0, false);
        for (k, (mixer, set)) in self.base.iter().zip(selected).enumerate() {
            let uses = mixer.sets[set].uses;
            fresh |= uses == 0.0;
            if uses > most {
                (best, most) = (k, uses);
            }
        }
        if fresh && most > 0.0 {
            let weights = self.base[best].sets[selected[best]].weights;
            for (mixer, set) in self.base.iter_mut().zip(selected) {
                if mixer.sets[set].uses == 0.0 {
                    mixer.sets[set].weights = weights;
                }
            }
        }
    }

    #[inline]
    pub fn learn(&mut self, inputs: &[f32; I], value: bool, how: Learning) {
        let value = value as u32 as f32;
        for mixer in &mut self.base {
            mixer.learn(inputs, value, how);
        }
        for mixer in &mut self.top {
            mixer.learn(&self.middle, value, Learning { rate: 0.0016, young: 0.002, cut: 0.0001 });
        }
    }
}
