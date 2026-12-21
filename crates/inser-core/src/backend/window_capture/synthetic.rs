//! Doublure du sélecteur système pour les tests et le mode `automation` avec harness simulé :
//! des fenêtres entièrement synthétiques, créées par l'appelant, et le choix que ferait
//! l'utilisateur, écrit d'avance. Elle n'accède à aucune fenêtre, aucun écran ni appareil.
//! Seul un déclencheur explicite (`pick` avec [`UserGesture`]) la fait « choisir ».

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use super::{CaptureError, Captured, CapturedFrame, Picked, UserGesture, WindowPicker, WindowSelection, WindowToken};

/// Une fenêtre témoin : titre, écran, échelle et pixels RGBA.
#[derive(Clone)]
pub struct SyntheticWindow {
    pub title: String,
    pub display: u32,
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl SyntheticWindow {
    pub fn new(title: impl Into<String>, display: u32, scale: f32, width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self { title: title.into(), display, scale, width, height, rgba }
    }
}

/// Ce que l'utilisateur ferait dans le sélecteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntheticChoice {
    /// La fenêtre de ce rang (parmi celles données à [`SyntheticPicker::new`]).
    Window(usize),
    Cancel,
    Deny,
    /// Un écran entier : le système le proposerait hors du mode fenêtre seule.
    Display,
}

#[derive(Default)]
struct State {
    windows: Vec<Option<SyntheticWindow>>,
    choices: VecDeque<SyntheticChoice>,
    denied: bool,
    live: HashMap<WindowToken, usize>,
    next: u64,
    picks: usize,
    captures: usize,
    substitute: Option<usize>,
}

pub struct SyntheticPicker(Mutex<State>);

impl SyntheticPicker {
    pub fn new(windows: Vec<SyntheticWindow>) -> Self {
        Self(Mutex::new(State { windows: windows.into_iter().map(Some).collect(), next: 1, ..State::default() }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Le prochain choix de l'utilisateur ; sans choix écrit, le sélecteur est annulé.
    pub fn choose(&self, choice: SyntheticChoice) {
        self.state().choices.push_back(choice);
    }

    /// Le système retire la permission de capture.
    pub fn deny_permission(&self) {
        self.state().denied = true;
    }

    /// La fenêtre de rang `index` se ferme.
    pub fn close(&self, index: usize) {
        if let Some(w) = self.state().windows.get_mut(index) {
            *w = None;
        }
    }

    /// Simule un sélecteur fautif : la prochaine capture rend la fenêtre `index`.
    pub fn substitute_next(&self, index: usize) {
        self.state().substitute = Some(index);
    }

    /// Ouvertures du sélecteur.
    pub fn picks(&self) -> usize {
        self.state().picks
    }

    /// Cadres effectivement rendus.
    pub fn captures(&self) -> usize {
        self.state().captures
    }

    /// Sélections encore valables.
    pub fn live_selections(&self) -> usize {
        self.state().live.len()
    }
}

impl SyntheticPicker {
    fn pick_now(&self) -> Result<WindowSelection, CaptureError> {
        let mut s = self.state();
        s.picks += 1;
        let index = match s.choices.pop_front().unwrap_or(SyntheticChoice::Cancel) {
            SyntheticChoice::Window(index) => index,
            SyntheticChoice::Cancel => return Err(CaptureError::Cancelled),
            SyntheticChoice::Deny => return Err(CaptureError::PermissionDenied),
            SyntheticChoice::Display => return Err(CaptureError::NotAWindow),
        };
        let Some(Some(window)) = s.windows.get(index) else { return Err(CaptureError::TargetGone) };
        let (title, scale) = (window.title.clone(), window.scale);
        let token = WindowToken::from_raw(s.next);
        s.next += 1;
        s.live.insert(token, index);
        Ok(WindowSelection { window: token, title, scale })
    }

    fn capture_now(&self, selection: &WindowSelection) -> Result<CapturedFrame, CaptureError> {
        let mut s = self.state();
        if s.denied {
            return Err(CaptureError::PermissionDenied);
        }
        let index = *s.live.get(&selection.window).ok_or(CaptureError::TargetGone)?;
        let (index, token) = match s.substitute.take() {
            Some(other) => (other, WindowToken::from_raw(u64::MAX - other as u64)),
            None => (index, selection.window),
        };
        let Some(Some(w)) = s.windows.get(index) else { return Err(CaptureError::TargetGone) };
        let frame = CapturedFrame::new(token, w.width, w.height, w.scale, w.rgba.clone())?;
        s.captures += 1;
        Ok(frame)
    }
}

impl WindowPicker for SyntheticPicker {
    fn pick(&self, _gesture: UserGesture) -> Picked {
        Box::pin(std::future::ready(self.pick_now()))
    }

    fn capture(&self, selection: &WindowSelection) -> Captured {
        Box::pin(std::future::ready(self.capture_now(selection)))
    }

    fn release(&self, selection: &WindowSelection) {
        self.state().live.remove(&selection.window);
    }
}
