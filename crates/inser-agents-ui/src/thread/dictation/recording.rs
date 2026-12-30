//! Le son joint au message, comme « Raw audio » chez T3 Code : éteint au départ, et seulement quand
//! le modèle qui lira le message écoute. Tout autre modèle reçoit le texte, comme d'habitude.
//!
//! C'est le harness qui sait ce que ses modèles acceptent : `harness_models` peut le dire dans
//! `inputModalities`, le nom que lui donne Codex, et n'envoie le son qu'à un modèle qui cite `audio`.
//! Tant qu'aucun ne le cite, la dictée reste en texte.
use super::*;

use inser_agents::compose::attachments::{draft_file, limit_error};
use inser_agents::harness::harness_client;
use inser_agents::store::AgentsStore;
use inser_agents::zone::{LocalZone, Zone, to_local};

/// Un moteur qui n'a pas su répondre, faute d'être connecté, est redemandé après ce délai.
const AGAIN: Duration = Duration::from_secs(30);

/// Par moteur, les modèles qui écoutent. Absent : pas encore répondu.
#[derive(Default)]
pub(super) struct Listeners {
    engines: HashMap<String, HashSet<String>>,
    /// Les moteurs déjà demandés, et l'heure avant laquelle ne pas redemander ceux qui ont échoué :
    /// chaque image dessinée repasse par ici.
    asked: HashMap<String, Option<Instant>>,
    /// La connexion interrogée : un autre harness, ou le même mis à jour, peut répondre autrement.
    epoch: u64,
}

/// Dit quel modèle lira ce brouillon. À appeler en dessinant le champ : ne redessine rien.
pub fn reads(draft: &str, engine: &str, model: Option<&str>, cx: &mut App) {
    let Some(voice) = voice(cx) else { return };
    let reader = (engine.to_owned(), model.unwrap_or_default().to_owned());
    if let Some(g) = cx.try_global::<GlobalVoice>() { g.readers.borrow_mut().insert(draft.to_owned(), reader); }
    if voice.read(cx).settings.raw_audio { voice.update(cx, |v, cx| v.ask_listeners(&[engine.to_owned()], cx)) }
}

/// Ce brouillon recevra le son lui-même.
pub fn takes_sound(draft: &str, cx: &App) -> bool {
    let Some(g) = cx.try_global::<GlobalVoice>() else { return false };
    g.readers.borrow().get(draft).is_some_and(|(engine, model)| g.voice.read(cx).hears(engine, model))
}

/// Ce que le harness dit de ses modèles, sans rien supposer d'un champ absent.
fn that_listen(answer: &serde_json::Value) -> HashSet<String> {
    answer.as_array().into_iter().flatten()
        .filter(|m| m["inputModalities"].as_array().is_some_and(|all| all.iter().any(|one| one == "audio")))
        .filter_map(|m| m["id"].as_str().map(str::to_owned)).collect()
}

/// Le nom du son joint. Envoyé seul, il titre aussi la session : il dit ce que c'est, et quand.
fn recording_name(zone: &dyn Zone, ms: i64) -> String {
    let at = to_local(zone, ms).format("%Hh%Mm%S").to_string();
    tr_format!("voice-message-{at}.wav", "message-vocal-{at}.wav")
}

impl Voice {
    pub(super) fn hears(&self, engine: &str, model: &str) -> bool { self.settings.raw_audio && self.listeners.engines.get(engine).is_some_and(|m| m.contains(model)) }

    /// Au moins un modèle écoute. `None` : aucun moteur n'a encore répondu.
    pub fn some_listen(&self) -> Option<bool> {
        (!self.listeners.engines.is_empty()).then(|| self.listeners.engines.values().any(|m| !m.is_empty()))
    }

    pub fn ask_listeners(&mut self, engines: &[String], cx: &mut Context<Self>) {
        let epoch = AgentsStore::try_global(cx).map_or(0, |store| store.read(cx).epoch);
        if self.listeners.epoch != epoch {
            // Ce qui est su tient jusqu'à la nouvelle réponse.
            self.listeners.epoch = epoch;
            self.listeners.asked.clear();
        }
        let now = cx.background_executor().now();
        for engine in engines {
            let known = self.listeners.asked.get(engine).is_some_and(|again| again.is_none_or(|at| now < at));
            if engine.is_empty() || known { continue }
            self.listeners.asked.insert(engine.clone(), None);
            let (asked, engine) = (harness_client(cx).call("harness_models", serde_json::json!({ "engine": engine })), engine.clone());
            cx.spawn(async move |this, cx| {
                let answer = asked.await;
                let _ = this.update(cx, |v, cx| {
                    if v.listeners.epoch != epoch { return }
                    match answer {
                        Ok(models) => {
                            v.listeners.engines.insert(engine, that_listen(&models));
                            cx.notify();
                        }
                        // Rien de neuf à montrer : redessiner ferait redemander.
                        Err(_) => { v.listeners.asked.insert(engine, Some(cx.background_executor().now() + AGAIN)); }
                    }
                });
            }).detach();
        }
    }

    /// Le fichier que le programme d'écoute écrira, et qu'Inser prendra aussitôt.
    pub(super) fn sound_file(&self) -> PathBuf {
        std::env::temp_dir().join(format!("voice-{}-{}.wav", std::process::id(), self.last))
    }

    /// Le son est écrit : il rejoint le brouillon, et ce qui l'attendait repart.
    pub(super) fn attach(&mut self, cx: &mut Context<Self>) {
        let Some((id, path)) = self.dictation.as_ref().and_then(|d| Some((d.id, d.sound.clone()?))) else { return };
        let read = cx.background_executor().spawn(async move {
            let bytes = std::fs::read(&path);
            let _ = std::fs::remove_file(&path);
            bytes.map(|b| draft_file(&recording_name(&LocalZone, inser_agents::now_ms()), &b)).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let file = read.await;
            let _ = this.update(cx, |v, cx| v.attached(id, file, cx));
        }).detach();
    }

    fn attached(&mut self, id: u64, file: Result<inser_agents::compose::drafts::DraftFile, String>, cx: &mut Context<Self>) {
        if self.dictation.as_ref().is_none_or(|d| d.id != id) { return }
        let file = match file { Ok(file) => file, Err(why) => return self.fail(Notice::Failed(Failure::DiskFailed, why), true, cx) };
        let drafts = DraftsStore::global(cx);
        let key = self.dictation.as_ref().map(|d| d.draft.clone()).unwrap_or_default();
        let sizes: Vec<u64> = drafts.read(cx).draft(&key).files.iter().map(|f| f.size).collect();
        // Le message est plein : le son attend qu'on y fasse de la place.
        if let Some(why) = limit_error(&sizes, &[file.size]) { return self.fail(Notice::NotJoined(why), true, cx) }
        let Some(d) = self.dictation.take() else { return };
        let _ = self.listener.send(&Command::Forget);
        self.rest(Duration::ZERO, cx);
        cx.refresh_windows();
        cx.defer(move |cx| {
            let after = d.after.map(|after| ((after.same)(cx), after.then));
            DraftsStore::global(cx).update(cx, |store, cx| {
                let mut draft = store.draft(&d.draft);
                draft.files.push(file);
                store.set_draft(&d.draft, draft, cx);
            });
            if let Some((same, then)) = after { cx.defer(move |cx| { let _ = d.window.update(cx, |_, window, cx| then(same, window, cx)); }) }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_309_un_message_vocal_se_reconnait_a_son_nom() {
        use inser_core::i18n::{Language, with_language};
        let named = || recording_name(&inser_agents::zone::FixedZone(60), 1_798_651_865_000);
        with_language(Language::French, || assert_eq!(named(), "message-vocal-18h31m05.wav"));
        with_language(Language::English, || assert_eq!(named(), "voice-message-18h31m05.wav"));
        assert!(inser_agents::compose::attachments::is_sound(&named()));
        assert!(!inser_agents::compose::attachments::is_sound("wav"));
    }

    #[test]
    fn dev_ins_309_seul_un_modele_qui_le_dit_ecoute() {
        let answer = serde_json::json!([
            { "id": "entend", "inputModalities": ["text", "audio"] }, { "id": "lit", "inputModalities": ["text", "image"] }, { "id": "muet" }, { "inputModalities": ["audio"] },
        ]);
        assert_eq!(that_listen(&answer), HashSet::from(["entend".to_owned()]));
        assert!(that_listen(&serde_json::json!({ "error": 1 })).is_empty());
    }
}
