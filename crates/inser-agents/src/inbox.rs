//! La liste des sessions comme T3 Code (template Studio) : une boîte où une session reste devant
//! tant qu'elle peut servir, puis se range. Les sections, dans l'ordre : épinglées, actives (sans
//! titre), puis au bas de la liste « En cours », « Reportées » et « Classées », repliables.
//!
//! - **Classer** : c'est fini pour l'instant. Un nouveau message ramène la session. Sans geste, une
//!   session se classe seule après [`SETTLE_AFTER`] sans activité, ou quand sa PR est fusionnée ou
//!   fermée ; la rouvrir la garde en vue.
//! - **Reporter** : cachée jusqu'à une heure. Une question, une approbation, un échec ou un message
//!   la réveille avant.
//! - **Terminé** : un tour a fini sans qu'on le voie, jusqu'à l'ouverture de la session.
//!
//! Sans vue ni horloge : l'heure est toujours donnée. Les règles suivent `threadList.ts`,
//! `threadStatus.ts` et `threadSettled.ts` de T3 Code 0.1.17 (MIT).

use chrono::{DateTime, Datelike as _, Days, Local, NaiveTime, TimeZone as _, Weekday};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use crate::catalog::CatalogEntry;
use crate::derive::DisplayState;

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

/// Une session sans activité se classe seule après ce délai (ms).
pub const SETTLE_AFTER: i64 = 7 * DAY;
/// « Indéfiniment » : le 31 décembre 9999 (ms).
pub const FOREVER: i64 = 253_402_300_799_000;
/// Sessions classées montrées d'abord, puis à chaque « Afficher plus ».
pub const SETTLED_SHOWN: usize = 10;
pub const SETTLED_PAGE: usize = 25;

/// Les sections de la liste, dans leur ordre d'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shelf {
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

/// Les sections dépliées, gardées d'un lancement à l'autre.
pub const SHELVES_KEY: &str = "inser.agents.openShelves";

impl Shelf {
    /// Celles qui portent un en-tête, au bas de la liste.
    pub const TITLED: [Shelf; 3] = [Self::Working, Self::Snoozed, Self::Settled];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => tr("Pinned", "Épinglées"),
            Self::Active => tr("Active", "Actives"),
            Self::Working => tr("Working", "En cours"),
            Self::Snoozed => tr("Snoozed", "Reportées"),
            Self::Settled => tr("Settled", "Classées"),
        }
    }

    /// Id stable de l'en-tête.
    pub fn key(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Active => "active",
            Self::Working => "working",
            Self::Snoozed => "snoozed",
            Self::Settled => "settled",
        }
    }
}

/// Ce que la liste lit d'une session.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub state: DisplayState,
    /// La décision attendue est une question.
    pub question: bool,
    pub entry: Option<&'a CatalogEntry>,
    /// Sa dernière activité (ms), si elle est connue.
    pub activity: Option<i64>,
    /// Sa PR est fusionnée ou fermée.
    pub pr_done: bool,
}

impl Facts<'_> {
    fn busy(&self) -> bool {
        matches!(self.state, DisplayState::Working | DisplayState::Needs)
    }

    /// Un échec que l'utilisateur n'a pas encore vu.
    fn failure(&self) -> bool {
        self.state == DisplayState::Failed && self.entry.and_then(|e| e.visited) < Some(self.activity.unwrap_or(0))
    }

    /// Reportée : l'heure n'est pas venue et rien ne l'a réveillée avant.
    pub fn snoozed(&self, now: i64) -> bool {
        let Some(entry) = self.entry else { return false };
        let failed = self.state == DisplayState::Failed && entry.snoozed_at < self.activity;
        entry.snoozed.is_some_and(|until| until > now) && self.state != DisplayState::Needs && !failed
    }

    /// Réveillée depuis son report, pas encore rouverte (la rouvrir efface le report).
    pub fn woke(&self, now: i64) -> bool {
        self.entry.is_some_and(|e| e.snoozed.is_some()) && !self.snoozed(now)
    }

    /// Quand la session s'est classée ; `None` si elle est en vue.
    pub fn settled(&self, now: i64) -> Option<i64> {
        if self.busy() || self.woke(now) {
            return None;
        }
        let entry = self.entry;
        if let Some(at) = entry.and_then(|e| e.settled) {
            return Some(at);
        }
        // Un travail pas encore lu, ou épinglé, ne se range pas tout seul.
        if self.failure() || entry.is_some_and(|e| e.unread || e.pinned) {
            return None;
        }
        let kept = entry.and_then(|e| e.kept);
        if self.pr_done && kept.is_none() {
            return Some(self.activity.unwrap_or(now));
        }
        let last = self.activity.max(kept)?;
        (now - last >= SETTLE_AFTER).then_some(last)
    }

    pub fn shelf(&self, now: i64) -> Shelf {
        if self.snoozed(now) {
            Shelf::Snoozed
        } else if self.settled(now).is_some() {
            Shelf::Settled
        } else if self.entry.is_some_and(|e| e.pinned) {
            Shelf::Pinned
        } else if self.state == DisplayState::Working {
            Shelf::Working
        } else {
            Shelf::Active
        }
    }

    /// L'état que dit la ligne ; `None` : son âge.
    pub fn status(&self, now: i64) -> Option<RowStatus> {
        match self.state {
            DisplayState::Needs if self.question => Some(RowStatus::Input),
            DisplayState::Needs => Some(RowStatus::Approval),
            DisplayState::Working => Some(RowStatus::Working),
            _ if self.failure() => Some(RowStatus::Failed),
            _ if self.woke(now) => Some(RowStatus::Woke),
            _ if self.entry.is_some_and(|e| e.unread) => Some(RowStatus::Done),
            _ => None,
        }
    }
}

/// Répartit `ids` (l'ordre de [`crate::session_list::list_ids`]) entre les sections, sans les
/// vides. Un travailleur reste sous son coordinateur, et la famille va où elle peut servir : devant
/// si l'un d'eux attend une réponse, « En cours » si l'un d'eux travaille. `started` : le départ du
/// tour en cours.
pub fn shelves<'a>(
    ids: &[String],
    facts: impl Fn(&str) -> Facts<'a>,
    parent_of: impl Fn(&str) -> Option<String>,
    started: impl Fn(&str) -> Option<i64>,
    now: i64,
) -> Vec<(Shelf, Vec<String>)> {
    let mut families: Vec<Vec<String>> = vec![];
    for id in ids {
        let parent = parent_of(id).filter(|p| p != id);
        match families.last_mut().filter(|family| parent.as_ref() == Some(&family[0])) {
            Some(family) => family.push(id.clone()),
            None => families.push(vec![id.clone()]),
        }
    }
    let placed: Vec<(Shelf, i64, Vec<String>)> = families
        .into_iter()
        .map(|family| {
            let lead = facts(&family[0]);
            let any = |state| family.iter().any(|id| facts(id).state == state);
            let shelf = match lead.shelf(now) {
                Shelf::Pinned => Shelf::Pinned,
                _ if family.len() > 1 && any(DisplayState::Needs) => Shelf::Active,
                Shelf::Snoozed => Shelf::Snoozed,
                _ if family.len() > 1 && any(DisplayState::Working) => Shelf::Working,
                shelf => shelf,
            };
            // Dans une section triée, la plus petite clé d'abord.
            let key = match shelf {
                Shelf::Working => family.iter().filter_map(|id| started(id)).max().map_or(0, |at| -at),
                Shelf::Snoozed => lead.entry.and_then(|e| e.snoozed).unwrap_or(FOREVER),
                Shelf::Settled => -lead.settled(now).unwrap_or(0),
                Shelf::Pinned | Shelf::Active => 0,
            };
            (shelf, key, family)
        })
        .collect();
    [Shelf::Pinned, Shelf::Active, Shelf::Working, Shelf::Snoozed, Shelf::Settled]
        .into_iter()
        .filter_map(|shelf| {
            let mut own: Vec<_> = placed.iter().filter(|(s, ..)| *s == shelf).collect();
            own.sort_by_key(|(_, key, _)| *key);
            let ids: Vec<String> = own.into_iter().flat_map(|(_, _, family)| family.iter().cloned()).collect();
            (!ids.is_empty()).then_some((shelf, ids))
        })
        .collect()
}

/// L'état d'une ligne : son mot, son icône et sa couleur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowStatus {
    Working,
    Approval,
    Input,
    Failed,
    Woke,
    Done,
}

impl RowStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => tr("Working", "En cours"),
            Self::Approval => tr("Approval", "Approbation"),
            Self::Input => tr("Input", "Question"),
            Self::Failed => tr("Failed", "Échec"),
            Self::Woke => tr("Woke", "Réveillée"),
            Self::Done => tr("Done", "Terminé"),
        }
    }
}

/// Une ligne s'efface : elle travaille seule, ou elle est lue et n'a rien de neuf.
pub fn recedes(status: Option<RowStatus>, open: bool, picked: bool) -> bool {
    !open && !picked && matches!(status, None | Some(RowStatus::Working))
}

/// La durée d'un tour en cours : « 40s », « 12m », « 1h 5m ».
pub fn working_time(elapsed: i64) -> String {
    let seconds = (elapsed / 1000).max(0);
    match (seconds / 60, seconds / 3600) {
        (0, _) => format!("{seconds}s"),
        (minutes, 0) => format!("{minutes}m"),
        (minutes, hours) => format!("{hours}h {}m", minutes % 60),
    }
}

/// Dans combien de temps une session reportée revient : « 40m », « 3h », « 2d », « ∞ ».
pub fn wake_label(until: i64, now: i64) -> String {
    if until >= FOREVER {
        return "∞".into();
    }
    if until <= now {
        return tr("now", "maintenant").into();
    }
    let minutes = (until / MINUTE - now / MINUTE).max(1);
    match minutes {
        0..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", (minutes + 59) / 60),
        _ => tr_format!("{}d", "{}j", (minutes + 1439) / 1440),
    }
}

/// Un choix du menu « Reporter ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snooze {
    pub label: String,
    /// L'heure du retour, dite à droite ; vide pour « Indéfiniment ».
    pub when: String,
    pub until: i64,
}

/// Les choix de « Reporter » à cet instant.
pub fn snoozes_now() -> Vec<Snooze> {
    snoozes(Local::now())
}

/// Les choix de « Reporter », du plus proche au plus lointain, puis « Indéfiniment ».
pub fn snoozes(now: DateTime<Local>) -> Vec<Snooze> {
    let clock = |at: DateTime<Local>| at.format("%H:%M").to_string();
    let on = |days: u64, hour: u32| -> Option<DateTime<Local>> {
        let day = now.date_naive().checked_add_days(Days::new(days))?;
        Local.from_local_datetime(&day.and_time(NaiveTime::from_hms_opt(hour, 0, 0)?)).earliest()
    };
    let monday = match now.weekday() {
        Weekday::Mon => 7,
        day => 7 - u64::from(day.num_days_from_monday()),
    };
    let after = |hours: i64| Some(now + chrono::Duration::hours(hours));
    let mut choices: Vec<(&str, Option<DateTime<Local>>, bool)> = vec![
        (tr("In 1 hour", "Dans 1 heure"), after(1), false),
        (tr("In 3 hours", "Dans 3 heures"), after(3), false),
        (tr("This evening", "Ce soir"), on(0, 18), false),
        (tr("Tomorrow", "Demain"), on(1, 9), false),
        (tr("Next week", "La semaine prochaine"), on(monday, 9), true),
    ];
    choices.retain(|(_, at, _)| at.is_some_and(|at| at > now));
    choices.sort_by_key(|(_, at, _)| *at);
    // Deux choix à la même minute n'en font qu'un.
    choices.dedup_by_key(|(_, at, _)| at.map(|at| at.timestamp() / 60));
    choices
        .into_iter()
        .filter_map(|(label, at, day)| {
            let at = at?;
            let when = if day { format!("{} {}", tr("Mon", "lun."), clock(at)) } else { clock(at) };
            Some(Snooze { label: label.into(), when, until: at.timestamp_millis() })
        })
        .chain([Snooze { label: tr("Indefinitely", "Indéfiniment").into(), when: String::new(), until: FOREVER }])
        .collect()
}

/// Les initiales d'un projet : la première lettre de son nom, puis le premier chiffre qui suit,
/// sinon l'initiale de son dernier mot, ou sa dernière lettre s'il n'en a qu'un.
pub fn project_initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let Some(word) = words.first() else { return "PR".into() };
    let mut letters = word.chars();
    let first = letters.next().unwrap_or('P');
    let digit = letters.clone().find(|c| c.is_numeric());
    let second = digit.or_else(|| if words.len() > 1 { words.last().and_then(|w| w.chars().next()) } else { letters.next_back() });
    [first, second.unwrap_or(first)].into_iter().filter_map(|c| c.to_uppercase().next()).collect()
}

/// Les couleurs des icônes de projet : en sombre (la nuance 400 de Tailwind), en clair (600).
pub const PROJECT_COLORS: [(u32, u32); 18] = [
    (0x99a1af, 0x4a5565),
    (0xff6467, 0xe7000b),
    (0xff8904, 0xf54900),
    (0xffb900, 0xe17100),
    (0xfdc700, 0xd08700),
    (0x9ae600, 0x5ea500),
    (0x05df72, 0x00a63e),
    (0x00d492, 0x009966),
    (0x00d5be, 0x009689),
    (0x00d3f2, 0x0092b8),
    (0x00bcff, 0x0084d1),
    (0x51a2ff, 0x155dfc),
    (0x7c86ff, 0x4f39f6),
    (0xa684ff, 0x7f22fe),
    (0xc27aff, 0x9810fa),
    (0xed6aff, 0xc800de),
    (0xfb64b6, 0xe60076),
    (0xff637e, 0xec003f),
];

/// La couleur d'un projet dans [`PROJECT_COLORS`], toujours la même pour un même nom.
pub fn project_color(name: &str) -> usize {
    let seed = name.trim().to_lowercase();
    let seed = if seed.is_empty() { "project" } else { &seed };
    seed.chars().fold(0, |index, c| (index * 31 + c as usize) % PROJECT_COLORS.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn facts(state: DisplayState, entry: &CatalogEntry) -> Facts<'_> {
        Facts { state, question: false, entry: Some(entry), activity: Some(NOW - 2 * MINUTE), pr_done: false }
    }

    #[test]
    fn une_session_se_range_selon_ce_qu_elle_attend() {
        let none = CatalogEntry::default();
        assert_eq!(facts(DisplayState::Idle, &none).shelf(NOW), Shelf::Active);
        assert_eq!(facts(DisplayState::Needs, &none).shelf(NOW), Shelf::Active, "une décision reste devant");
        assert_eq!(facts(DisplayState::Working, &none).shelf(NOW), Shelf::Working);
        let pinned = CatalogEntry { pinned: true, ..none.clone() };
        assert_eq!(facts(DisplayState::Working, &pinned).shelf(NOW), Shelf::Pinned, "une épinglée ne bouge pas");
        let settled = CatalogEntry { settled: Some(NOW - MINUTE), pinned: true, ..none.clone() };
        assert_eq!(facts(DisplayState::Idle, &settled).shelf(NOW), Shelf::Settled);
        assert_eq!(facts(DisplayState::Needs, &settled).shelf(NOW), Shelf::Pinned, "une décision n'est jamais rangée");
        let snoozed = CatalogEntry { snoozed: Some(NOW + DAY), ..settled };
        assert_eq!(facts(DisplayState::Idle, &snoozed).shelf(NOW), Shelf::Snoozed);
    }

    #[test]
    fn une_session_oubliee_ou_dont_la_pr_est_close_se_classe_seule() {
        let none = CatalogEntry::default();
        fn old(entry: &CatalogEntry) -> Facts<'_> {
            Facts { activity: Some(NOW - SETTLE_AFTER), ..facts(DisplayState::Closed, entry) }
        }
        fn merged(entry: &CatalogEntry) -> Facts<'_> {
            Facts { pr_done: true, ..facts(DisplayState::Idle, entry) }
        }
        assert_eq!(old(&none).settled(NOW), Some(NOW - SETTLE_AFTER));
        assert_eq!(Facts { activity: None, ..old(&none) }.settled(NOW), None, "sans date, on ne devine pas");
        for kept in [
            CatalogEntry { pinned: true, ..none.clone() },
            CatalogEntry { unread: true, ..none.clone() },
            CatalogEntry { kept: Some(NOW - DAY), ..none.clone() },
        ] {
            assert_eq!(old(&kept).settled(NOW), None, "{kept:?}");
        }
        assert_eq!(merged(&none).shelf(NOW), Shelf::Settled);
        assert_eq!(merged(&CatalogEntry { kept: Some(NOW), ..none.clone() }).shelf(NOW), Shelf::Active);
    }

    #[test]
    fn un_report_finit_a_l_heure_ou_des_que_la_session_a_besoin_de_nous() {
        let entry = CatalogEntry { snoozed: Some(NOW + DAY), snoozed_at: Some(NOW - MINUTE), ..Default::default() };
        let idle = facts(DisplayState::Idle, &entry);
        assert!(idle.snoozed(NOW) && !idle.woke(NOW) && idle.status(NOW).is_none());
        assert_eq!((idle.shelf(NOW + DAY), idle.status(NOW + DAY)), (Shelf::Active, Some(RowStatus::Woke)));
        assert!(facts(DisplayState::Working, &entry).snoozed(NOW), "elle travaille sans bruit");
        assert_eq!(facts(DisplayState::Needs, &entry).shelf(NOW), Shelf::Active);
        // Un échec d'avant le report ne la réveille pas, un nouveau si.
        assert!(facts(DisplayState::Failed, &entry).snoozed(NOW));
        let failed = Facts { activity: Some(NOW), ..facts(DisplayState::Failed, &entry) };
        assert_eq!((failed.shelf(NOW), failed.status(NOW)), (Shelf::Active, Some(RowStatus::Failed)));
    }

    #[test]
    fn la_ligne_dit_l_etat_puis_s_efface_une_fois_lue() {
        let none = CatalogEntry::default();
        let question = Facts { question: true, ..facts(DisplayState::Needs, &none) };
        assert_eq!(question.status(NOW), Some(RowStatus::Input));
        assert_eq!(facts(DisplayState::Needs, &none).status(NOW), Some(RowStatus::Approval));
        let unread = CatalogEntry { unread: true, ..none.clone() };
        assert_eq!(facts(DisplayState::Idle, &unread).status(NOW), Some(RowStatus::Done));
        assert_eq!(facts(DisplayState::Failed, &none).status(NOW), Some(RowStatus::Failed));
        let seen = CatalogEntry { visited: Some(NOW), ..none };
        assert_eq!(facts(DisplayState::Failed, &seen).status(NOW), None, "un échec vu ne crie plus");
        assert!(recedes(None, false, false) && recedes(Some(RowStatus::Working), false, false));
        assert!(!recedes(None, true, false) && !recedes(None, false, true) && !recedes(Some(RowStatus::Done), false, false));
    }

    #[test]
    fn les_sections_gardent_les_familles_et_leur_ordre() {
        let entry = |f: fn(&mut CatalogEntry)| {
            let mut e = CatalogEntry::default();
            f(&mut e);
            e
        };
        let entries = [
            ("lu", DisplayState::Idle, entry(|_| {})),
            ("travail-ancien", DisplayState::Working, entry(|_| {})),
            ("travail-neuf", DisplayState::Working, entry(|_| {})),
            ("epingle", DisplayState::Idle, entry(|e| e.pinned = true)),
            ("classe-ancien", DisplayState::Idle, entry(|e| e.settled = Some(1))),
            ("classe-neuf", DisplayState::Idle, entry(|e| e.settled = Some(2))),
            ("chef", DisplayState::Idle, entry(|e| e.settled = Some(3))),
            ("ouvrier", DisplayState::Needs, entry(|_| {})),
            ("loin", DisplayState::Idle, entry(|e| e.snoozed = Some(FOREVER))),
            ("demain", DisplayState::Idle, entry(|e| e.snoozed = Some(NOW + DAY))),
        ];
        let ids: Vec<String> = entries.iter().map(|(id, ..)| id.to_string()).collect();
        let of = |id: &str| entries.iter().find(|(known, ..)| *known == id).map(|(_, state, entry)| facts(*state, entry)).unwrap();
        let parent = |id: &str| (id == "ouvrier").then(|| "chef".to_owned());
        let started = |id: &str| Some(if id == "travail-neuf" { 2 } else { 1 });
        let placed = shelves(&ids, of, parent, started, NOW);
        let shown: Vec<(Shelf, Vec<&str>)> = placed.iter().map(|(s, ids)| (*s, ids.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            shown,
            [
                (Shelf::Pinned, vec!["epingle"]),
                (Shelf::Active, vec!["lu", "chef", "ouvrier"]),
                (Shelf::Working, vec!["travail-neuf", "travail-ancien"]),
                (Shelf::Snoozed, vec!["demain", "loin"]),
                (Shelf::Settled, vec!["classe-neuf", "classe-ancien"]),
            ]
        );
    }

    #[test]
    fn durees_et_reveils() {
        assert_eq!([working_time(40_900), working_time(12 * MINUTE), working_time(65 * MINUTE)], ["40s", "12m", "1h 5m"]);
        assert_eq!(wake_label(NOW + 40 * MINUTE, NOW), "40m");
        assert_eq!(wake_label(NOW + 61 * MINUTE, NOW), "2h");
        assert_eq!(wake_label(NOW + DAY + MINUTE, NOW), "2d");
        assert_eq!(wake_label(FOREVER, NOW), "∞");
    }

    #[test]
    fn les_choix_de_report_suivent_l_heure() {
        let at = |day, hour| Local.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap();
        let labels = |now| snoozes(now).into_iter().map(|s| format!("{} {}", s.label, s.when).trim().to_owned()).collect::<Vec<_>>();
        // Mercredi 23, 14 h.
        assert_eq!(
            labels(at(23, 14)),
            ["In 1 hour 15:00", "In 3 hours 17:00", "This evening 18:00", "Tomorrow 09:00", "Next week Mon 09:00", "Indefinitely"]
        );
        // 15 h : « dans 3 heures » et « ce soir » tombent ensemble ; 20 h : le soir est passé.
        assert_eq!(labels(at(23, 15)).len(), 5);
        assert!(!labels(at(23, 20)).iter().any(|l| l.starts_with("This evening")));
        // Dimanche : demain est lundi. Lundi : la semaine prochaine est dans sept jours.
        assert!(!labels(at(27, 14)).iter().any(|l| l.starts_with("Next week")));
        let monday = snoozes(at(28, 14));
        assert_eq!(monday[4].until, Local.with_ymd_and_hms(2027, 1, 4, 9, 0, 0).unwrap().timestamp_millis());
    }

    /// Les valeurs relevées dans T3 Code 0.1.17.
    #[test]
    fn un_projet_a_les_initiales_et_la_couleur_de_t3_code() {
        assert_eq!(["alpha", "beta", "inser-native", "web2print", "", "x"].map(project_initials), ["AA", "BA", "IN", "W2", "PR", "XX"]);
        assert_eq!(PROJECT_COLORS[project_color("alpha")].0, 0xff8904);
        assert_eq!(PROJECT_COLORS[project_color("beta")].0, 0xfb64b6);
        assert_eq!(project_color(" Alpha "), project_color("alpha"));
    }
}
