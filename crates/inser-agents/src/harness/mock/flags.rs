//! Drapeaux de termorcharness v0.2.2 (port de `harness/mockFlags.ts`), recopiés de `FLAGS`
//! (crates/termorcharness-core/src/flags.rs) : nom, défaut, stade et résumé tels que le harness les
//! sert (`harness_flags`), dans le même ordre ; `settable` : la liste `SETTABLE` de
//! host/termorcharness-host/src/modules.rs. Données du mock seulement. Généré depuis le TypeScript,
//! ne pas retoucher à la main.

use crate::harness::contract::FlagStage;

/// Un drapeau tel que le harness simulé le connaît (le défaut n'est pas dans la vue du contrat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagSpec {
    pub name: &'static str,
    pub default: bool,
    pub stage: FlagStage,
    pub summary: &'static str,
    pub settable: bool,
}

/// Les drapeaux, dans l'ordre de flags.rs.
pub const FLAG_SPECS: &[FlagSpec] = &[
    FlagSpec { name: "claude.sdk", default: true, stage: FlagStage::Beta, settable: false, summary: "En mode termorcharness, Claude passe par le SDK public (pont termorcharness-claude-sdk) avec le binaire officiel et son propre login. Actif par défaut ; désactivé, termorcharness pilote `claude -p` directement." },
    FlagSpec { name: "claude.auto_classifier", default: false, stage: FlagStage::Experimental, settable: true, summary: "Par défaut, en mode Auto avec le pont SDK et un kernel isolé, le harness et le +                  sandbox contrôlent seuls les appels à run_code. Active ce flag pour rétablir la +                  vérification par Claude Code. Sans isolation du kernel, Claude Code vérifie +                  toujours ces appels." },
    FlagSpec { name: "claude.refusal_fallback", default: false, stage: FlagStage::Experimental, settable: false, summary: "Quand le modèle refuse de répondre, Claude Code reprend sur un autre modèle et le garde pour la session ; chaque bascule est journalisée (claude.refusal). Inactif, un refus termine le tour." },
    FlagSpec { name: "claude.native_memory", default: false, stage: FlagStage::Experimental, settable: false, summary: "Claude, en mode termorcharness, reçoit avec le premier message de sa session puis à chaque changement, en lecture seule, l'index MEMORY.md que Claude Code tient lui-même pour ce dossier (~/.claude/projects/<clé>/memory), présenté comme des notes non vérifiées et non comme des règles ; secrets masqués, rien n'y est écrit. La clé est celle de Claude Code, qui partage ces notes entre les chemins de même clé (example_a et example-a). Non relayée : worktree lié. settings.json n'est pas lu : une mémoire qui y est déplacée ou coupée est quand même relayée depuis le dossier par défaut. Défauts connus, à laisser éteint : un dossier .git créé par la sandbox peut changer l'index lu, des notes supprimées peuvent revenir à la reprise d'une session, et une note citée par le modèle passe dans le résumé donné à un autre moteur." },
    FlagSpec { name: "web.access", default: true, stage: FlagStage::Beta, settable: true, summary: "Accès au web public actif par défaut avec termorcharness.fetch et termorcharness.web_search. +                  En modes Demander et Auto, une carte est requise pour les appels sans +                  autorisation applicable et pour chaque appel d’une tâche contaminée." },
    FlagSpec { name: "runtime.context", default: false, stage: FlagStage::Experimental, settable: false, summary: "Contexte durable, reprise et compaction pilotés par le harness." },
    FlagSpec { name: "runtime.verify", default: false, stage: FlagStage::Experimental, settable: false, summary: "Vérification indépendante et au plus deux corrections par tour." },
    FlagSpec { name: "runtime.self_check", default: false, stage: FlagStage::Experimental, settable: false, summary: "Après une modification de fichier ou une commande en arrière-plan, le modèle refait une fois les contrôles de la consigne et corrige uniquement les écarts constatés. La première réponse est conservée si l’audit ne change aucun fichier." },
    FlagSpec { name: "runtime.goal", default: false, stage: FlagStage::Experimental, settable: false, summary: "Un objectif persiste d’un tour à l’autre : le harness relance le modèle jusqu’à ce qu’il le déclare atteint et que les vérifications déclarées passent, ou qu’un garde-fou l’arrête." },
    FlagSpec { name: "kernel.explicit_messages", default: false, stage: FlagStage::Experimental, settable: false, summary: "Les messages du modèle dans le chat passent par termorcharness.say en mode Termorcharness." },
    FlagSpec { name: "kernel.rlm", default: false, stage: FlagStage::Experimental, settable: false, summary: "Cellules Python asynchrones et sous-appels ; inclut kernel.jobs." },
    FlagSpec { name: "kernel.jobs", default: true, stage: FlagStage::Beta, settable: false, summary: "termorcharness.run(commande) lance une commande en arrière-plan avec les droits du kernel de la tâche et rend la main aussitôt ; le modèle est prévenu à la fin, et une session inactive se réveille pour la suite." },
    FlagSpec { name: "kernel.rlm_state", default: false, stage: FlagStage::Experimental, settable: false, summary: "Sauvegarde explicite de données Python structurées par session." },
    FlagSpec { name: "kernel.rlm_variables", default: false, stage: FlagStage::Experimental, settable: false, summary: "Les variables Python de premier niveau en JSON pur sont gardées en mémoire par l'hôte et remises dans un kernel qui redémarre pendant la session ; rien n'est écrit sur disque ni rendu à la réouverture." },
    FlagSpec { name: "kernel.keep_outputs", default: false, stage: FlagStage::Experimental, settable: false, summary: "Quand la sortie d'une cellule est coupée, le kernel la garde en entier dans un fichier de son dossier de travail et le résultat le nomme. Défauts connus, à laisser éteint : un secret masqué dans le résultat peut rester en clair dans ce fichier." },
    FlagSpec { name: "engine.sandbox", default: true, stage: FlagStage::Beta, settable: false, summary: "En mode termorcharness, les moteurs (codex app-server, Claude Code, agents ACP) tournent sous le sandbox de la plateforme (Seatbelt, AppContainer, Landlock) : HTTPS sortant, DNS, trousseau sur macOS, leur dossier de compte et les worktrees en lecture ; le reste du disque utilisateur est illisible. Actif par défaut ; sans effet sur une machine SSH (termorcharness-server) ni dans un conteneur de banc, qui n'ont pas de sandbox." },
    FlagSpec { name: "sandbox.windows_guard", default: false, stage: FlagStage::Experimental, settable: false, summary: "Windows seulement. Le kernel d'une tâche ne peut plus modifier le .git du worktree : le fichier .git d'un worktree lié, ou config, config.worktree, commondir et hooks d'un dossier .git, par des refus d'ACL posés au lancement sur ce qui existe alors. Le type de chaque entrée est vérifié par son nom, sans suivre de lien, juste avant que l'ACL soit écrite par nom, comme pour les autres chemins protégés. L'hôte écrit aussi dans son journal, à l'ouverture, les préconditions connues d'AppContainer que la machine ne remplit pas (lanceur absent, données sous C:\\Users), en lecture seule et sans rien refuser. Écrit sans machine Windows et jamais exécuté : à n'activer que pour le vérifier (procédure dans docs/agents/windows.md). Les refus posés restent sur les fichiers quand le flag est coupé. Défauts connus, à laisser éteint : listés dans docs/agents/windows.md (DACL sauvegardée et restaurée par nom, entrée de refus déjà présente sans héritage acceptée, verrou des ACL tenu pendant tout le parcours du .git)." },
    FlagSpec { name: "sandbox.windows_trial_launch", default: false, stage: FlagStage::Experimental, settable: false, summary: "Windows seulement. À son ouverture, l'hôte fait un lancement d'essai par le lanceur AppContainer (hostname.exe, environnement vidé sauf l'essentiel de Windows, dossier jetable sous les données, 30 s au plus) et n'en écrit le résultat que dans son journal : rien n'est refusé ni décidé d'après lui. Écrit sans machine Windows et jamais exécuté. Défauts connus, à laisser éteint (docs/agents/windows.md) : le dossier parent existant est cru sur son nom, et une jonction à sa place ferait réécrire des ACL ailleurs par l'hôte ; un délai dépassé qui tue le lanceur peut laisser un enfant créé suspendu, pas encore dans le job qui le tuerait ; la lecture de la sortie d'erreur d'un lanceur en échec n'a pas de délai." },
    FlagSpec { name: "sandbox.linux_absent_guard", default: false, stage: FlagStage::Experimental, settable: false, summary: "Linux seulement. Un chemin protégé absent au lancement du kernel (.env, Cargo.lock, .github…) n'est plus créable par la cellule : le lanceur crée à sa place un fichier vide, toujours un fichier, monté en lecture seule comme les autres chemins protégés, et le supprime à la fin s'il est encore vide et le même. Un registre dans le dossier de données permet au lancement suivant de supprimer ce qu'un kernel tué a laissé. Activé, il peut supprimer ou créer un fichier vide hors du worktree ; ses fichiers vides sont visibles dans git status et entrent dans le changement de la tâche. Défauts connus, à laisser éteint : docs/agents/linux.md." },
    FlagSpec { name: "search.grep", default: false, stage: FlagStage::Beta, settable: false, summary: "termorcharness.grep(motif, …) dans le kernel : le harness cherche dans le worktree (fichiers que git voit), lecture seule, résultats bornés, journalisés en résumé ; annoncé au modèle dans ses consignes." },
    FlagSpec { name: "search.index", default: false, stage: FlagStage::Experimental, settable: false, summary: "termorcharness.grep répond depuis un index trigrammes du commit de base (construit en arrière-plan, partagé par dépôt), plus les fichiers modifiés suivis par FSEvents ; inclut search.grep." },
    FlagSpec { name: "kernel.python_env", default: true, stage: FlagStage::Beta, settable: false, summary: "Le kernel tourne dans l'environnement Python de termorcharness (venv du Python de la machine, pandas, numpy, matplotlib, pillow, python-dotenv épinglés par sha256), préparé hors tour à l'ouverture de l'app ou par termorcharness python-env prepare ; sinon le Python de la machine, comme avant. Coupé : ni préparation ni usage." },
    FlagSpec { name: "quota.fallback", default: false, stage: FlagStage::Experimental, settable: true, summary: "Avant un tour, une session dont l'instance a un quota épuisé (relu à l'instant) bascule sur une instance de secours listée dans engine-fallbacks.json, par le changement de moteur habituel (reprise avec résumé) ; chaque décision est journalisée. Usage inconnu : aucune bascule." },
    FlagSpec { name: "quota.wait", default: false, stage: FlagStage::Experimental, settable: true, summary: "Dans une session ouverte, un tour refusé parce que le quota de l'abonnement est épuisé, quand le moteur donne l'heure de retour dans un champ structuré et que le tour n'a rien fait, attend cette heure (plus 10 s) puis renvoie la même demande sur le même compte : trois réveils et sept jours au plus, annulé par l'interruption, un autre message ou la fermeture, abandonné au redémarrage." },
    FlagSpec { name: "secrets.broker", default: false, stage: FlagStage::Experimental, settable: true, summary: "termorcharness.service(identité, url, …) dans le kernel : le harness appelle un service HTTPS sous une identité déclarée dans secret-identities.json et ajoute lui-même son secret (trousseau, sinon fichier privé) ; le kernel ne le voit jamais. Hôtes déclarés seulement, aucune redirection suivie, une carte par appel dans tous les modes." },
    FlagSpec { name: "providers.declarative", default: false, stage: FlagStage::Experimental, settable: true, summary: "Une instance de providers.json peut viser un point d'accès HTTPS compatible OpenAI (baseUrl, protocole, modèles déclarés ou découverts, clé dans le coffre de la machine) sans code de plus. Coupé : ces instances restent listées indisponibles." },
    FlagSpec { name: "schedules", default: false, stage: FlagStage::Experimental, settable: true, summary: "L'hôte démarre une tâche ordinaire aux heures de schedules.json (dossier de données de la machine) : heures fixes ou intervalle, jours de la semaine, jamais plus large que le mode Auto. Coupé : ni boucle ni lecture du fichier." },
    FlagSpec { name: "changes.rebase", default: false, stage: FlagStage::Experimental, settable: true, summary: "Quand le commit du projet a avancé depuis le départ d'une tâche, l'utilisateur peut rejouer ses changements dessus (fusion à trois voies sans copie de travail, termorcharness task rebase) : un checkpoint de sauvegarde d'abord, l'annulation par sa restauration ; un conflit ne change rien et nomme ses fichiers. Coupé : refusé." },
    FlagSpec { name: "plan.combine", default: false, stage: FlagStage::Experimental, settable: true, summary: "Une tâche d'un plan peut demander `combine` : son travailleur part du dossier du coordinateur avec les changements des tâches qu'elle suit déjà appliqués (fusion à trois voies, sans toucher aucune copie de travail), pour intégrer, tester et rendre un seul changement à appliquer. Un conflit fait échouer la tâche en nommant les fichiers. Coupé : le champ n'existe pas." },
    FlagSpec { name: "plan.auto-advance", default: false, stage: FlagStage::Experimental, settable: false, summary: "Les nouveaux plans avancent à la fin des travailleurs et à la réouverture du coordinateur, sans réveiller son modèle." },
    FlagSpec { name: "plan.revision", default: false, stage: FlagStage::Experimental, settable: false, summary: "Le coordinateur propose un nœud supplémentaire à partir d’un résultat accepté ; chaque extension requiert l’accord de l’utilisateur." },
    FlagSpec { name: "orchestration.mail", default: false, stage: FlagStage::Experimental, settable: false, summary: "Le coordinateur envoie un message à un travailleur, livré à son prochain tour." },
    FlagSpec { name: "orchestration.wake", default: false, stage: FlagStage::Experimental, settable: false, summary: "Réveille un coordinateur inactif quand un travailleur finit, si sa session l’autorise." },
    FlagSpec { name: "orchestration.systems", default: false, stage: FlagStage::Experimental, settable: false, summary: "Importe et utilise des systèmes d’orchestration déclaratifs." },
    FlagSpec { name: "orchestration.pool", default: false, stage: FlagStage::Experimental, settable: false, summary: "Partage un budget entre un coordinateur, ses travailleurs et leurs sous-agents." },
    FlagSpec { name: "orchestration.cross-project", default: false, stage: FlagStage::Experimental, settable: false, summary: "Propose des missions dans les projets explicitement autorisés." },
    FlagSpec { name: "orchestration.schedule-proposals", default: false, stage: FlagStage::Experimental, settable: false, summary: "Permet au coordinateur de proposer une planification à valider." },
    FlagSpec { name: "review.loop", default: false, stage: FlagStage::Experimental, settable: false, summary: "Relit les missions avec les remarques de l’utilisateur et un nombre de révisions borné." },
    FlagSpec { name: "extensions", default: false, stage: FlagStage::Experimental, settable: true, summary: "Des paquets de skills, de commandes et de serveurs MCP écrits par d'autres, lus dans un dépôt Git ou un dossier, montrés à l'utilisateur, puis chargés depuis la copie qu'il a acceptée." },
    FlagSpec { name: "memory.notes", default: false, stage: FlagStage::Experimental, settable: true, summary: "Des notes que l'utilisateur a écrites ou acceptées, pour un projet ou pour tous, données comme des faits à chaque nouvelle session, quel que soit son moteur. Aucune n'est gardée sans son accord sur le texte exact. Éteint : aucune n'est donnée ni ajoutée ; celles déjà gardées se lisent et s'oublient encore." },
    FlagSpec { name: "changes.publish", default: false, stage: FlagStage::Experimental, settable: true, summary: "Publier une tâche : un seul commit (dernier checkpoint sur la base de la tâche) sur une nouvelle branche termorcharness/<nom> poussée sur origin avec les identifiants git de l'utilisateur, jamais forcée, puis une pull request en brouillon (gh) ou son adresse. Copie de travail, index et branches existantes intacts. Coupé : refusé." },
];

/// Le drapeau `name`, s'il existe.
pub fn flag_spec(name: &str) -> Option<&'static FlagSpec> {
    FLAG_SPECS.iter().find(|s| s.name == name)
}

// ---------- drapeaux propres au mock (pas des drapeaux de termorcharness) ----------

/// Ancienne clé `localStorage` des méthodes inconnues ; ici la variable d'environnement
/// `INSER_MOCK_UNKNOWN_METHODS` (voir [`super::machine_options`]).
pub const MOCK_UNKNOWN_METHODS_KEY: &str = "inser.mock.unknownMethods";

/// Les noms `harness_*` d'une liste séparée par des virgules ; le reste est ignoré.
pub fn parse_unknown_methods(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|m| {
            m.strip_prefix("harness_")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        })
        .map(str::to_string)
        .collect()
}

/// Ancienne clé `localStorage` d'une panne simulée ; ici `INSER_MOCK_HARNESS_DOWN`.
pub const MOCK_HARNESS_DOWN_KEY: &str = "inser.mock.harnessDown";

/// Pourquoi le harness simulé ne répond plus : le daemon quitte aussitôt, ou le paquet manque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MockDown {
    Daemon,
    Package,
}

/// `daemon` ou `package` ; toute autre valeur (ou rien) : le harness simulé répond.
pub fn parse_harness_down(raw: Option<&str>) -> Option<MockDown> {
    match raw.map(str::trim) {
        Some("daemon") => Some(MockDown::Daemon),
        Some("package") => Some(MockDown::Package),
        _ => None,
    }
}
