//! US24 · T118 : les pièces d'une preuve web (FR-024), sur le contrat de pièces du brouillon
//! (`DraftFile`, limites de [`super::limit_error`]) déjà suivi par la capture de fenêtre (US25).
//!
//! Une preuve validée donne au plus trois pièces versionnées, chacune retirable seule avant
//! l'envoi : la fiche (`web-proof-<n>.md`), l'image finale (`web-proof-<n>.png`) et, si la
//! destination l'admet, la prise animée finalisée (`web-proof-<n>-clip-<s>s.png`, APNG). La fiche
//! ne cite aucun fichier : retirer une image ou un clip n'en laisse aucune trace dans l'envoi.
//!
//! La fiche est en anglais, stable quelle que soit la langue de l'interface (comme le bloc d'un
//! extrait US07) ; elle passe par le masquage des extraits ([`crate::compose::excerpts::mask`])
//! après l'expurgation du cœur. Elle ne contient jamais d'en-tête, de cookie, de corps de requête,
//! de saisie au clavier ni d'erreur non choisie.

use std::sync::Arc;

use inser_core::backend::preview::proof::{redact_url, render_still, ClipEnd, ClipRecorder, DriftCause, ImageRefusal, PickedElement, PixelRect};
use inser_core::backend::preview::{Diagnostic, Viewport};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{draft_file, limit_error};
use crate::compose::drafts::DraftFile;
use crate::compose::excerpts::mask;
pub use crate::compose::excerpts::Instruction;

/// Format de la fiche.
pub const PROOF_SCHEMA: &str = "inser.web-proof/1";
const PREFIX: &str = "web-proof-";

/// Ce que la destination admet en plus d'une image fixe et d'un texte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaSupport {
    /// Une prise animée (APNG). Faux par défaut : seule l'image vérifiée et la fiche partent.
    pub clip: bool,
}

/// Durée et images d'une prise retenue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipInfo {
    pub duration_ms: i64,
    pub frames: u32,
}

/// Les faits d'une preuve, déjà filtrés par le cœur.
#[derive(Clone, Debug, PartialEq)]
pub struct ProofSheet {
    pub origin: String,
    /// Adresse de la page, expurgée à l'écriture de la fiche.
    pub url: String,
    pub viewport: Viewport,
    /// Taille de l'image prise (pixels).
    pub capture: (u32, u32),
    /// Taille de l'image envoyée (après projection).
    pub image: (u32, u32),
    /// La partie envoyée de l'image prise, si elle est projetée.
    pub crop: Option<PixelRect>,
    pub taken_at_ms: i64,
    pub element: Option<PickedElement>,
    /// Pourquoi il n'y a pas de cible, quand ce n'est pas un choix.
    pub target_note: Option<String>,
    /// Zones annotées, en pixels de l'image envoyée.
    pub zones: Vec<PixelRect>,
    pub masks: usize,
    /// Les seules erreurs choisies.
    pub diagnostics: Vec<Diagnostic>,
    pub instruction: Instruction,
}

fn instant(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(|| ms.to_string(), |d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn rect(r: &PixelRect) -> String {
    format!("x={} y={} {}x{}", r.x, r.y, r.width, r.height)
}

/// Le texte exact de la fiche `version` et le nombre de valeurs retirées.
pub fn sheet_text(sheet: &ProofSheet, version: u64) -> (String, usize) {
    let (url, mut masked) = redact_url(&sheet.url);
    let v = sheet.viewport;
    let mut out = vec![
        format!("# Web proof {version}"),
        String::new(),
        format!("- Format: {PROOF_SCHEMA}"),
        format!("- Origin: {}", sheet.origin),
        format!("- Page: {url}"),
        format!("- Viewport: {}x{} CSS px at {}%", v.width, v.height, v.scale_percent),
        format!("- Captured at: {}", instant(sheet.taken_at_ms)),
        format!("- Capture: {}x{} px", sheet.capture.0, sheet.capture.1),
    ];
    out.push(match &sheet.crop {
        Some(c) => format!("- Sent area: {} px of the capture", rect(c)),
        None => "- Sent area: whole capture".into(),
    });
    out.push(match (&sheet.element, &sheet.target_note) {
        (Some(e), _) => {
            masked += e.masked;
            format!("- Element: {}, x={} y={} {}x{} CSS px", e.label(), e.rect.x, e.rect.y, e.rect.width, e.rect.height)
        }
        (None, Some(note)) => format!("- Element: none ({note})"),
        (None, None) => "- Element: none (capture only)".into(),
    });
    out.push(if sheet.zones.is_empty() {
        "- Annotated zones: none".into()
    } else {
        format!("- Annotated zones (px of the sent image): {}", sheet.zones.iter().map(rect).collect::<Vec<_>>().join("; "))
    });
    out.push(format!("- Masked areas: {}", sheet.masks));
    if sheet.diagnostics.is_empty() {
        out.push("- Errors: none selected".into());
    } else {
        out.push(format!("- Errors ({} selected, as observed in the preview):", sheet.diagnostics.len()));
        for d in &sheet.diagnostics {
            masked += d.masked;
            out.push(format!("  - {} {}", instant(d.at_ms), d.line()));
        }
    }
    out.push("- Not included: request headers, cookies, request bodies, keyboard input, unselected errors.".into());
    let (mut text, more) = mask(&(out.join("\n") + "\n"));
    if !sheet.instruction.text().is_empty() {
        // Bloc littéral Markdown : même des accents graves, titres ou balises restent du texte.
        text.push_str("\n## Requested change\n\n");
        for line in sheet.instruction.text().lines() {
            text.push_str("    ");
            text.push_str(line);
            text.push('\n');
        }
        masked += sheet.instruction.masked();
    }
    (text, masked + more)
}

/// Le genre d'une pièce de preuve dans le brouillon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceKind {
    Sheet,
    Image,
    Clip,
}

/// Une pièce de preuve reconnue à son nom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofPiece {
    pub version: u64,
    pub kind: PieceKind,
}

/// Reconnaît `web-proof-<n>.md`, `web-proof-<n>.png` et `web-proof-<n>-clip-<s>s.png`.
pub fn proof_piece(name: &str) -> Option<ProofPiece> {
    let rest = name.strip_prefix(PREFIX)?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let version = rest.get(..digits)?.parse().ok().filter(|v| *v > 0)?;
    let kind = match &rest[digits..] {
        ".md" => PieceKind::Sheet,
        ".png" => PieceKind::Image,
        tail => {
            let secs = tail.strip_prefix("-clip-")?.strip_suffix("s.png")?;
            (!secs.is_empty() && secs.chars().all(|c| c.is_ascii_digit())).then_some(PieceKind::Clip)?
        }
    };
    Some(ProofPiece { version, kind })
}

/// La version suivante pour un brouillon dont les pièces portent `names` (après relance aussi).
pub fn next_proof_version<'a>(names: impl IntoIterator<Item = &'a str>) -> u64 {
    names.into_iter().filter_map(proof_piece).map(|p| p.version).max().unwrap_or(0) + 1
}

pub fn sheet_name(version: u64) -> String {
    format!("{PREFIX}{version}.md")
}

pub fn image_name(version: u64) -> String {
    format!("{PREFIX}{version}.png")
}

pub fn clip_name(version: u64, duration_ms: i64) -> String {
    format!("{PREFIX}{version}-clip-{}s.png", (duration_ms.max(0) + 999) / 1000)
}

/// Pourquoi une preuve n'est pas ajoutée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofRefusal {
    NotReady,
    NoCapture,
    NothingChosen,
    InstructionWithoutSheet,
    /// Fil, profil, machine ou brouillon différents de la destination confirmée.
    DestinationChanged,
    /// La page a changé depuis la sélection : refaire la sélection ou garder la capture seule.
    Drifted(DriftCause),
    ClipIncomplete(ClipEnd),
    /// La destination n'admet pas de prise animée : choisir une image et la fiche.
    ClipRefused,
    Image(ImageRefusal),
    /// Limites du message (nombre, poids).
    Limit(String),
    /// Le harness n'accepte que du texte.
    TextOnly,
}

impl ProofRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::NotReady => tr("Finish the selection or the recording first.", "Termine d’abord la sélection ou l’enregistrement.").into(),
            Self::NoCapture => tr("There is no capture for this proof. Select again.", "Cette preuve n’a pas de capture. Refais la sélection.").into(),
            Self::NothingChosen => tr("Choose at least one piece to add.", "Choisis au moins une pièce à ajouter.").into(),
            Self::InstructionWithoutSheet => tr(
                "Select Sheet to include the instruction, or clear the instruction.",
                "Coche Fiche pour joindre la consigne ou efface la consigne.",
            ).into(),
            Self::DestinationChanged => {
                tr("The thread or its draft changed. Confirm where to add this proof.", "Le fil ou son brouillon a changé. Confirme où ajouter cette preuve.").into()
            }
            Self::Drifted(cause) => tr_format!(
                "{} Select the element again or keep only the capture.",
                "{} Refais la sélection ou garde uniquement la capture.",
                cause.text()
            ),
            Self::ClipIncomplete(end) => tr_format!("{} It is never added automatically.", "{} Elle n’est jamais ajoutée d’office.", end.text()),
            Self::ClipRefused => tr(
                "This agent doesn’t accept recordings. Add the checked image and the sheet instead.",
                "Cet agent n’accepte pas les enregistrements. Ajoute plutôt l’image vérifiée et la fiche.",
            )
            .into(),
            Self::Image(r) => r.text().into(),
            Self::Limit(message) => message.clone(),
            Self::TextOnly => tr("Bash only accepts text.", "Bash accepte uniquement du texte.").into(),
        }
    }
}

/// Le travail de préparation des pièces, à exécuter hors du fil de l'interface.
#[derive(Clone, Debug)]
pub struct ProofJob {
    pub sheet: Option<ProofSheet>,
    pub image: Option<Arc<[u8]>>,
    pub clip: Option<ClipRecorder>,
    pub clip_info: Option<ClipInfo>,
    /// Masques posés à la main : sur l'image et sur chaque image de la prise.
    pub masks: Vec<PixelRect>,
    /// US79 (U79-A02) : champs relevés de l'image fixe, masqués d'office sur elle seule ; chaque
    /// image de la prise porte les siens ([`ClipRecorder::render`]).
    pub fields: Vec<PixelRect>,
    pub zones: Vec<PixelRect>,
    pub crop: Option<PixelRect>,
}

impl ProofJob {
    /// Encode les pièces de la version `version` : masques dans les pixels, zones, projection.
    pub fn run(&self, version: u64) -> Result<Vec<DraftFile>, ProofRefusal> {
        let mut files = Vec::new();
        if let Some(sheet) = &self.sheet {
            files.push(draft_file(&sheet_name(version), sheet_text(sheet, version).0.as_bytes()));
        }
        if let Some(png) = &self.image {
            let masks: Vec<PixelRect> = self.masks.iter().chain(&self.fields).copied().collect();
            let (png, _, _) = render_still(png, &masks, &self.zones, self.crop).map_err(ProofRefusal::Image)?;
            files.push(draft_file(&image_name(version), &png));
        }
        if let Some(clip) = &self.clip {
            if !clip.complete() {
                return Err(ProofRefusal::ClipIncomplete(clip.end().unwrap_or(ClipEnd::Closed)));
            }
            let rendered = clip.render_for_draft(&self.masks, &self.zones, self.crop).map_err(ProofRefusal::Image)?;
            files.push(draft_file(&clip_name(version, rendered.duration_ms), &rendered.png));
        }
        if files.is_empty() {
            return Err(ProofRefusal::NothingChosen);
        }
        Ok(files)
    }
}

/// Les octets d'une pièce lue en URL data (`data:…;base64,…`) ; `None` si ce n'en est pas une.
pub fn data_url_bytes(content: &str) -> Option<Vec<u8>> {
    let (head, b64) = content.split_once(',')?;
    if !head.starts_with("data:") || !head.ends_with(";base64") {
        return None;
    }
    let mut out = Vec::with_capacity(b64.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in b64.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Les limites du message relues au moment de l'ajout (`attached` : tailles déjà jointes).
pub fn check_limits(attached: &[u64], files: &[DraftFile]) -> Result<(), ProofRefusal> {
    let incoming: Vec<u64> = files.iter().map(|f| f.size).collect();
    limit_error(attached, &incoming).map_or(Ok(()), |m| Err(ProofRefusal::Limit(m)))
}

#[cfg(test)]
mod tests;
