//! Retire les silences avant de transcrire. Le détecteur note chaque trame de 512 échantillons ;
//! les seuils et les marges sont ceux de T3 Code (MIT), qui les tient de Handy.
pub const RATE: usize = 16_000;
pub const FRAME: usize = 512;

const VOICED: f32 = 0.3;
const fn frames(ms: usize) -> usize { (ms * RATE).div_ceil(1000 * FRAME) }
/// Gardé avant le premier mot et après le dernier.
const MARGIN: usize = frames(450);
/// Un claquement plus court n'est pas une voix.
const ONSET: usize = frames(60);

/// Les trames à garder. Toutes fausses : personne n'a parlé.
pub fn voiced(scores: &[f32]) -> Vec<bool> {
    let mut keep = vec![false; scores.len()];
    let (mut speaking, mut onset, mut tail) = (false, 0, 0);
    for (i, score) in scores.iter().enumerate() {
        let voice = *score > VOICED;
        match (speaking, voice) {
            (false, true) => {
                onset += 1;
                if onset >= ONSET {
                    (speaking, onset, tail) = (true, 0, MARGIN);
                    keep[i.saturating_sub(MARGIN)..=i].fill(true);
                }
            }
            (true, true) => {
                tail = MARGIN;
                keep[i] = true;
            }
            (true, false) if tail > 0 => {
                tail -= 1;
                keep[i] = true;
            }
            _ => (speaking, onset) = (false, 0),
        }
    }
    // Une syllabe coupée par Stop avant d'être confirmée compte.
    if onset > 0 {
        let from = scores.len().saturating_sub(1 + MARGIN);
        keep[from..].fill(true);
    }
    keep
}

/// Le son sans ses silences. Vide : personne n'a parlé.
pub fn without_silence(pcm: &[f32], scores: &[f32]) -> Vec<f32> {
    let keep = voiced(scores);
    pcm.chunks(FRAME)
        .enumerate()
        .filter(|(i, _)| keep.get(*i).copied().unwrap_or(false))
        .flat_map(|(_, frame)| frame.iter().copied())
        .collect()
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

    #[test]
    fn long_silences_go_and_the_edges_of_words_stay() {
        let mut scores = vec![0.0; 200];
        scores[100..110].fill(0.9);
        let keep = voiced(&scores);
        // La voix est confirmée à sa deuxième trame, puis gardée avec ses marges.
        assert_eq!(keep.iter().position(|k| *k), Some(101 - MARGIN));
        assert_eq!(keep.iter().rposition(|k| *k), Some(109 + MARGIN));
        let pcm = vec![0.5; 200 * FRAME];
        assert_eq!(without_silence(&pcm, &scores).len(), (110 + MARGIN - (101 - MARGIN)) * FRAME);
    }

    #[test]
    fn a_click_is_not_speech_but_a_cut_syllable_is() {
        let mut scores = vec![0.0; 60];
        scores[30] = 0.9;
        assert!(voiced(&scores).iter().all(|k| !k));
        assert!(without_silence(&vec![0.1; 60 * FRAME], &scores).is_empty());
        scores[30] = 0.0;
        scores[59] = 0.9;
        assert!(voiced(&scores)[59]);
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
