//! Vérifier sur simulateur iOS ou émulateur Android (US26, T128) : le parcours, sans vue ni E/S.
//!
//! Une seule étape à la fois ([`Step`]) : lister sur demande → choisir une cible → la réserver
//! → la démarrer si elle est éteinte → choisir une application déjà présente → l'ouvrir après
//! accord → capturer → joindre l'image au seul brouillon visé (et pouvoir la retirer) →
//! libérer. Libérer rend seulement la réservation, après confirmation : l'appareil ne reçoit
//! aucune commande. « Éteindre cet appareil » est un geste distinct, pour le simulateur iOS
//! seulement, confirmé par une question qui nomme la cible (nom, version du système, fin de
//! l'UDID) et liée au bail, à sa génération et au nom montré : le service envoie une seule
//! commande et rend la réservation seulement si l'arrêt est constaté. Un émulateur Android
//! s'éteint depuis sa propre fenêtre. « Relire l'état » relit la cible réservée sans rien
//! démarrer ni arrêter.
//! Chaque demande porte un numéro ([`Ticket`]) : une réponse tardive d'une demande remplacée est
//! ignorée.
//!
//! La réservation vit dans le journal d'`inser-core`, pas ici : changer de session ou perdre la
//! connexion laisse la réservation en place ; au retour, [`DeviceFlow::mark_stale`] puis
//! [`DeviceFlow::begin_resume`] la font relire (détenteur, état, origine) avant toute action.
//!
//! La pièce jointe réutilise le parcours d'US25 : image finale ([`render_final`]), PNG
//! ([`encode_png`]), miniature, [`Destination`] et limites du compositeur. Elle porte sa propre
//! copie de la provenance : dans son nom et dans le PNG (bloc `iTXt`).

use inser_core::backend::devices::{
    AppId, AppInfo, Availability, DeviceError, DeviceId, DeviceShot, Holder, Listing, Lease, OpenConsent, Platform, Power, Provenance, Released, Reservation, StopConsent,
    StopOutcome, VirtualDevice,
};
use inser_core::i18n::tr;

use crate::compose::attachments::{draft_file, limit_error};
use crate::compose::drafts::DraftFile;
use crate::thread::images::capture::{encode_png, render_final, thumbnail, AttachRefusal, Destination, FinalImage, THUMBNAIL_SIDE};

/// Le numéro d'une demande en cours.
pub type Ticket = u64;

/// Ce que le service est en train de faire pour ce parcours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Listing,
    Reserving,
    Booting,
    LoadingApps,
    Opening,
    Capturing,
    /// « Relire l'état » de la cible réservée.
    Refreshing,
    Releasing,
    /// « Éteindre cet appareil », confirmé.
    Stopping,
    Resuming,
}

impl Work {
    pub fn label(self) -> &'static str {
        match self {
            Self::Listing => tr("Looking for virtual devices…", "Recherche des appareils virtuels…"),
            Self::Reserving => tr("Reserving the device…", "Réservation de l’appareil…"),
            Self::Booting => tr("Starting the device…", "Démarrage de l’appareil…"),
            Self::LoadingApps => tr("Reading the apps on the device…", "Lecture des applications de l’appareil…"),
            Self::Opening => tr("Opening the app…", "Ouverture de l’application…"),
            Self::Capturing => tr("Capturing the reserved device…", "Capture de l’appareil réservé…"),
            Self::Refreshing => tr("Reading the device state again…", "Relecture de l’état de l’appareil…"),
            Self::Releasing => tr("Releasing the reservation…", "Libération de la réservation…"),
            Self::Stopping => tr("Shutting the device down…", "Arrêt de l’appareil…"),
            Self::Resuming => tr("Reading this session’s reservation again…", "Relecture de la réservation de cette session…"),
        }
    }
}

/// L'étape montrée.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Rien n'est demandé : aucun outil n'a été interrogé.
    Idle,
    Working(Work),
    /// Choisir une cible dans la liste relue.
    Choose,
    /// La cible est réservée : la démarrer, ou choisir l'application.
    Reserved,
    /// Accord explicite pour ouvrir cette application sur cette cible.
    ConfirmOpen(AppInfo),
    /// L'application est ouverte : capturer.
    Ready,
    /// Une capture attend : la joindre au brouillon ou l'écarter.
    Preview,
    /// L'image est jointe au brouillon : elle peut être retirée.
    Attached,
    /// Confirmer la libération de la réservation (rien n'est demandé au service avant).
    ConfirmRelease,
    Released(Released),
    /// Confirmer l'arrêt de la cible (rien n'est demandé au service avant).
    ConfirmStop,
    /// Ce que l'arrêt a établi : réservation rendue, ou gardée (relire, libérer).
    Stopped(Box<StopOutcome>),
    Refused(DeviceError),
}

/// Ce qu'un clic sur une cible de la liste peut faire. Une réservation expirée d'une autre
/// session se demande aussi : le service la relit et la refuse avec sa génération, puis seule la
/// décision explicite « Reprendre cette réservation expirée » la reprend.
pub fn can_reserve(availability: Availability) -> bool {
    matches!(availability, Availability::Free | Availability::Mine | Availability::ExpiredOther)
}

/// Le libellé d'une disponibilité.
pub fn availability_label(availability: Availability) -> &'static str {
    match availability {
        Availability::Free => tr("Free", "Libre"),
        Availability::Mine => tr("Reserved by this session", "Réservé par cette session"),
        Availability::HeldByOther => tr("Used by another session", "Utilisé par une autre session"),
        Availability::ExpiredOther => tr("Another session’s reservation expired", "Réservation d’une autre session expirée"),
        Availability::Uncertain => tr("Owner can’t be confirmed", "Détenteur non confirmé"),
    }
}

/// La cible d'« Éteindre » telle que la question la nomme : le nom montré, la version du système
/// et la fin de l'identifiant (UDID), pour distinguer deux simulateurs homonymes.
pub fn stop_target(reservation: &Reservation) -> String {
    let id = id_tail(&reservation.device);
    let os = if reservation.hold.os_version.is_empty() { String::new() } else { format!("{} {}, ", reservation.platform.label(), reservation.hold.os_version) };
    format!("{} ({os}{} {id})", reservation.hold.device_name, tr("ID", "identifiant"))
}

/// La fin de l'identifiant d'un appareil (UDID) : ses six derniers caractères après « … », ou
/// l'identifiant entier s'il est court.
pub fn id_tail(id: &DeviceId) -> String {
    const TAIL: usize = 6;
    let id = id.as_str();
    let count = id.chars().count();
    if count > TAIL { format!("…{}", id.chars().skip(count - TAIL).collect::<String>()) } else { id.to_owned() }
}

/// La fin de l'identifiant de `device`, s'il a un homonyme parmi `devices` (même plateforme, même
/// nom, même version, autre identifiant) ; sinon rien.
pub fn twin_id(device: &VirtualDevice, devices: &[&VirtualDevice]) -> Option<String> {
    let twin = devices.iter().any(|d| d.id != device.id && d.platform == device.platform && d.name == device.name && d.os_version == device.os_version);
    twin.then(|| format!("{} {}", tr("ID", "identifiant"), id_tail(&device.id)))
}

/// La ligne d'un appareil dans la liste : nom, système, état, disponibilité. Un appareil qui a un
/// homonyme parmi `devices` (même plateforme, même nom, même version, autre identifiant) montre
/// aussi la fin de son identifiant, comme la question d'« Éteindre » ; les autres lignes ne
/// changent pas.
pub fn list_label(device: &VirtualDevice, availability: Availability, devices: &[&VirtualDevice]) -> String {
    let os = if device.os_version.is_empty() { String::new() } else { format!(" {}", device.os_version) };
    let id = twin_id(device, devices).map(|id| format!(" · {id}")).unwrap_or_default();
    format!("{} · {}{os}{id} · {} · {}", device.name, device.platform.label(), device.power.label(), availability_label(availability))
}

/// Le nom de la pièce : plateforme, version, application et orientation, sans nom d'appareil
/// ni de session. Seuls lettres, chiffres, `.`, `_` et `-` sont gardés.
pub fn proof_name(p: &Provenance) -> String {
    let clean = |s: &str| -> String {
        let kept: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
        kept.trim_matches(|c| c == '.' || c == '_').chars().take(64).collect()
    };
    let mut parts = vec![p.platform.slug().to_owned()];
    if !p.os_version.is_empty() {
        parts.push(clean(&p.os_version));
    }
    parts.push(clean(&p.app_id));
    if let Some(v) = p.app_version.as_deref() {
        parts.push(clean(v));
    }
    parts.push(p.orientation.slug().to_owned());
    format!("{}.png", parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-"))
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// Clé du bloc `iTXt` qui porte la provenance (JSON) dans le PNG.
pub const PROVENANCE_KEY: &str = "Inser-Device-Provenance";

/// Ajoute à `png` (sorti d'[`encode_png`]) des blocs `iTXt` UTF-8, juste après l'en-tête.
pub fn with_text(png: &[u8], entries: &[(&str, &str)]) -> Vec<u8> {
    const AFTER_IHDR: usize = 8 + 25;
    if png.len() < AFTER_IHDR {
        return png.to_vec();
    }
    let mut out = png[..AFTER_IHDR].to_vec();
    for (key, text) in entries {
        let mut data = key.as_bytes().to_vec();
        data.extend_from_slice(&[0, 0, 0, 0, 0]);
        data.extend_from_slice(text.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(b"iTXt");
        out.extend_from_slice(&data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out.extend_from_slice(&png[AFTER_IHDR..]);
    out
}

/// Relit la provenance d'une pièce produite par [`proof_attachment`] (contenu PNG brut).
pub fn read_provenance(png: &[u8]) -> Option<Provenance> {
    let mut at = 8;
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().ok()?) as usize;
        let kind = &png[at + 4..at + 8];
        let data = png.get(at + 8..at + 8 + len)?;
        if kind == b"iTXt"
            && let Some(rest) = data.strip_prefix(PROVENANCE_KEY.as_bytes()).and_then(|r| r.strip_prefix(&[0, 0, 0, 0, 0]))
        {
            return serde_json::from_slice(rest).ok();
        }
        at += 12 + len;
    }
    None
}

/// La pièce prête à joindre.
pub struct ProofAttachment {
    pub destination: Destination,
    pub file: DraftFile,
    pub thumbnail: FinalImage,
    pub provenance: Provenance,
}

/// L'image de `shot` pour le brouillon `destination` ; `attached` : tailles déjà jointes.
pub fn proof_attachment(shot: &DeviceShot, destination: &Destination, attached: &[u64]) -> Result<ProofAttachment, AttachRefusal> {
    let image = render_final(&shot.frame, None, &[]);
    let provenance = shot.provenance.clone();
    let json = serde_json::to_string(&provenance).unwrap_or_default();
    let png = with_text(&encode_png(&image), &[(PROVENANCE_KEY, &json), ("Description", &provenance.summary())]);
    if let Some(message) = limit_error(attached, &[png.len() as u64]) {
        return Err(AttachRefusal::Limit(message));
    }
    Ok(ProofAttachment { destination: destination.clone(), file: draft_file(&proof_name(&provenance), &png), thumbnail: thumbnail(&image, THUMBNAIL_SIDE), provenance })
}

/// Retire de `files` la seule pièce identique à `file` ; faux si elle n'y est plus.
pub fn remove_exact(files: &mut Vec<DraftFile>, file: &DraftFile) -> bool {
    match files.iter().position(|f| f == file) {
        Some(at) => {
            files.remove(at);
            true
        }
        None => false,
    }
}

/// Le parcours d'une session.
pub struct DeviceFlow {
    holder: Holder,
    step: Step,
    listing: Listing,
    /// La cible demandée (pour reprendre une réservation expirée après décision).
    target: Option<(Platform, DeviceId)>,
    reservation: Option<Reservation>,
    /// La liste lue des applications : `None` tant qu'aucune n'a été lue, `Some(vec![])` pour
    /// une liste lue et vide. Elle naît à la lecture et meurt avec la réservation.
    apps: Option<Vec<AppInfo>>,
    app: Option<AppInfo>,
    shot: Option<DeviceShot>,
    /// Le brouillon visé à la capture, et s'il reste confirmé.
    shot_destination: Option<Destination>,
    confirmed: bool,
    attached: Option<(Destination, DraftFile, Provenance)>,
    pending: Option<(Ticket, Work)>,
    next: Ticket,
    stale: bool,
}

impl DeviceFlow {
    pub fn new(holder: Holder) -> Self {
        Self {
            holder,
            step: Step::Idle,
            listing: Listing::default(),
            target: None,
            reservation: None,
            apps: None,
            app: None,
            shot: None,
            shot_destination: None,
            confirmed: true,
            attached: None,
            pending: None,
            next: 0,
            stale: false,
        }
    }

    pub fn holder(&self) -> &Holder {
        &self.holder
    }

    pub fn step(&self) -> &Step {
        &self.step
    }

    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    pub fn reservation(&self) -> Option<&Reservation> {
        self.reservation.as_ref()
    }

    pub fn lease(&self) -> Option<Lease> {
        self.reservation.as_ref().map(Reservation::lease)
    }

    /// La liste lue (`None` : aucune lecture ; `Some(&[])` : lue, vide).
    pub fn apps(&self) -> Option<&[AppInfo]> {
        self.apps.as_deref()
    }

    pub fn app(&self) -> Option<&AppInfo> {
        self.app.as_ref()
    }

    pub fn shot(&self) -> Option<&DeviceShot> {
        self.shot.as_ref()
    }

    pub fn shot_destination(&self) -> Option<&Destination> {
        self.shot_destination.as_ref()
    }

    pub fn needs_confirmation(&self) -> bool {
        !self.confirmed
    }

    pub fn attached(&self) -> Option<&(Destination, DraftFile, Provenance)> {
        self.attached.as_ref()
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    pub fn is_working(&self) -> bool {
        self.pending.is_some()
    }

    fn begin(&mut self, work: Work) -> Option<Ticket> {
        if self.pending.is_some() {
            return None;
        }
        self.next += 1;
        self.pending = Some((self.next, work));
        self.step = Step::Working(work);
        Some(self.next)
    }

    /// Vrai (et la demande close) si `ticket` est la demande `work` en cours.
    fn accept(&mut self, ticket: Ticket, work: Work) -> bool {
        if self.pending == Some((ticket, work)) {
            self.pending = None;
            true
        } else {
            false
        }
    }

    /// L'étape après une action sur une cible réservée.
    fn settled(&self) -> Step {
        match (&self.reservation, &self.app) {
            (Some(r), Some(_)) if r.power == Power::Running => Step::Ready,
            (Some(_), _) => Step::Reserved,
            (None, _) => Step::Choose,
        }
    }

    /// Un appareil relu éteint ou en démarrage n'a plus d'application ouverte : elle est à ouvrir
    /// de nouveau, et « Annuler » dans la question « Ouvrir » ramène à la liste.
    fn forget_closed_app(&mut self) {
        if self.reservation.as_ref().is_some_and(|r| matches!(r.power, Power::Off | Power::Booting)) {
            self.app = None;
        }
    }

    fn refuse(&mut self, error: DeviceError) {
        match error {
            DeviceError::Lost => self.drop_reservation(),
            // Le journal ne retient plus d'application (deux ouvertures concurrentes) : « Retour »
            // ramène à la liste, où en ouvrir une.
            DeviceError::NoApp => self.app = None,
            _ => {}
        }
        self.step = Step::Refused(error);
    }

    fn drop_reservation(&mut self) {
        self.reservation = None;
        self.app = None;
        self.apps = None;
        self.shot = None;
    }

    /// « Chercher les appareils » : seul ce geste interroge les outils.
    pub fn begin_list(&mut self) -> Option<Ticket> {
        self.begin(Work::Listing)
    }

    pub fn listed(&mut self, ticket: Ticket, listing: Listing) {
        if self.accept(ticket, Work::Listing) {
            self.listing = listing;
            self.step = Step::Choose;
        }
    }

    /// Réserver la cible choisie.
    pub fn begin_reserve(&mut self, platform: Platform, device: DeviceId) -> Option<Ticket> {
        if self.reservation.as_ref().is_some_and(|r| r.device != device || r.platform != platform) {
            return None;
        }
        let ticket = self.begin(Work::Reserving)?;
        self.target = Some((platform, device));
        Some(ticket)
    }

    /// La réservation expirée que le refus courant propose de reprendre : appareil et génération.
    pub fn expired_target(&self) -> Option<(Platform, DeviceId, u64)> {
        let Step::Refused(DeviceError::ExpiredHeldByOther { generation }) = self.step else { return None };
        let (platform, device) = self.target.clone()?;
        Some((platform, device, generation))
    }

    /// Reprendre une réservation expirée d'une autre session : seulement depuis son refus.
    pub fn begin_take_over(&mut self) -> Option<(Ticket, Platform, DeviceId, u64)> {
        let (platform, device, generation) = self.expired_target()?;
        let ticket = self.begin(Work::Reserving)?;
        Some((ticket, platform, device, generation))
    }

    pub fn reserved(&mut self, ticket: Ticket, result: Result<Reservation, DeviceError>) {
        if !self.accept(ticket, Work::Reserving) {
            return;
        }
        match result {
            Ok(reservation) => {
                self.app = reservation.hold.app.as_ref().and_then(|id| self.apps.iter().flatten().find(|a| a.id == *id).cloned()).or_else(|| self.app.clone().filter(|a| reservation.hold.app.as_ref() == Some(&a.id)));
                self.reservation = Some(reservation);
                self.forget_closed_app();
                self.step = self.settled();
            }
            Err(error) => self.refuse(error),
        }
    }

    /// Démarrer la cible réservée, éteinte.
    pub fn begin_boot(&mut self) -> Option<(Ticket, Lease)> {
        let lease = self.lease().filter(|_| self.step == Step::Reserved && self.reservation.as_ref().is_some_and(|r| r.power == Power::Off))?;
        Some((self.begin(Work::Booting)?, lease))
    }

    pub fn booted(&mut self, ticket: Ticket, result: Result<Reservation, DeviceError>) {
        if !self.accept(ticket, Work::Booting) {
            return;
        }
        match result {
            Ok(reservation) => {
                self.reservation = Some(reservation);
                self.app = None;
                self.step = Step::Reserved;
            }
            Err(error) => self.refuse(error),
        }
    }

    /// Lire les applications déjà présentes sur la cible allumée.
    pub fn begin_apps(&mut self) -> Option<(Ticket, Lease)> {
        let lease = self.lease().filter(|_| matches!(self.step, Step::Reserved | Step::Ready) && self.reservation.as_ref().is_some_and(|r| r.power == Power::Running))?;
        Some((self.begin(Work::LoadingApps)?, lease))
    }

    pub fn apps_loaded(&mut self, ticket: Ticket, result: Result<Vec<AppInfo>, DeviceError>) {
        if !self.accept(ticket, Work::LoadingApps) {
            return;
        }
        match result {
            Ok(apps) => {
                self.apps = Some(apps);
                self.step = Step::Reserved;
            }
            Err(error) => self.refuse(error),
        }
    }

    /// Choisir une application de la liste : l'accord est demandé ensuite.
    pub fn choose_app(&mut self, app: &AppId) -> bool {
        let Some(info) = self.apps.iter().flatten().find(|a| a.id == *app).cloned().filter(|_| matches!(self.step, Step::Reserved | Step::Ready)) else { return false };
        self.step = Step::ConfirmOpen(info);
        true
    }

    pub fn cancel_open(&mut self) {
        if matches!(self.step, Step::ConfirmOpen(_)) {
            self.step = self.settled();
        }
    }

    /// L'accord donné, à appeler dans le gestionnaire du clic « Ouvrir ».
    pub fn confirm_open(&mut self) -> Option<(Ticket, Lease, OpenConsent)> {
        let Step::ConfirmOpen(app) = self.step.clone() else { return None };
        let lease = self.lease()?;
        let consent = OpenConsent::confirmed(&lease, &app.id);
        let ticket = self.begin(Work::Opening)?;
        self.app = Some(app);
        Some((ticket, lease, consent))
    }

    pub fn opened(&mut self, ticket: Ticket, result: Result<Reservation, DeviceError>) {
        if !self.accept(ticket, Work::Opening) {
            return;
        }
        match result {
            Ok(reservation) => {
                let kept = reservation.hold.app.is_some();
                self.reservation = Some(reservation);
                if kept { self.step = Step::Ready } else { self.refuse(DeviceError::NoApp) }
            }
            Err(error) => {
                self.app = None;
                self.refuse(error);
            }
        }
    }

    /// Capturer la cible réservée pour le brouillon `destination`.
    pub fn begin_capture(&mut self, destination: Destination) -> Option<(Ticket, Lease)> {
        let lease = self.lease().filter(|_| matches!(self.step, Step::Ready | Step::Attached))?;
        let ticket = self.begin(Work::Capturing)?;
        self.shot_destination = Some(destination);
        self.confirmed = true;
        Some((ticket, lease))
    }

    pub fn captured(&mut self, ticket: Ticket, result: Result<DeviceShot, DeviceError>) {
        if !self.accept(ticket, Work::Capturing) {
            return;
        }
        match result {
            Ok(shot) => {
                self.shot = Some(shot);
                self.step = Step::Preview;
            }
            Err(error) => self.refuse(error),
        }
    }

    /// Le brouillon montré a changé : la destination devra être reconfirmée.
    pub fn destination_changed(&mut self, current: &Destination) {
        if self.shot_destination.as_ref().is_some_and(|d| d != current) {
            self.confirmed = false;
        }
    }

    pub fn confirm_destination(&mut self, current: Destination) {
        self.shot_destination = Some(current);
        self.confirmed = true;
    }

    /// Joint l'image au brouillon `current`, s'il est la destination confirmée. L'original est
    /// effacé à l'ajout.
    pub fn attach(&mut self, current: &Destination, attached: &[u64]) -> Result<ProofAttachment, AttachRefusal> {
        let shot = self.shot.as_ref().filter(|_| self.step == Step::Preview).ok_or(AttachRefusal::NoPreview)?;
        if !self.confirmed || self.shot_destination.as_ref() != Some(current) {
            return Err(AttachRefusal::DestinationChanged);
        }
        let proof = proof_attachment(shot, current, attached)?;
        self.shot = None;
        self.attached = Some((proof.destination.clone(), proof.file.clone(), proof.provenance.clone()));
        self.step = Step::Attached;
        Ok(proof)
    }

    /// Écarte la capture sans rien joindre.
    pub fn discard_shot(&mut self) {
        if self.step == Step::Preview {
            self.shot = None;
            self.step = self.settled();
        }
    }

    /// La pièce jointe à retirer, et son brouillon.
    pub fn removal(&self) -> Option<(Destination, DraftFile)> {
        self.attached.as_ref().map(|(d, f, _)| (d.clone(), f.clone()))
    }

    /// La pièce a été retirée du brouillon (ou n'y est plus).
    pub fn removed(&mut self) {
        if self.attached.take().is_some() && self.step == Step::Attached {
            self.step = self.settled();
        }
    }

    /// Une étape qui montre la réservation gardée : les gestes « Relire l'état » et « Libérer »
    /// y sont offerts, y compris après un arrêt non constaté.
    fn shows_reservation(&self) -> bool {
        match &self.step {
            Step::Reserved | Step::Ready | Step::Attached => true,
            Step::Stopped(outcome) => outcome.reservation().is_some(),
            _ => false,
        }
    }

    /// « Relire l'état » : la réservation et l'état de la cible relus, depuis une étape qui la
    /// montre. Rien n'est démarré ni arrêté ; une seule demande à la fois.
    pub fn begin_refresh(&mut self) -> Option<(Ticket, Lease)> {
        let lease = self.lease().filter(|_| self.shows_reservation())?;
        Some((self.begin(Work::Refreshing)?, lease))
    }

    pub fn refreshed(&mut self, ticket: Ticket, result: Result<Reservation, DeviceError>) {
        if !self.accept(ticket, Work::Refreshing) {
            return;
        }
        match result {
            Ok(reservation) => {
                self.reservation = Some(reservation);
                self.forget_closed_app();
                // Les gestes suivent l'état relu ; une pièce jointe reste retirable tant que la
                // cible est en marche avec son application.
                self.step = match self.settled() {
                    Step::Ready if self.attached.is_some() => Step::Attached,
                    other => other,
                };
            }
            Err(error) => self.refuse(error),
        }
    }

    /// « Libérer » : demande la confirmation. Rien n'est relu ni commandé à ce stade.
    pub fn begin_release(&mut self) -> bool {
        if self.pending.is_some() || self.reservation.is_none() || !self.shows_reservation() {
            return false;
        }
        self.step = Step::ConfirmRelease;
        true
    }

    /// La libération confirmée : le service vérifie le bail et rend la réservation.
    pub fn confirm_release(&mut self) -> Option<(Ticket, Lease)> {
        if self.step != Step::ConfirmRelease {
            return None;
        }
        let lease = self.lease()?;
        Some((self.begin(Work::Releasing)?, lease))
    }

    pub fn cancel_release(&mut self) {
        if self.step == Step::ConfirmRelease {
            self.step = self.settled();
        }
    }

    pub fn released(&mut self, ticket: Ticket, result: Result<Released, DeviceError>) {
        if !self.accept(ticket, Work::Releasing) {
            return;
        }
        match result {
            Ok(done) => {
                self.drop_reservation();
                self.step = Step::Released(done);
            }
            Err(error) => self.refuse(error),
        }
    }

    /// La cible réservée, relue allumée ou en démarrage, sur une étape qui la montre, hors de toute
    /// demande en cours.
    fn running_target(&self) -> Option<&Reservation> {
        let shown = self.pending.is_none() && matches!(self.step, Step::Reserved | Step::Ready | Step::Attached);
        self.reservation.as_ref().filter(|r| shown && matches!(r.power, Power::Running | Power::Booting))
    }

    /// « Éteindre cet appareil » est-il offert ? Sur la cible réservée, relue allumée ou en
    /// démarrage, d'une plateforme qui le propose (simulateur iOS), hors de toute demande en cours.
    pub fn can_stop(&self) -> bool {
        self.running_target().is_some_and(|r| r.platform.can_shut_down())
    }

    /// La cible allumée ne s'éteint pas depuis Inser (émulateur Android) : la vue dit de l'éteindre
    /// depuis sa propre fenêtre, puis de relire l'état ou de libérer.
    pub fn shuts_down_elsewhere(&self) -> bool {
        self.running_target().is_some_and(|r| !r.platform.can_shut_down())
    }

    /// « Éteindre cet appareil » : demande la confirmation. Rien n'est relu ni commandé à ce stade.
    pub fn begin_stop(&mut self) -> bool {
        if !self.can_stop() {
            return false;
        }
        self.step = Step::ConfirmStop;
        true
    }

    /// L'arrêt confirmé, à appeler dans le gestionnaire du clic avec `shown`, la réservation
    /// montrée dans la question (capturée à l'affichage, pas relue au clic) : l'accord porte son
    /// bail, sa génération, son UDID et son nom. Parcours à relire (session quittée, connexion
    /// perdue), question fermée ou demande en cours, ou réservation du parcours différente de
    /// `shown` (détenteur, plateforme, appareil, nom, bail, génération) : `StaleConsent`, et rien ne
    /// change.
    pub fn confirm_stop(&mut self, shown: &Reservation) -> Result<(Ticket, Lease, StopConsent), DeviceError> {
        let same = |r: &Reservation| r.lease() == shown.lease() && r.generation == shown.generation && r.hold.device_name == shown.hold.device_name;
        if self.stale || self.pending.is_some() || self.step != Step::ConfirmStop || !self.reservation.as_ref().is_some_and(same) {
            return Err(DeviceError::StaleConsent);
        }
        let (lease, consent) = (shown.lease(), StopConsent::confirmed(shown));
        Ok((self.begin(Work::Stopping).ok_or(DeviceError::StaleConsent)?, lease, consent))
    }

    pub fn cancel_stop(&mut self) {
        if self.step == Step::ConfirmStop {
            self.step = self.settled();
        }
    }

    pub fn stopped(&mut self, ticket: Ticket, result: Result<StopOutcome, DeviceError>) {
        if !self.accept(ticket, Work::Stopping) {
            return;
        }
        match result {
            Ok(outcome) => {
                match outcome.reservation() {
                    Some(kept) => {
                        // Gardée : éteinte ou non, l'application ouverte ne l'est plus forcément.
                        if kept.power != Power::Running {
                            self.app = None;
                            self.apps = None;
                        }
                        self.reservation = Some(kept.clone());
                    }
                    None => self.drop_reservation(),
                }
                self.step = Step::Stopped(Box::new(outcome));
            }
            Err(error) => self.refuse(error),
        }
    }

    /// Changement de session ou connexion perdue : la réservation devra être relue.
    pub fn mark_stale(&mut self) {
        self.stale = true;
        // Une réponse attendue ne vaut plus : la relecture la remplace.
        if let Some((_, work)) = self.pending.take() {
            let _ = work;
            self.step = self.settled();
        }
    }

    /// Relire les réservations de la session au retour.
    pub fn begin_resume(&mut self) -> Option<Ticket> {
        if !self.stale {
            return None;
        }
        let ticket = self.begin(Work::Resuming)?;
        self.stale = false;
        Some(ticket)
    }

    pub fn resumed(&mut self, ticket: Ticket, results: Vec<Result<Reservation, (DeviceId, DeviceError)>>) {
        if !self.accept(ticket, Work::Resuming) {
            return;
        }
        let mine = self.reservation.as_ref().map(|r| (r.platform, r.device.clone()));
        let found = results.iter().find(|r| match (r, &mine) {
            (Ok(res), Some((p, d))) => res.platform == *p && res.device == *d,
            (Err((d, _)), Some((_, mine))) => d == mine,
            (Ok(_), None) => true,
            _ => false,
        });
        match found.cloned() {
            Some(Ok(reservation)) => {
                if reservation.hold.app.as_ref() != self.app.as_ref().map(|a| &a.id) {
                    self.app = reservation.hold.app.clone().map(|id| AppInfo { name: id.as_str().into(), id, version: None });
                }
                self.reservation = Some(reservation);
                self.forget_closed_app();
                self.step = if self.shot.is_some() { Step::Preview } else if self.attached.is_some() { Step::Attached } else { self.settled() };
            }
            Some(Err((_, error))) => self.step = Step::Refused(error),
            None if mine.is_some() => self.refuse(DeviceError::Lost),
            None => self.step = Step::Idle,
        }
    }

    /// Fermer un refus : revenir à la cible réservée, ou à la liste. Après une libération, la
    /// liste est périmée : retour au début, rien n'est relu sans nouveau geste.
    pub fn dismiss_refusal(&mut self) {
        match &self.step {
            Step::Released(_) => {
                self.listing = Listing::default();
                self.step = Step::Idle;
            }
            Step::Stopped(outcome) if outcome.reservation().is_none() => {
                self.listing = Listing::default();
                self.step = Step::Idle;
            }
            Step::Stopped(_) => self.step = self.settled(),
            Step::Refused(_) => {
                self.step = if self.reservation.is_some() { self.settled() } else if self.listing.devices.is_empty() { Step::Idle } else { Step::Choose };
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
