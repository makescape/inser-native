//! Baisse en douceur les pointes trop fortes d'une voix, au lieu de les couper, ce qui claque. Même
//! réglage que T3 Code (MIT) : plusieurs modèles dépassent le maximum, surtout au premier mot.
const CEILING: f32 = 0.89;

pub struct Limiter { span: usize, release: f32, held: Vec<f32>, recent: Vec<f32>, gain: f32 }

impl Limiter {
    pub fn new(rate: u32) -> Self {
        let span = ((rate as f32 * 0.005).round() as usize).max(1);
        // Un début de silence : même une pointe au premier échantillon s'amortit à temps.
        Self { span, release: 1. - (-1. / (rate as f32 * 0.15)).exp(), held: vec![0.; span], recent: vec![1.; span], gain: 1. }
    }

    /// Retient les derniers millièmes de seconde, pour voir venir les pointes ; [`Self::flush`] les rend.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> { self.run(samples, false) }
    pub fn flush(&mut self) -> Vec<f32> { self.run(&[], true) }

    fn run(&mut self, input: &[f32], last: bool) -> Vec<f32> {
        let mut samples = std::mem::take(&mut self.held);
        samples.extend(input.iter().map(|s| if s.is_finite() { *s } else { 0. }));
        let ready = if last { samples.len() } else { samples.len().saturating_sub(self.span) };
        // Le gain qu'il faudra dans les prochains millièmes, le plus bas d'abord.
        let mut ahead = vec![1f32; samples.len()];
        let mut lowest: std::collections::VecDeque<(usize, f32)> = Default::default();
        for i in (0..samples.len()).rev() {
            let peak = samples[i].abs();
            let needed = if peak > CEILING { CEILING / peak } else { 1. };
            while lowest.back().is_some_and(|l| l.1 >= needed) { lowest.pop_back(); }
            lowest.push_back((i, needed));
            while lowest.front().is_some_and(|l| l.0 >= i + self.span) { lowest.pop_front(); }
            ahead[i] = lowest[0].1;
        }
        // La moyenne glissante de ces gains descend en pente et arrive en bas avec la pointe.
        let targets: Vec<f32> = self.recent.iter().chain(&ahead[..ready]).copied().collect();
        let mut sum: f64 = targets[..self.span].iter().map(|t| f64::from(*t)).sum();
        let mut out = Vec::with_capacity(ready);
        for i in 0..ready {
            sum += f64::from(targets[i + self.span]) - f64::from(targets[i]);
            let ramp = (sum / self.span as f64) as f32;
            self.gain = if ramp < self.gain { ramp } else { self.gain + (ramp - self.gain) * self.release };
            out.push(samples[i] * self.gain);
        }
        self.recent = targets[ready..].to_vec();
        self.held = samples.split_off(ready);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_go_down_and_a_quiet_voice_is_untouched() {
        let quiet: Vec<f32> = (0..2_400).map(|i| (i as f32 * 0.2).sin() * 0.5).collect();
        let mut limiter = Limiter::new(24_000);
        let mut out: Vec<f32> = quiet.chunks(700).flat_map(|c| limiter.push(c)).collect();
        out.extend(limiter.flush());
        assert_eq!(out.len(), quiet.len() + 120, "le silence du début en plus");
        assert!(out[120..].iter().zip(&quiet).all(|(a, b)| (a - b).abs() < 1e-5));
        let mut limiter = Limiter::new(24_000);
        let loud: Vec<f32> = quiet.iter().map(|s| s * 4.).chain([f32::NAN]).collect();
        let mut out: Vec<f32> = loud.chunks(333).flat_map(|c| limiter.push(c)).collect();
        out.extend(limiter.flush());
        assert!(out.iter().all(|s| s.abs() <= 0.9), "{:?}", out.iter().fold(0f32, |m, s| m.max(s.abs())));
    }
}
