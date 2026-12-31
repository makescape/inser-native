//! Qui a lancé ce programme.
//!
//! macOS accorde le micro à ce programme, pas à Inser : une fois l'accord donné, n'importe quel
//! programme de la session pourrait le lancer à son tour et écouter, sans nouvelle demande. Une
//! version distribuée porte la signature d'une équipe : elle n'écoute que si celui qui l'a lancée est
//! Inser, signé par la même équipe.
//!
//! Une compilation locale n'a pas d'équipe. Sa signature `ad hoc` se refait par n'importe qui et ne
//! prouve rien : il n'y a rien à comparer, donc aucun contrôle.
//!
//! Le parent est désigné par son numéro de processus, lu à l'instant du contrôle. S'il est parti, son
//! remplaçant est `launchd`, qui n'est pas Inser.
use std::ffi::{CString, c_char, c_void};
use std::ptr::null;
use std::sync::OnceLock;

type Status = i32;
type Ref = *const c_void;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributePid: Ref;
    static kSecCodeInfoTeamIdentifier: Ref;
    fn SecCodeCopySelf(flags: u32, found: *mut Ref) -> Status;
    fn SecCodeCopyGuestWithAttributes(host: Ref, attributes: Ref, flags: u32, found: *mut Ref) -> Status;
    fn SecCodeCopySigningInformation(code: Ref, flags: u32, found: *mut Ref) -> Status;
    fn SecRequirementCreateWithString(text: Ref, flags: u32, found: *mut Ref) -> Status;
    fn SecCodeCheckValidity(code: Ref, flags: u32, requirement: Ref) -> Status;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(text: Ref, buffer: *mut c_char, bytes: isize, encoding: u32) -> u8;
    fn CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, on_keys: *const c_void, on_values: *const c_void) -> Ref;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFRelease(object: Ref);
}

const UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt32Type`.
const INT: isize = 3;
/// `kSecCSSigningInformation`.
const SIGNING: u32 = 2;

/// L'identifiant d'Inser, celui de `packaging/Packager.toml`.
const INSER: &str = "dev.inser.app";

/// Un objet de CoreFoundation qui est à nous.
struct Owned(Ref);

impl Owned {
    fn new(object: Ref) -> Option<Self> { (!object.is_null()).then(|| Self(object)) }

    /// Ce qu'une fonction de Security rend par son dernier argument.
    fn given(ask: impl FnOnce(*mut Ref) -> Status) -> Option<Self> {
        let mut found = null();
        let status = ask(&mut found);
        Self::new(found).filter(|_| status == 0)
    }

    fn text(text: &str) -> Option<Self> {
        let text = CString::new(text).ok()?;
        // SAFETY: une chaîne C terminée, copiée par CoreFoundation.
        Self::new(unsafe { CFStringCreateWithCString(null(), text.as_ptr(), UTF8) })
    }
}

impl Drop for Owned {
    // SAFETY: l'objet est à nous et ne sert plus.
    fn drop(&mut self) { unsafe { CFRelease(self.0) } }
}

/// Le programme en marche sous ce numéro.
fn running(pid: i32) -> Option<Owned> {
    // SAFETY: les clés et valeurs vivent jusqu'à la fin ; le dictionnaire garde les siennes.
    unsafe {
        let number = Owned::new(CFNumberCreate(null(), INT, (&raw const pid).cast()))?;
        let (keys, values) = ([kSecGuestAttributePid], [number.0]);
        let wanted = Owned::new(CFDictionaryCreate(null(), keys.as_ptr(), values.as_ptr(), 1, &raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks))?;
        Owned::given(|found| SecCodeCopyGuestWithAttributes(null(), wanted.0, 0, found))
    }
}

/// L'équipe qui a signé un programme. `Some(None)` : aucune. `None` : la signature ne se lit pas.
fn team(code: &Owned) -> Option<Option<String>> {
    // SAFETY: la valeur appartient au dictionnaire, qui vit jusqu'à la fin ; le tampon a sa taille.
    unsafe {
        let facts = Owned::given(|found| SecCodeCopySigningInformation(code.0, SIGNING, found))?;
        let team = CFDictionaryGetValue(facts.0, kSecCodeInfoTeamIdentifier);
        if team.is_null() { return Some(None) }
        let mut text = [0u8; 64];
        if CFStringGetCString(team, text.as_mut_ptr().cast(), text.len() as isize, UTF8) == 0 { return None }
        let text = std::ffi::CStr::from_bytes_until_nul(&text).ok()?.to_str().ok()?;
        // Elle entre dans une exigence écrite.
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| Some(text.to_owned()))
    }
}

/// Le programme en marche sous ce numéro est intact et remplit cette exigence.
fn satisfies(pid: i32, requirement: &str) -> bool {
    let check = || {
        let (code, text) = (running(pid)?, Owned::text(requirement)?);
        // SAFETY: les trois objets vivent jusqu'à la fin.
        unsafe {
            let requirement = Owned::given(|found| SecRequirementCreateWithString(text.0, 0, found))?;
            Some(SecCodeCheckValidity(code.0, 0, requirement.0) == 0)
        }
    };
    check().unwrap_or(false)
}

/// Inser, signé pour la distribution par cette équipe.
fn inser_of(team: &str) -> String {
    format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\" and identifier \"{INSER}\"")
}

/// Celui qui a lancé ce programme peut-il écouter ? Vérifié une fois : un programme ne change pas de
/// parent, sauf quand le sien meurt, et celui-ci s'arrête alors aussi.
pub fn may_listen() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        // SAFETY: rend une référence à nous, ou rien.
        let me = Owned::given(|found| unsafe { SecCodeCopySelf(0, found) });
        match me.as_ref().and_then(team) {
            // Sa propre signature ne se lit pas : dans le doute, le micro reste fermé.
            None => false,
            Some(None) => true,
            // SAFETY: sans condition.
            Some(Some(team)) => satisfies(unsafe { libc::getppid() }, &inser_of(&team)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un programme d'Apple tient le rôle du parent : ni trousseau, ni micro, ni fenêtre.
    #[test]
    fn dev_ins_309_un_programme_se_reconnait_a_sa_signature() {
        let mut parent = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = parent.id() as i32;
        let (right, wrong) = ("anchor apple and identifier \"com.apple.sleep\"", "anchor apple and identifier \"com.apple.cat\"");
        let seen = [right, wrong, &inser_of("ABCDE12345"), "ceci n'est pas une exigence"].map(|r| satisfies(pid, r));
        let team = running(pid).as_ref().and_then(team);
        parent.kill().unwrap();
        parent.wait().unwrap();
        assert_eq!(seen, [true, false, false, false]);
        assert_eq!(team, Some(None), "un programme de macOS n'a pas d'équipe");
        assert!(!satisfies(pid, right), "parti : plus personne à reconnaître");
    }

    /// Celui des essais et de `make dev` : signature locale, aucun contrôle.
    #[test]
    fn dev_ins_309_une_compilation_locale_ecoute_sans_controle() {
        assert!(may_listen());
    }

    /// Un vrai programme signé par une équipe, déjà ouvert : `SIGNED_PID` et `SIGNED_TEAM`, `SIGNED_ID`
    /// son identifiant. La seule preuve, hors d'une version distribuée, que l'équipe se lit et se compare.
    #[test]
    #[ignore = "demande un programme signé Developer ID en marche"]
    fn dev_ins_309_une_equipe_se_lit_et_se_compare() {
        let given = |name| std::env::var(name).unwrap();
        let (pid, wanted, id) = (given("SIGNED_PID").parse().unwrap(), given("SIGNED_TEAM"), given("SIGNED_ID"));
        assert_eq!(team(&running(pid).unwrap()), Some(Some(wanted.clone())));
        let of = |team: &str, id: &str| satisfies(pid, &inser_of(team).replace(INSER, id));
        assert_eq!([of(&wanted, &id), of("ABCDE12345", &id), of(&wanted, INSER)], [true, false, false]);
    }
}
