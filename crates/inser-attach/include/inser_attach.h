// La liaison d'un téléphone avec un Inser de cette machine. Contrat : mobile/contract/README.md.
//
// OCTETS    Les textes sont en UTF-8 avec leur longueur, sans zéro final. Tout ce qui est rendu se libère
//           par inser_attach_free, une fois. `data` nul et `len` 0 : rien.
// NOMBRES   Un appareil, un appel et un suivi sont des entiers, jamais 0, jamais réutilisés. Inconnu ou
//           fermé, un identifiant rend une erreur.
// FILS      Toutes les fonctions s'appellent de n'importe quel fil. pair, read, write et receipt bloquent :
//           hors du fil de l'interface et hors du groupe coopératif de Swift.
// SECRETS   La graine et le code passent en octets, jamais dans le JSON. Ils ne figurent dans aucune
//           erreur. Rien n'est écrit sur le disque, rien n'est journalisé.
//
// ISSUES    pair, read, write et receipt rendent un JSON dont `outcome` vaut :
//   done        value : la réponse de l'hôte, contrôlée. unserved, s'il est là : pourquoi l'hôte ne sert
//               rien pour l'instant ("not_ready", "unsupported"), ce n'est pas une perte de droits.
//   refused     reason.code : un refus certain. Rien n'a été fait.
//   not_sent    why : aucun octet de la demande n'est parti.
//   maybe_sent  why : elle est partie, ou a pu partir. Seul un reçu dira ce qu'elle est devenue.
//   invalid     what : la demande n'a pas de sens ("request", "code", "device", "call"). Rien n'est parti.
// why       unreachable, not_local, other_key, incompatible, too_large, cancelled, deadline, lost,
//           unreadable, unknown.
//
// Au retour, la ligne est fermée. Une demande partie peut encore être en route vers l'hôte : lire son reçu
// l'arrête, car une clé que l'hôte a dite inconnue n'agit plus jamais.

#ifndef INSER_ATTACH_H
#define INSER_ATTACH_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t *data;
    size_t len;
} inser_bytes;

// La version de cette interface : 1. À comparer avant tout autre appel.
uint32_t inser_attach_version(void);
void inser_attach_free(inser_bytes bytes);

// --- Identité -------------------------------------------------------------------------------------

// Une graine neuve de 32 octets, à ranger au trousseau une seule fois. Vide : pas d'aléa.
inser_bytes inser_attach_new_identity(void);
// Ouvre l'appareil de cette graine. 0 : elle ne convient pas. La copie interne est effacée.
uint64_t inser_attach_open(const uint8_t *seed, size_t len);
bool inser_attach_close(uint64_t device);
// L'identifiant public, « d-… ».
inser_bytes inser_attach_device_id(uint64_t device);

// --- Code d'association, sans réseau -----------------------------------------------------------------

// {"code":{endpoint{host,port}, host{id,label}, account, profile, ownerGeneration, invitation,
//  projects[{id,label}], operations[], durationMs, issuedAtMs, expiresAtMs}}
// ou {"error":"not_a_code" | "other_version" | "for_a_computer"}. Jamais le secret.
inser_bytes inser_attach_read_code(const uint8_t *code, size_t len);
// Le code sans espaces, secret compris, à garder au trousseau jusqu'à l'issue. Vide : pas un code.
inser_bytes inser_attach_seal_code(const uint8_t *code, size_t len);

// --- Appels -----------------------------------------------------------------------------------------

// Un identifiant sert à un seul échange, qui le ferme. L'annulation vient d'un autre fil, et peut arriver
// avant : l'échange rend alors not_sent. inser_attach_call_drop ne sert qu'à un appel jamais utilisé.
uint64_t inser_attach_call_new(void);
bool inser_attach_call_cancel(uint64_t call);
bool inser_attach_call_drop(uint64_t call);

// `deadline_ms` borne tout l'échange : connexion, preuve de clé, envoi et réponse.

// `receipt` faux : réclame l'accès. Vrai : relit le reçu d'une réclamation perdue, sans rien créer.
// done.value est le reçu, déjà comparé au code.
inser_bytes inser_attach_pair(uint64_t device, uint64_t call, const uint8_t *code, size_t len, bool receipt,
                              uint32_t deadline_ms);

// {"endpoint":{…},"target":{"hostId","ownerGeneration","grantVersion"},"command":{"method","params"},
//  "paired":{…}}
// method : hello, sessions, snapshot{session}, events{session,after,limit}, request{request}.
// hello seul accepte une cible à zéro. `paired`, facultatif, est le reçu de l'association : des droits plus
// larges que lui rendent refused not_paired. done.value : {"kind","value"}.
inser_bytes inser_attach_read(uint64_t device, uint64_t call, const uint8_t *ask, size_t len, uint32_t deadline_ms);

typedef struct {
    // À garder sur le disque AVANT l'envoi : key, target, commandSha256 et de quoi reconnaître le reçu.
    // Aucun texte de message.
    inser_bytes proof;
    // La demande, texte compris. À passer à write, à ne pas garder.
    inser_bytes ask;
} inser_prepared;

// {"target":{…},"account","profile","projectId","turn","command":{"method","params"}}
// method : decide{session,request,revision,decision,key} avec `turn`, le tour de la demande lue ;
//          send{session,turn,text,key} sans `turn`.
// Une clé neuve à chaque nouvel essai. Deux textes vides : la demande n'a pas de sens.
inser_prepared inser_attach_prepare(const uint8_t *ask, size_t len);

// `to` : {"endpoint":{…}}. done.value : {"kind":"receipt","value":…}, conforme à la preuve en tout point.
inser_bytes inser_attach_write(uint64_t device, uint64_t call, const uint8_t *to, size_t to_len,
                               const uint8_t *proof, size_t proof_len, const uint8_t *ask, size_t ask_len,
                               uint32_t deadline_ms);

// `to` : {"endpoint":{…},"target":{…}}, avec l'autorisation d'aujourd'hui. refused receipt_unknown : rien n'a
// été pris, et cette clé n'agira plus. maybe_sent : rien ne peut encore être affirmé.
inser_bytes inser_attach_receipt(uint64_t device, uint64_t call, const uint8_t *to, size_t to_len,
                                 const uint8_t *proof, size_t proof_len, uint32_t deadline_ms);

// --- Suivi ------------------------------------------------------------------------------------------

// {"signal":"changed"} : relire. {"signal":"closed","code":…} ou {"signal":"gone","code":<why>} : c'est le
// dernier. Un seul à la fois, sur un fil d'ici ; les octets ne valent que pendant l'appel.
typedef void (*inser_signal)(uint64_t context, const uint8_t *json, size_t len);

// {"endpoint":{…},"hostId":"h-…","name":"iPhone Duo"}. 0 : refusé. Le suivi se retire lui-même après son
// dernier signe. `name`, facultatif : le nom que l'hôte affiche. 1 à 40 scalaires Unicode, sans espace au
// bord, ni caractère de contrôle, ni marque de sens d'écriture ; sinon l'hôte l'ignore, et le suivi marche.
uint64_t inser_attach_watch(uint64_t device, const uint8_t *to, size_t len, inser_signal signal, uint64_t context);
// Au retour, plus aucun signe. Peut s'appeler depuis `signal`, sans se bloquer.
bool inser_attach_watch_stop(uint64_t watch);

#ifdef __cplusplus
}
#endif

#endif
