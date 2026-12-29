//! Le son d'une dictée, au fil de l'écoute : ses silences retirés, et découpé là où l'on respire
//! quand le modèle n'accepte pas un long enregistrement. Seuils, marges et découpe sont ceux de
//! T3 Code (MIT), qui les tient de Handy.
pub const RATE: usize = 16_000;
/// Le détecteur note des trames de 32 ms.
pub const FRAME: usize = 512;

const VOICED: f32 = 0.3;
const fn frames(ms: usize) -> usize { (ms * RATE).div_ceil(1000 * FRAME) }
/// Gardé avant le premier mot et après le dernier.
const MARGIN: usize = frames(450);
/// Un modèle qui écrit au fil de l'écoute a besoin d'entendre la fin d'une phrase.
const NATIVE_MARGIN: usize = frames(1650);
/// Un claquement plus court n'est pas une voix.
const ONSET: usize = frames(60);

#[derive(Debug, Clone, Copy, Default)]
pub struct Plan {
    pub skip_silence: bool,
    /// Le modèle écrit au fil de l'écoute.
    pub native: bool,
    /// Il accepte un enregistrement de n'importe quelle durée.
    pub long: bool,
    /// Le plus long qu'il accepte, en ms ; 0 sans limite connue.
    pub max_ms: usize,
}

pub struct Sound {
    plan: Plan,
    margin: usize,
    maximum: usize,
    minimum: usize,
    target: f64,
    pcm: Vec<f32>,
    scores: Vec<f32>,
    keep: Vec<bool>,
    /// Le début du prochain morceau à transcrire.
    start: usize,
    /// Ce que le modèle au fil de l'écoute a déjà reçu.
    streamed: usize,
    speaking: bool,
    onset: usize,
    tail: usize,
}

struct Pause { cut: usize, gap: f64 }

impl Sound {
    pub fn new(plan: Plan) -> Self {
        let longest = 40 * RATE;
        // La moitié de sa limite : la réponse aussi doit y tenir.
        let maximum = if plan.max_ms > 0 { longest.min((plan.max_ms * RATE / 2000).max(1)) } else { longest };
        Self {
            plan, maximum,
            margin: if plan.native { NATIVE_MARGIN } else { MARGIN },
            minimum: (5 * RATE).min(maximum / 4),
            target: (30.0 * RATE as f64).min(maximum as f64 * 0.75),
            pcm: Vec::new(), scores: Vec::new(), keep: Vec::new(),
            start: 0, streamed: 0, speaking: false, onset: 0, tail: 0,
        }
    }

    pub fn push(&mut self, pcm: &[f32]) { self.pcm.extend_from_slice(pcm) }

    /// Les notes des trames suivantes, dans l'ordre.
    pub fn score(&mut self, scores: &[f32]) {
        for score in scores {
            let i = self.scores.len();
            self.scores.push(*score);
            self.keep.push(false);
            match (self.speaking, *score > VOICED) {
                (false, true) => {
                    self.onset += 1;
                    if self.onset >= ONSET {
                        (self.speaking, self.onset, self.tail) = (true, 0, self.margin);
                        self.keep[i.saturating_sub(MARGIN)..=i].fill(true);
                    }
                }
                (true, true) => {
                    self.tail = self.margin;
                    self.keep[i] = true;
                }
                (true, false) if self.tail > 0 => {
                    self.tail -= 1;
                    self.keep[i] = true;
                }
                _ => (self.speaking, self.onset) = (false, 0),
            }
        }
    }

    /// Sans détecteur, ou s'il tombe en panne : tout ce qui suit est gardé.
    pub fn score_all(&mut self, last: bool) {
        self.plan.skip_silence = false;
        let frames = if last { self.pcm.len().div_ceil(FRAME) } else { self.pcm.len() / FRAME };
        self.scores.resize(frames.max(self.scores.len()), 1.0);
        self.keep.resize(self.scores.len(), true);
    }

    fn read(&self, from: usize, to: usize) -> Vec<f32> {
        if from >= to { return Vec::new() }
        if !self.plan.skip_silence { return self.pcm[from..to].to_vec() }
        (from / FRAME..=(to - 1) / FRAME).filter(|f| self.keep.get(*f).copied().unwrap_or(false))
            .flat_map(|f| self.pcm[from.max(f * FRAME)..to.min((f + 1) * FRAME)].iter().copied()).collect()
    }

    /// Les milieux des pauses. Une pause encore ouverte ne compte qu'à la fin : son milieu bouge.
    fn pauses(&self, samples: usize, last: bool) -> Vec<Pause> {
        let long = |from: usize, to: usize| (to - from) as f64 > 0.25 * RATE as f64;
        let (mut speech, mut speaking, mut quiet) = (Vec::new(), None, None);
        for (i, score) in self.scores.iter().enumerate() {
            let at = i * FRAME;
            if *score >= 0.5 {
                quiet = None;
                speaking.get_or_insert(at);
            } else if *score < 0.35 && let Some(from) = speaking {
                let since = *quiet.get_or_insert(at);
                if (at - since) as f64 >= 0.1 * RATE as f64 {
                    if long(from, since) { speech.push((from, since)) }
                    (speaking, quiet) = (None, None);
                }
            }
        }
        if let Some(from) = speaking && from < samples && long(from, samples) { speech.push((from, samples)) }
        let mut pauses = Vec::new();
        let mut end = 0;
        for (from, to) in speech {
            if from > end { pauses.push(Pause { cut: (end + from) / 2, gap: (from - end) as f64 / RATE as f64 }) }
            end = to;
        }
        if last && samples > end { pauses.push(Pause { cut: (end + samples) / 2, gap: (samples - end) as f64 / RATE as f64 }) }
        pauses
    }

    /// Ce qui est prêt à être transcrit. `last` : l'écoute est finie, tout sort.
    pub fn take(&mut self, last: bool) -> Vec<Vec<f32>> {
        let count = self.scores.len();
        let samples = self.pcm.len().min(count * FRAME);
        // Une syllabe coupée par Stop avant d'être confirmée compte.
        if last && self.onset > 0 { self.keep[count.saturating_sub(1 + MARGIN)..].fill(true) }
        if self.plan.native {
            let ready = self.read(self.streamed, samples);
            let kept = (self.streamed / FRAME..count).rev().find(|f| !self.plan.skip_silence || self.keep[*f]);
            let heard = kept.map_or(self.streamed, |f| samples.min((f + 1) * FRAME));
            // Les dernières trames attendent : un mot qui commence les reprendra.
            self.streamed = heard.max(samples.saturating_sub(MARGIN * FRAME));
            return if ready.is_empty() { Vec::new() } else { vec![ready] };
        }
        let mut ready = Vec::new();
        let ahead = if last { 0 } else { self.minimum.max((MARGIN + ONSET) * FRAME) };
        if !self.plan.long && samples - self.start > self.maximum + ahead {
            let pauses = self.pauses(samples, last);
            while samples - self.start > self.maximum + ahead {
                let cut = self.cut(&pauses, samples);
                ready.push(self.read(self.start, cut));
                self.start = cut;
            }
        }
        if last && samples > self.start {
            ready.push(self.read(self.start, samples));
            self.start = samples;
        }
        ready.retain(|pcm| !pcm.is_empty());
        ready
    }

    /// La meilleure pause : longue, et près de 30 s. Sans pause, une coupe franche.
    fn cut(&self, pauses: &[Pause], samples: usize) -> usize {
        let mut best: Option<(usize, f64)> = None;
        let mut fallback = best;
        for pause in pauses {
            let Some(position) = pause.cut.checked_sub(self.start).filter(|p| (self.minimum..=self.maximum).contains(p)) else { continue };
            let off = (position as f64 - self.target) / RATE as f64;
            let score = pause.gap.min(1.0) - off.abs() * if off > 0.0 { 0.1 } else { 0.05 };
            if fallback.is_none_or(|(_, s)| score > s) { fallback = Some((pause.cut, score)) }
            if samples.saturating_sub(pause.cut) >= self.minimum && best.is_none_or(|(_, s)| score > s) { best = Some((pause.cut, score)) }
        }
        let left = samples - self.start;
        let hard = self.start + if left < self.maximum + self.minimum { left / 2 } else { self.maximum };
        // Toujours avancer, même pour un modèle à la limite minuscule.
        best.or(fallback).map_or(hard, |(cut, _)| cut).max(self.start + 1)
    }
}

/// Le volume d'un morceau, de 0 à 1 : la courbe de la barre de niveau de T3 Code.
pub fn level(pcm: &[f32]) -> f32 {
    if pcm.is_empty() { return 0. }
    let power = pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32;
    let level = (power.sqrt() * 2.5).powf(0.75);
    if level.is_finite() { level.clamp(0., 1.) } else { 0. }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIP: Plan = Plan { skip_silence: true, native: false, long: false, max_ms: 0 };
    fn heard(plan: Plan, scores: &[f32]) -> Vec<Vec<f32>> {
        let mut sound = Sound::new(plan);
        sound.push(&vec![0.5; scores.len() * FRAME]);
        sound.score(scores);
        sound.take(true)
    }
    /// `(parole, durée en s)` : les notes d'un enregistrement.
    fn talk(parts: &[(bool, f64)]) -> Vec<f32> {
        parts.iter().flat_map(|(voice, s)| std::iter::repeat_n(if *voice { 0.9 } else { 0.0 }, (s * RATE as f64 / FRAME as f64) as usize)).collect()
    }

    #[test]
    fn long_silences_go_and_the_edges_of_words_stay() {
        let mut scores = vec![0.0; 200];
        scores[100..110].fill(0.9);
        // La voix est confirmée à sa deuxième trame, puis gardée avec ses marges.
        assert_eq!(heard(SKIP, &scores).concat().len(), (110 + MARGIN - (101 - MARGIN)) * FRAME);
        assert_eq!(heard(Plan { skip_silence: false, ..SKIP }, &scores).concat().len(), 200 * FRAME);
    }

    #[test]
    fn a_click_is_not_speech_but_a_cut_syllable_is() {
        let mut scores = vec![0.0; 60];
        scores[30] = 0.9;
        assert!(heard(SKIP, &scores).is_empty());
        scores[30] = 0.0;
        scores[59] = 0.9;
        assert!(!heard(SKIP, &scores).is_empty());
    }

    #[test]
    fn a_long_recording_is_cut_where_one_breathes() {
        let scores = talk(&[(true, 28.0), (false, 1.0), (true, 25.0)]);
        let parts = heard(Plan { skip_silence: false, ..SKIP }, &scores);
        assert_eq!(parts.len(), 2);
        let cut = parts[0].len() as f64 / RATE as f64;
        assert!((28.0..29.0).contains(&cut), "coupé à {cut} s");
        assert_eq!(parts.concat().len(), scores.len() * FRAME, "rien ne se perd");
        // Un modèle sans limite reçoit tout d'un coup.
        assert_eq!(heard(Plan { skip_silence: false, long: true, ..SKIP }, &scores).len(), 1);
    }

    #[test]
    fn without_a_pause_nothing_is_lost_nor_too_long() {
        for max_ms in [0, 30_000, 1] {
            let scores = talk(&[(true, if max_ms == 1 { 0.2 } else { 130.0 })]);
            let plan = Plan { skip_silence: false, max_ms, ..SKIP };
            let parts = heard(plan, &scores);
            assert_eq!(parts.concat().len(), scores.len() * FRAME);
            let longest = Sound::new(plan).maximum;
            assert!(parts.iter().all(|p| p.len() <= longest), "{max_ms}");
        }
    }

    #[test]
    fn listening_piece_by_piece_gives_the_same_sound() {
        let scores = talk(&[(false, 2.0), (true, 30.0), (false, 2.0), (true, 31.0), (false, 3.0), (true, 4.0)]);
        for plan in [SKIP, Plan { native: true, ..SKIP }] {
            let mut sound = Sound::new(plan);
            let mut live = Vec::new();
            for score in &scores {
                sound.push(&[0.5; FRAME]);
                sound.score(&[*score]);
                live.extend(sound.take(false).concat());
            }
            assert!(!live.is_empty(), "transcrit avant la fin");
            live.extend(sound.take(true).concat());
            let mut whole = Sound::new(plan);
            whole.push(&vec![0.5; scores.len() * FRAME]);
            whole.score(&scores);
            assert_eq!(live.len(), whole.take(true).concat().len());
            assert!(sound.take(true).is_empty(), "rendu une seule fois");
        }
    }

    #[test]
    fn a_lost_detector_keeps_everything_after_it() {
        let mut sound = Sound::new(SKIP);
        sound.push(&[0.1; 10 * FRAME + 7]);
        sound.score(&[0.0; 4]);
        sound.score_all(true);
        assert_eq!(sound.take(true).concat().len(), 10 * FRAME + 7);
    }

    #[test]
    fn the_level_stays_between_silence_and_full() {
        assert_eq!(level(&[]), 0.);
        assert_eq!(level(&[0.; 800]), 0.);
        assert!(level(&[0.05; 800]) > 0.1);
        assert_eq!(level(&[1.; 800]), 1.);
        assert_eq!(level(&[f32::NAN; 4]), 0.);
    }
}
