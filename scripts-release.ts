#!/usr/bin/env bun
// Publie l'app inser (macOS) sur Cloudflare R2, en deux canaux :
// `inser-catalog-latest.json` (Dernière) et `inser-catalog.json` (Stable).
// Calqué sur le `scripts-release.ts` du dépôt historique du harness (ex-termorcharness).
//
//   bun scripts-release.ts bump X.Y.Z
//   bun scripts-release.ts bump dev [--dry-run]
//   bun scripts-release.ts build [--rebuild] [--notarize]
//   bun scripts-release.ts publish vX.Y.Z [--rebuild] [--dry-run] [--legacy]
//   bun scripts-release.ts promote vX.Y.Z [--dry-run] [--legacy]
//   bun scripts-release.ts verify [vX.Y.Z] [--local <dossier>] [--legacy]
//   bun scripts-release.ts notarize-reconcile vX.Y.Z [--dmg] <identifiant|none>
//
// `bump` écrit la version dans `Cargo.toml` (`[workspace.package]`), `packaging/Packager.toml` et
// `Cargo.lock`. `build` compile HEAD (jamais l'arbre de travail : un worktree détaché
// `target-release/tree`, cible cargo `target-release/cargo`) avec `INSER_BUILD=<version>+<7 car. du
// commit>`, fait `inser.app` avec cargo-packager, y ajoute les avis de tiers (`NOTICES`), y pose
// `CFBundleVersion` = `X.Y.Z` et y vérifie l'icône Retina du commit (`BUNDLE_ICON`, copiée telle quelle), la signe ad
// hoc, l'archive sans attributs étendus (`inser-<cible>.tar.gz`, `inser.app/` à la racine) et la
// vérifie extraite. `build --notarize` la signe Developer ID (runtime renforcé, horodatage), l'envoie
// à la notarisation d'Apple, exige `Accepted`, agrafe le ticket et vérifie la copie extraite
// (codesign, spctl, stapler, syspolicy_check). `publish` exige une telle archive (il la refait, donc
// l'envoie à Apple, si celle du cache est ad hoc), pose et pousse le tag annoté `vX.Y.Z` sur
// inser-native, téléverse l'archive et le .dmg sur R2, publie leur page GitHub puis ajoute
// son entrée au canal Dernière, et seulement à lui. `promote` copie l'entrée d'une version de
// Dernière vers Stable, sans recompiler. Seul `--legacy` ajoute la passerelle dans l’ancien dépôt.
// L'image signée est soumise séparément, son reçu et son marqueur sont dans `dmg/`.
// La page décrit le .dmg, les catalogues ne décrivent que le tar.gz.
//
// Signature de distribution : `INSER_SIGN_IDENTITY` (« Developer ID Application: Nom (ÉQUIPE) », telle
// que `security find-identity -v -p codesigning` l'affiche) et `INSER_NOTARY_PROFILE` (profil de
// trousseau créé par `xcrun notarytool store-credentials`). Aucun mot de passe ne passe par ce script.
// Rien n'est envoyé à Apple sans `build --notarize` ou `publish` réel ; `--dry-run` n'envoie jamais rien
// et n'interroge pas Apple (ni `stapler validate`, ni `spctl`, ni `syspolicy_check`).
//
// Une build ad hoc vit dans `target-release/packager-adhoc/` et `target-release/adhoc/vX.Y.Z/`, une
// build Developer ID dans `target-release/packager/vX.Y.Z/` et `target-release/dist/vX.Y.Z/` : l'une ne
// touche jamais l'app signée, la notarisation en cours ni l'archive notarisée de l'autre, ni d'une
// autre version. Une soumission faite avec l'ancien `target-release/packager/inser.app` se reprend
// depuis lui (CDHash du reçu), sans l'effacer. Seuls `Invalid` et `Rejected` laissent partir une
// nouvelle soumission ; un état inconnu arrête tout, reçu gardé. Un envoi sans identifiant noté
// (`notarization-submitting.json`, posé avant `notarytool submit`) n'est jamais refait, même avec
// `--rebuild`, avant `notarize-reconcile` d'après `notarytool history`. Une archive du cache n'est pas
// reprise tant qu'une autre soumission de la même build attend (`--rebuild` interrompu). Une archive n'en
// remplace une autre qu'une fois vérifiée, et `publish` envoie une copie privée des octets vérifiés.
// Une seule build à la fois par `target-release` (inscription dans `target-release/build-locks/`,
// celle d'un processus mort est reprise) ; seul le reçu de la soumission archivée passe `Archived`.
// Le worktree `target-release/tree` n'est jamais nettoyé de force : un changement trouvé arrête tout.
// `verify` relit les catalogues publiés (ou ceux d'un dossier), vérifie leur signature, puis la
// taille et le SHA-256 de chaque archive téléchargée.
//
// Un catalogue est `{"catalog": "<JSON en chaîne>", "signature": "<hex Ed25519 des octets de la
// chaîne>"}` ; la chaîne est `{"schema": 1, "product": "inser", "releases": [{version, build, target,
// size, sha256, url, notes, publishedAt}]}`. Chaque catalogue garde les 8 versions les plus récentes et
// reste sous 64 Kio ; la signature de l'existant est vérifiée avant de le réécrire, celle du nouveau
// avant de l'envoyer.
//
// Clé : `INSER_RELEASE_KEY`, sinon `~/.config/codeharness/release-signing-key.pem` (Ed25519, PKCS8
// PEM), la même que celle du harness. Elle n'est que lue, pour signer : jamais copiée ni affichée.
// `verify` n'a besoin que de la clé publique (`INSER_RELEASE_PUBLIC_KEY`, sinon
// `release-signing-public.pem` à côté). `--dry-run` compile, vérifie et signe, écrit le catalogue à
// côté de l'archive décrite (`target-release/dist/<tag>/`, ou `adhoc/<tag>/`), ne touche ni GitHub
// ni R2 ni les tags. `INSER_LEGACY_RELEASES_GIT` remplace
// l'adresse git du dépôt des versions, `INSER_RELEASE_DIR` le dossier `target-release` (tests seulement).
import { createHash, createPrivateKey, createPublicKey, randomUUID, sign, verify, type KeyObject } from 'node:crypto'
import {
  closeSync,
  constants,
  copyFileSync,
  existsSync,
  fsyncSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  symlinkSync,
  readSync,
  realpathSync,
  renameSync,
  rmdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'

export const REPOSITORY = 'makescape/inser-native'
type Destination = { repository: string; legacy: boolean }
const NATIVE: Destination = { repository: REPOSITORY, legacy: false }
const LEGACY: Destination = { repository: 'makescape/inser-releases', legacy: true }

export function destinations(legacy: boolean): Destination[] {
  return legacy ? [NATIVE, LEGACY] : [NATIVE]
}

const BUCKET = 'inser-releases'
export const RELEASES = 'https://inser-releases.pulseview.app/'
function prefix(dest: Destination) {
  return dest.legacy ? `https://github.com/${LEGACY.repository}/releases/download/` : RELEASES
}

/** Les en-têtes d'une lecture de l'origine : contenu brut, version d'API figée. Aucun jeton. */
export const ORIGIN_HEADERS: Record<string, string> = {
  Accept: 'application/vnd.github.raw+json',
  'X-GitHub-Api-Version': '2022-11-28',
  'Cache-Control': 'no-cache',
}
export const CHANNELS = {
  stable: 'inser-catalog.json',
  latest: 'inser-catalog-latest.json',
} as const
export type Channel = keyof typeof CHANNELS
export const SCHEMA = 1
export const PRODUCT = 'inser'
/** Limites : un fichier de catalogue, une archive. */
export const CATALOG_LIMIT = 64 * 1024
export const ARCHIVE_LIMIT = 512 * 1024 * 1024
export const KEPT_VERSIONS = 8
export const NOTES_KEPT = 20
export const NOTE_BYTES = 200
const STABLE = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/
const KEY_DIR = join(homedir(), '.config', 'codeharness')
const DEFAULT_KEY = join(KEY_DIR, 'release-signing-key.pem')
const DEFAULT_PUBLIC_KEY = join(KEY_DIR, 'release-signing-public.pem')
const DISPLAY_NAME = 'Inser'
const DISPLAY_APP = `${DISPLAY_NAME}.app`
// La racine de l'archive de mise à jour est imposée par les versions déjà distribuées.
const APP = 'inser.app'
const EXECUTABLE = 'inser'
/**
 * Le programme d'écoute de la dictée, à côté d'inser dans l'app. Il a son propre identifiant : macOS
 * lui accorde le micro à lui seul, jamais à inser ni aux commandes de ses agents.
 */
export const VOICE = { file: 'inser-voice', id: 'dev.inser.app.voice', entitlements: 'packaging/inser-voice.entitlements' } as const
/**
 * Le programme de lecture à voix haute. Il ouvre une bibliothèque téléchargée, vérifiée par son
 * empreinte mais signée par personne : il lui faut une autorisation que ni inser, ni le programme
 * qui a le micro ne doivent recevoir.
 */
export const SPEECH = { file: 'inser-speech', id: 'dev.inser.app.speech', entitlements: 'packaging/inser-speech.entitlements' } as const
const HELPERS = [VOICE, SPEECH]
/** Leur compilation, la même pour la distribution et l'aperçu local. */
export const VOICE_BUILD = ['--release', '--locked', '-p', 'inser-voice', '--features', 'engine,speech', '--bin', VOICE.file, '--bin', SPEECH.file]

export type Entry = {
  version: string
  build: string
  target: string
  size: number
  sha256: string
  url: string
  /** Sujets des commits depuis le tag précédent, du plus récent au plus ancien. */
  notes?: string[]
  /** RFC 3339. */
  publishedAt?: string
}

export function numeric(version: string): [number, number, number] | null {
  const match = STABLE.exec(version)
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null
}

/** Du plus récent au plus ancien comme comparateur sur (b, a). */
export function compare(a: string, b: string): number {
  const [x, y] = [numeric(a), numeric(b)]
  if (!x || !y) throw new Error(`version x.y.z attendue : ${a}, ${b}`)
  return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]
}

/** Le plus long préfixe de `text` tenant en `bytes` octets UTF-8, sans couper un caractère. */
export function cutUtf8(text: string, bytes: number): string {
  let used = 0
  let out = ''
  for (const char of text) {
    const size = Buffer.byteLength(char)
    if (used + size > bytes) break
    used += size
    out += char
  }
  return out
}

/** Notes depuis les sujets de commits, du plus récent : 20 au plus, 200 octets chacune au plus. */
export function notesOf(subjects: string[]): string[] {
  return subjects
    .map(subject => subject.trim())
    .filter(subject => subject !== '')
    .slice(0, NOTES_KEPT)
    .map(subject => cutUtf8(subject, NOTE_BYTES))
}

export function rawPublicHex(key: KeyObject): string {
  return Buffer.from(key.export({ format: 'der', type: 'spki' }) as Buffer)
    .subarray(-32)
    .toString('hex')
}

export function archiveName(target: string): string {
  return `inser-${target}.tar.gz`
}

/** Ce que l'app garde d'une entrée : une entrée qu'elle écarterait est refusée ici. */
export function checkEntry(entry: Entry, dest = NATIVE): void {
  const say = (why: string) => new Error(`entrée ${entry.version} ${entry.target} : ${why}`)
  if (!numeric(entry.version)) throw say('version x.y.z attendue')
  const [number, revision] = entry.build.split('+')
  if (number !== entry.version || !/^[0-9a-f]{7}$/.test(revision ?? '')) {
    throw say(`build ${entry.build} : <version>+<7 caractères hexadécimaux> attendu`)
  }
  if (typeof entry.target !== 'string' || !/^[a-zA-Z0-9_-]+$/.test(entry.target)) throw say('cible invalide')
  if (!(Number.isInteger(entry.size) && entry.size > 0 && entry.size <= ARCHIVE_LIMIT)) throw say(`taille ${entry.size} hors limites`)
  if (!/^[0-9a-f]{64}$/.test(entry.sha256)) throw say('sha256 invalide')
  if (entry.url !== `${prefix(dest)}v${entry.version}/${archiveName(entry.target)}`) throw say(`adresse inattendue ${entry.url}`)
  if (entry.notes !== undefined) {
    if (!Array.isArray(entry.notes) || entry.notes.length > NOTES_KEPT) throw say('notes : 20 chaînes au plus')
    for (const note of entry.notes) {
      if (typeof note !== 'string' || Buffer.byteLength(note) > NOTE_BYTES) throw say('note de plus de 200 octets')
    }
  }
  if (entry.publishedAt !== undefined && Number.isNaN(Date.parse(entry.publishedAt))) throw say('publishedAt illisible')
}

export function forDestination(entry: Entry, dest: Destination): Entry {
  return { ...entry, url: `${prefix(dest)}v${entry.version}/${archiveName(entry.target)}` }
}

/** Une reprise ne doit ni repousser une ancienne version ni masquer une divergence. */
export function missingEntries(channel: Entry[], candidates: Entry[], name: string): Entry[] {
  const missing = candidates.filter(entry => {
    const matches = channel.filter(other => other.version === entry.version && other.target === entry.target)
    const same = matches[0]
    if (matches.length > 1 || (same && (same.build !== entry.build || same.size !== entry.size || same.sha256 !== entry.sha256 || same.url !== entry.url))) {
      throw new Error(`${name} a une autre ${entry.version} pour ${entry.target}`)
    }
    return !same
  })
  refuseNotNewer(channel, missing, name)
  return missing
}

/** Les entrées d'un catalogue signé, une fois sa signature par `key` vérifiée. */
export function readCatalog(text: string, key: KeyObject, name: string): Entry[] {
  if (Buffer.byteLength(text) > CATALOG_LIMIT) throw new Error(`${name} : plus de ${CATALOG_LIMIT} octets`)
  let envelope: { catalog?: unknown; signature?: unknown }
  try {
    envelope = JSON.parse(text)
  } catch (error) {
    throw new Error(`${name} illisible : ${(error as Error).message}`)
  }
  if (typeof envelope.catalog !== 'string' || typeof envelope.signature !== 'string' || !/^[0-9a-f]{128}$/.test(envelope.signature)) {
    throw new Error(`${name} : enveloppe {catalog, signature} attendue`)
  }
  if (!verify(null, Buffer.from(envelope.catalog), key, Buffer.from(envelope.signature, 'hex'))) {
    throw new Error(`${name} : signature invalide pour la clé ${rawPublicHex(key)} ; rien n'est réécrit`)
  }
  const catalog = JSON.parse(envelope.catalog) as { schema?: unknown; product?: unknown; releases?: unknown }
  if (catalog.schema !== SCHEMA || catalog.product !== PRODUCT || !Array.isArray(catalog.releases)) {
    throw new Error(`${name} : format de catalogue inconnu (schema ${SCHEMA}, product ${PRODUCT} attendus)`)
  }
  return catalog.releases as Entry[]
}

/** Refuse une entrée dont la version ne dépasse pas la plus récente du canal pour sa cible. */
export function refuseNotNewer(channel: Entry[], entries: Entry[], name: string): void {
  for (const entry of entries) {
    const newest = channel
      .filter(existing => existing.target === entry.target)
      .map(existing => existing.version)
      .sort((a, b) => compare(b, a))[0]
    if (newest && compare(entry.version, newest) <= 0) {
      throw new Error(`${name} a déjà ${newest} pour ${entry.target} : ${entry.version} n'est pas plus récente`)
    }
  }
}

function sorted(entries: Entry[]): Entry[] {
  return [...entries].sort((a, b) => compare(b.version, a.version) || a.target.localeCompare(b.target))
}

/** Le fichier signé pour `releases` : sa signature est vérifiée avant d'être rendue. */
export function signCatalog(releases: Entry[], privateKey: KeyObject): string {
  const catalog = JSON.stringify({ schema: SCHEMA, product: PRODUCT, releases })
  const signature = sign(null, Buffer.from(catalog), privateKey)
  if (!verify(null, Buffer.from(catalog), createPublicKey(privateKey), signature)) throw new Error('signature non vérifiable')
  return `${JSON.stringify({ catalog, signature: signature.toString('hex') })}\n`
}

/**
 * `added` devant les entrées du canal, les 8 versions les plus récentes gardées, puis les plus
 * anciennes retirées tant que le fichier signé dépasse 64 Kio (jamais celles de `added`).
 */
export function merge(channel: Entry[], added: Entry[], privateKey: KeyObject): { releases: Entry[]; file: string; dropped: string[] } {
  const all = sorted([...added, ...channel])
  const versions = [...new Set(all.map(entry => entry.version))]
  const kept = versions.slice(0, KEPT_VERSIONS)
  const dropped = versions.slice(KEPT_VERSIONS)
  const protectedVersions = new Set(added.map(entry => entry.version))
  for (;;) {
    const releases = all.filter(entry => kept.includes(entry.version))
    const file = signCatalog(releases, privateKey)
    if (Buffer.byteLength(file) <= CATALOG_LIMIT) return { releases, file, dropped }
    const oldest = kept[kept.length - 1]
    if (kept.length <= 1 || oldest === undefined || protectedVersions.has(oldest)) {
      throw new Error(`catalogue de plus de ${CATALOG_LIMIT} octets même réduit à ${kept.join(', ')}`)
    }
    kept.pop()
    dropped.unshift(oldest)
  }
}

// ---------- fraîcheur des catalogues servis (DEV-INS-5) ----------

/** Une réponse HTTP réduite à ce que la fraîcheur regarde ; `status` 0 : pas de réponse. */
export type Reply = { status: number; text?: string; delayMs?: number; error?: string }
/** Ce qui lit une adresse : `fetch` pour de vrai, un double dans les tests. */
export type Get = (url: string, headers: Record<string, string>, remainingMs?: number) => Promise<Reply>

/** L'origine puis le CDN d'un fichier de catalogue du dépôt. */
export function catalogAddresses(name: string): { origin: string; cache: string } {
  const { repository } = LEGACY
  return {
    origin: `https://api.github.com/repos/${repository}/contents/${name}?ref=main`,
    cache: `https://raw.githubusercontent.com/${repository}/main/${name}`,
  }
}

/**
 * Le délai qu'une réponse demande, en millisecondes : `Retry-After` (secondes ou date HTTP), sinon,
 * limite de l'API épuisée (`x-ratelimit-remaining: 0`), jusqu'à `x-ratelimit-reset` (heure Unix).
 */
export function requestedDelay(headers: { get(name: string): string | null }, now: number): number | undefined {
  const retry = headers.get('retry-after')?.trim()
  if (retry) {
    const at = /^\d+$/.test(retry) ? now + Number(retry) * 1000 : Date.parse(retry)
    return Number.isFinite(at) && at > now ? at - now : undefined
  }
  const reset = Number(headers.get('x-ratelimit-reset'))
  if (headers.get('x-ratelimit-remaining')?.trim() === '0' && Number.isInteger(reset) && reset * 1000 > now) return reset * 1000 - now
  return undefined
}

/** Le catalogue servi face au fichier attendu : mêmes catalogue et signature, autre, ou absent. */
export function servedState(expected: string, served: string | undefined): 'same' | 'stale' | 'absent' {
  if (served === undefined) return 'absent'
  const envelope = (text: string) => {
    try {
      const { catalog, signature } = JSON.parse(text) as { catalog?: unknown; signature?: unknown }
      return typeof catalog === 'string' && typeof signature === 'string' ? `${signature}\n${catalog}` : undefined
    } catch {
      return undefined
    }
  }
  const wanted = envelope(expected)
  return wanted !== undefined && envelope(served) === wanted ? 'same' : 'stale'
}

/** Le résumé d'une réponse qui n'a pas abouti. */
function failure(reply: Reply): string {
  const wait = reply.delayMs === undefined ? '' : `, attendre ${Math.ceil(reply.delayMs / 1000)} s`
  return reply.status === 0 ? `sans réponse (${reply.error ?? 'réseau'})` : `HTTP ${reply.status}${wait}`
}

/**
 * Un catalogue historique, lu comme inser 0.1.3 le lit : l'origine fait foi (contenu ou 404) ; sans elle, la
 * copie du CDN, dite non confirmée. Le CDN est toujours relu pour dire s'il est en retard (les inser
 * antérieurs ne lisent que lui). Les deux sans réponse : une erreur.
 */
export async function readPublished(name: string, get: Get): Promise<{ text?: string; confirmed: boolean; lines: string[] }> {
  const { origin, cache } = catalogAddresses(name)
  const ask = async (url: string, headers: Record<string, string>): Promise<Reply> => {
    try {
      return await get(url, headers)
    } catch (error) {
      return { status: 0, error: (error as Error).message }
    }
  }
  const fromOrigin = await ask(origin, ORIGIN_HEADERS)
  const fromCache = await ask(cache, {})
  const cached = fromCache.status === 200 ? fromCache.text : undefined
  if (fromOrigin.status === 200 && fromOrigin.text !== undefined) {
    const state = fromCache.status === 200 || fromCache.status === 404 ? servedState(fromOrigin.text, cached) : undefined
    const lines = [`${name} : lu à l'origine (API GitHub, ce que l'app propose tout de suite)`]
    if (state === 'stale') lines.push(`${name} : le CDN (raw.githubusercontent.com) sert encore une autre copie ; les anciennes versions d’Inser la voient jusqu'à 5 min de plus`)
    else if (state === 'absent') lines.push(`${name} : le CDN ne le sert pas encore ; les anciennes versions d’Inser le verront d'ici 5 min`)
    else if (state === undefined) lines.push(`${name} : CDN ${failure(fromCache)}`)
    return { text: fromOrigin.text, confirmed: true, lines }
  }
  if (fromOrigin.status === 404) {
    const lines = cached === undefined ? [] : [`${name} : le CDN sert encore une copie que main n'a plus`]
    return { confirmed: true, lines }
  }
  if (fromCache.status !== 200 && fromCache.status !== 404) {
    throw new Error(`${name} : origine ${failure(fromOrigin)} ; CDN ${failure(fromCache)}`)
  }
  return {
    text: cached,
    confirmed: false,
    lines: [`ATTENTION ${name} : l'origine n'a pas confirmé (${failure(fromOrigin)}) ; copie du CDN, qui peut avoir 5 min de retard`],
  }
}

/**
 * Après `publish` ou `promote` : attend que l'origine serve `expected`, `limitMs` au plus, une lecture
 * toutes les `pauseMs` ; un délai demandé (`Retry-After`, limite de l'API) est respecté, et s'il
 * dépasse ce qui reste, l'attente s'arrête sans nouvelle demande.
 */
export async function awaitServed(
  name: string,
  expected: string,
  get: Get,
  clock: { now(): number; sleep(ms: number): Promise<void> },
  limitMs = 60_000,
  pauseMs = 3_000,
): Promise<{ state: 'same' | 'stale' | 'absent' | 'unknown'; waitedMs: number; reason?: string }> {
  const start = clock.now()
  const { origin } = catalogAddresses(name)
  for (;;) {
    let reply: Reply
    try {
      reply = await get(origin, ORIGIN_HEADERS, Math.max(0, limitMs - (clock.now() - start)))
    } catch (error) {
      reply = { status: 0, error: (error as Error).message }
    }
    const state = reply.status === 200 ? servedState(expected, reply.text) : reply.status === 404 ? 'absent' : 'unknown'
    const waitedMs = clock.now() - start
    if (state === 'same') return { state, waitedMs }
    const reason = state === 'unknown' ? failure(reply) : undefined
    const pause = Math.max(pauseMs, reply.delayMs ?? 0)
    if (waitedMs + pause > limitMs) return { state, waitedMs, reason }
    await clock.sleep(pause)
  }
}

/** La phrase de fin de `publish` et `promote`, d'après {@link awaitServed}. */
export function servedSentence(name: string, served: { state: string; waitedMs: number; reason?: string }): string {
  const seconds = Math.round(served.waitedMs / 1000)
  if (served.state === 'same') return `${name} servi par l'origine après ${seconds} s : « Rechercher une mise à jour » le propose ; le CDN suit en 5 min au plus`
  const why = served.state === 'stale' ? "elle sert encore l'ancien" : served.state === 'absent' ? 'elle répond 404' : served.reason ?? 'sans réponse'
  return `ATTENTION ${name} : l'origine ne le sert pas encore après ${seconds} s (${why}) ; le commit est fait, relancer bun scripts-release.ts verify --legacy`
}

/** La version de `[workspace.package]` d'un Cargo.toml, ou la version de premier niveau d'un Packager.toml. */
export function readTomlVersion(text: string, section: string): string | undefined {
  let current = ''
  for (const line of text.split('\n')) {
    const header = /^\s*\[([^\]]+)\]\s*$/.exec(line)
    if (header) current = header[1]!.trim()
    else if (current === section) {
      const match = /^\s*version\s*=\s*"([^"]*)"/.exec(line)
      if (match) return match[1]
    }
  }
  return undefined
}

/** `text` avec la version de `section` remplacée ; erreur si elle n'y est pas. */
export function writeTomlVersion(text: string, section: string, version: string): string {
  let current = ''
  let done = false
  const lines = text.split('\n').map(line => {
    const header = /^\s*\[([^\]]+)\]\s*$/.exec(line)
    if (header) current = header[1]!.trim()
    else if (current === section && !done && /^\s*version\s*=\s*"[^"]*"/.test(line)) {
      done = true
      return line.replace(/"[^"]*"/, `"${version}"`)
    }
    return line
  })
  if (!done) throw new Error(`version introuvable dans [${section || 'premier niveau'}]`)
  return lines.join('\n')
}

/** La version d'`inser-app` dans un Cargo.lock. */
export function readLockVersion(text: string): string | undefined {
  return /\[\[package\]\]\r?\nname = "inser-app"\r?\nversion = "([^"]+)"/.exec(text)?.[1]
}

// --- Avis de tiers ----------------------------------------------------------------------------

/**
 * Les avis copiés dans `inser.app/Contents/Resources/` avant la signature (donc scellés par elle),
 * chemin du dépôt → chemin sous `Resources/`. Le texte de licence garde le chemin relatif que
 * `THIRD_PARTY_NOTICES.md` cite, pour que la référence se lise depuis l'avis embarqué.
 */
export const NOTICES: Record<string, string> = {
  'GETTING_STARTED.md': 'GETTING_STARTED.md',
  'THIRD_PARTY_NOTICES.md': 'THIRD_PARTY_NOTICES.md',
  // Icônes de fichiers embarquées dans le binaire (`inser-editor`, `inser-workbench`).
  'assets/file-icons/LICENSE': 'assets/file-icons/LICENSE',
  'assets/fonts/Geist-OFL.txt': 'assets/fonts/Geist-OFL.txt',
  'assets/licenses/LICENSE-APACHE': 'assets/licenses/LICENSE-APACHE',
  'assets/licenses/LICENSE-LUCIDE': 'assets/licenses/LICENSE-LUCIDE',
  'assets/licenses/LICENSE-VSCODE': 'assets/licenses/LICENSE-VSCODE',
  'assets/licenses/LICENSE-CODICONS': 'assets/licenses/LICENSE-CODICONS',
}

/** Les textes que `THIRD_PARTY_NOTICES.md` cite sans qu'ils s'appliquent à `inser.app` (macOS). */
export const NOT_BUNDLED: Record<string, string> = {
  'tools/cargo-crush/LICENSE-MIT': 'outil de développement, non embarqué',
  'tools/cargo-crush/LICENSE-APACHE': 'outil de développement, non embarqué',
}

/** Les chemins de fichiers de licence cités entre accents graves dans un avis. */
export function citedLicenses(notices: string): string[] {
  const cited = [...notices.matchAll(/`([^`\s]+)`/g)].map(match => match[1]!)
  return [...new Set(cited.filter(path => path.includes('/') && /(^|\/)(LICENSE[^/]*|[^/]*OFL[^/]*\.txt)$/.test(path)))]
}

/** Les avis attendus dans l'app, lus par `read` (un commit) : chemin sous `Resources/` → texte. */
export function expectedNotices(read: (path: string) => string): Map<string, string> {
  const notices = new Map<string, string>()
  for (const [source, target] of Object.entries(NOTICES)) {
    const text = read(source)
    if (text.trim() === '') throw new Error(`${source} vide : aucun avis à embarquer`)
    notices.set(target, text)
  }
  return notices
}

/** Les avis d'une app extraite : présents, fichiers ordinaires, lisibles et identiques au commit. */
export function checkNotices(app: string, expected: Map<string, string>): void {
  for (const [target, text] of expected) {
    const path = join(app, 'Contents', 'Resources', target)
    if (!existsSync(path) || !lstatSync(path).isFile()) throw new Error(`${APP} : avis ${target} manquant dans Contents/Resources`)
    let found: string
    try {
      found = readFileSync(path, 'utf8')
    } catch (error) {
      throw new Error(`${APP} : avis ${target} illisible (${(error as Error).message})`)
    }
    if (found !== text) throw new Error(`${APP} : avis ${target} différent de celui du commit`)
  }
}

// --- Signature ----------------------------------------------------------------------------------

/** `adhoc` : tests et `make release` ; `developer-id` : signée, notarisée, agrafée, seule publiable. */
export type SigningMode = 'adhoc' | 'developer-id'
export type Signing = { identity: string; team: string; profile: string }

const IDENTITY = /^Developer ID Application: .+ \(([A-Z0-9]{10})\)$/
/**
 * L'identifiant signé d'inser.app (`identifier` de Packager.toml, CFBundleIdentifier). Avec l'équipe,
 * il forme l'exigence désignée d'une signature Developer ID, à laquelle macOS (TCC) rattache les
 * autorisations accordées : un autre identifiant d'une version à l'autre les ferait toutes redemander.
 */
const BUNDLE_ID = 'dev.inser.app'

/**
 * La configuration de distribution lue dans `env`, ou ce qui y manque ; jamais inventée. `team` :
 * l'équipe d'une `INSER_SIGN_IDENTITY` bien formée, même sans profil de notarisation (contrôle à
 * blanc d'une archive du cache).
 */
export function signingFrom(env: Record<string, string | undefined>): { signing?: Signing; team?: string; problems: string[] } {
  const identity = (env.INSER_SIGN_IDENTITY ?? '').trim()
  const profile = (env.INSER_NOTARY_PROFILE ?? '').trim()
  const problems: string[] = []
  const team = IDENTITY.exec(identity)?.[1]
  if (!identity) problems.push('INSER_SIGN_IDENTITY absente (« Developer ID Application: Nom (ÉQUIPE) » de security find-identity -v -p codesigning)')
  else if (!team) problems.push(`INSER_SIGN_IDENTITY « ${identity} » : « Developer ID Application: Nom (ÉQUIPE) » attendu, ni ad hoc ni Apple Development`)
  if (!profile) problems.push('INSER_NOTARY_PROFILE absent (profil créé par xcrun notarytool store-credentials)')
  else if (!/^[A-Za-z0-9][A-Za-z0-9._@-]*$/.test(profile)) problems.push(`INSER_NOTARY_PROFILE « ${profile} » : nom de profil de trousseau attendu`)
  if (!team) return { problems }
  return problems.length ? { team, problems } : { signing: { identity, team, profile }, team, problems }
}

/** La sortie de `codesign -dvvv` : la signature attendue pour `mode`, sinon une erreur. */
export function checkSignature(details: string, mode: SigningMode, team?: string, image = false, id: string = BUNDLE_ID): void {
  const adhoc = /^Signature=adhoc$/m.test(details)
  if (mode === 'adhoc') {
    if (!adhoc) throw new Error(`${APP} : signature ad hoc attendue`)
    return
  }
  if (adhoc) throw new Error(`${APP} : signature ad hoc, Developer ID Application attendue (jamais publiée)`)
  const authorities = [...details.matchAll(/^Authority=(.+)$/gm)].map(match => match[1]!)
  const leaf = IDENTITY.exec(authorities[0] ?? '')
  if (!leaf) throw new Error(`${APP} : autorité ${authorities[0] ?? 'absente'}, Developer ID Application attendue`)
  if (authorities[1] !== 'Developer ID Certification Authority' || authorities.at(-1) !== 'Apple Root CA') {
    throw new Error(`${APP} : chaîne ${authorities.join(' → ')} inattendue`)
  }
  const signedTeam = /^TeamIdentifier=(\S+)$/m.exec(details)?.[1]
  if (signedTeam !== leaf[1] || (team && signedTeam !== team)) throw new Error(`${APP} : équipe ${signedTeam ?? 'absente'}, ${team ?? leaf[1]} attendue`)
  const identifier = /^Identifier=(.+)$/m.exec(details)?.[1]
  if (!image && identifier !== id) {
    throw new Error(`${APP} : identifiant signé ${identifier ?? 'absent'}, ${id} attendu (les autorisations macOS suivent l'identifiant et l'équipe)`)
  }
  if (!/^Timestamp=/m.test(details)) throw new Error(`${APP} : horodatage sécurisé absent (codesign --timestamp)`)
  if (!image && !/^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*\bruntime\b[^)]*\)/m.test(details)) throw new Error(`${APP} : runtime renforcé absent (codesign --options runtime)`)
}

/** La sortie de `spctl --assess --type execute -vvvv` : acceptée, notarisée, de l'équipe attendue. */
export function checkAssessment(text: string, team: string): void {
  if (!/: accepted$/m.test(text)) throw new Error(`spctl : app refusée par Gatekeeper (${text.trim()})`)
  if (!/^source=Notarized Developer ID$/m.test(text)) throw new Error(`spctl : source ${/^source=(.*)$/m.exec(text)?.[1] ?? 'inconnue'}, Notarized Developer ID attendue`)
  const origin = /^origin=(.*)$/m.exec(text)?.[1] ?? ''
  if (IDENTITY.exec(origin)?.[1] !== team) throw new Error(`spctl : origine ${origin || 'inconnue'}, équipe ${team} attendue`)
}

/** L'état d'une soumission (`notarytool info --output-format json`) : `Accepted`, sinon une erreur. */
export function notarizationVerdict(json: string, id: string): void {
  let status: unknown
  try {
    status = (JSON.parse(json) as { status?: unknown }).status
  } catch {
    throw new Error(`notarisation ${id} : réponse illisible de notarytool`)
  }
  if (status === 'Accepted') return
  if (status === 'In Progress') throw new Error(`notarisation ${id} toujours en cours : relancer la même commande reprend cette soumission`)
  throw new Error(`notarisation ${id} : ${typeof status === 'string' ? status : 'état inconnu'}, Accepted exigé`)
}

/** Une archive en cache sert-elle pour `wanted` ? `any` : à blanc, quelle que soit sa signature. */
export function cacheServes(signing: SigningMode | undefined, wanted: SigningMode | 'any'): boolean {
  return wanted === 'any' || (signing ?? 'adhoc') === wanted
}

/**
 * Ce qu'une archive en cache doit porter : son mode, et pour Developer ID l'équipe configurée
 * (`configured`, l'équipe d'`INSER_SIGN_IDENTITY`, profil de notarisation renseigné ou non), même à
 * blanc ; celle de `build.json` seulement sans identité configurée.
 */
export function cachedExpectation(record: { signing?: SigningMode; team?: string }, configured?: string): { signing: SigningMode; team?: string } {
  const mode = record.signing ?? 'adhoc'
  if (mode !== 'developer-id') return { signing: mode }
  const team = configured ?? record.team
  return team ? { signing: mode, team } : { signing: mode }
}

/**
 * Où va une build de `version` : l'app empaquetée et l'archive. Ad hoc et Developer ID ne
 * partagent rien, pour qu'une build ad hoc (`make release`, `publish --dry-run`) ne touche jamais
 * l'app signée d'une notarisation en cours, ni l'archive notarisée et ses métadonnées. L'app
 * Developer ID a son dossier par version (`packager/vX.Y.Z/`) : la build d'une autre version ne
 * remplace jamais celle d'une soumission en attente.
 */
export function outputsOf(releaseDir: string, version: string, mode: SigningMode): { packager: string; out: string } {
  return mode === 'developer-id'
    ? { packager: join(releaseDir, 'packager', `v${version}`), out: join(releaseDir, 'dist', `v${version}`) }
    : { packager: join(releaseDir, 'packager-adhoc'), out: join(releaseDir, 'adhoc', `v${version}`) }
}

/**
 * L'app Developer ID telle que les versions précédentes du script la rangeaient, commune à toutes
 * les versions (`packager/inser.app`) : seulement lue, pour reprendre une soumission faite avec
 * elle ; jamais réécrite ni supprimée.
 */
export function legacyApp(releaseDir: string): string {
  return join(releaseDir, 'packager', APP)
}

/**
 * Copie `source` d'une seule lecture dans `destination` (créée, jamais écrasée) et rend la taille
 * et le SHA-256 de ces octets-là : ce qui est vérifié ensuite est exactement ce qui est haché.
 */
export function snapshotFile(source: string, destination: string): { size: number; sha256: string } {
  const announced = statSync(source).size
  if (announced > ARCHIVE_LIMIT) throw new Error(`${basename(source)} : ${announced} octets, plus que ${ARCHIVE_LIMIT}`)
  const bytes = readFileSync(source)
  if (bytes.length > ARCHIVE_LIMIT) throw new Error(`${basename(source)} : plus de ${ARCHIVE_LIMIT} octets`)
  writeFileSync(destination, bytes, { flag: 'wx' })
  return { size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') }
}

/**
 * La copie privée (dans `dir`, sous le nom de l'archive) qui part sur R2 et éventuellement GitHub : les octets mêmes que
 * le catalogue décrit (`expected`, issu de la vérification), sinon rien n'est envoyé.
 */
export function stageAsset(archive: string, expected: { size: number; sha256: string }, dir: string): string {
  mkdirSync(dir, { recursive: true, mode: 0o700 })
  const staged = join(dir, basename(archive))
  const copy = snapshotFile(archive, staged)
  if (copy.sha256 !== expected.sha256 || copy.size !== expected.size) {
    rmSync(staged, { force: true })
    throw new Error(
      `${archive} a changé depuis sa vérification (${copy.size} octets, sha256 ${copy.sha256} ; ${expected.size} octets, sha256 ${expected.sha256} vérifiés) : rien n'est envoyé, relancer`,
    )
  }
  return staged
}

// --- Tag et release -----------------------------------------------------------------------------

/**
 * Le tag `tag` d'après `git ls-remote origin refs/tags/<tag> refs/tags/<tag>^{}` : l'objet du tag
 * et, s'il est annoté, le commit pointé (la ligne `^{}`) ; `undefined` s'il n'y est pas.
 */
export function parseRemoteTag(output: string, tag: string): { object: string; peeled?: string } | undefined {
  const refs = output
    .split('\n')
    .map(line => line.trim().split(/\s+/))
    .filter(([sha]) => /^[0-9a-f]{40,64}$/.test(sha ?? ''))
  const object = refs.find(([, ref]) => ref === `refs/tags/${tag}`)?.[0]
  const peeled = refs.find(([, ref]) => ref === `refs/tags/${tag}^{}`)?.[0]
  if (!object) return undefined
  return peeled ? { object, peeled } : { object }
}

export type ReleaseView = { body?: string; isDraft: boolean; assets: { name: string }[] }

/**
 * Que faire de la release GitHub : la créer, en (re)téléverser l'archive tant qu'elle est en
 * brouillon, ou, publiée, seulement vérifier qu'elle sert les mêmes octets (jamais réécrite).
 */
export function releasePlan(view: ReleaseView | undefined, asset: string): 'create' | 'upload' | 'compare' {
  if (!view) return 'create'
  if (view.isDraft) return 'upload'
  if (!view.assets.some(other => other.name === asset)) {
    throw new Error(`release publique sans ${asset} : elle n'est pas complétée ni réécrite, publier une nouvelle version`)
  }
  return 'compare'
}

// ---------------------------------------------------------------------------------------------

const root = import.meta.dir
// `INSER_RELEASE_DIR` : tests seulement.
const RELEASE_DIR = process.env.INSER_RELEASE_DIR ? resolve(process.env.INSER_RELEASE_DIR) : join(root, 'target-release')
/** Worktree détaché, gardé d'une build à l'autre : seuls les fichiers changés se recompilent. */
const TREE = join(RELEASE_DIR, 'tree')
const CARGO_TARGET = join(RELEASE_DIR, 'cargo')

type Spawn = { cwd?: string; env?: Record<string, string>; stdout?: 'pipe' | 'inherit' | 'ignore'; stderr?: 'pipe' | 'inherit' | 'ignore' }

/**
 * Lance `cmd` avec l'environnement courant (`process.env`, PATH compris) : la commande y est
 * cherchée et l'enfant le reçoit, partout de la même façon (les tests y placent de faux outils).
 */
function spawn(cmd: string[], options: Spawn = {}) {
  const env = { ...process.env, ...options.env }
  const [name, ...rest] = cmd
  const program = name!.includes('/') ? name! : (Bun.which(name!, { PATH: env.PATH ?? '' }) ?? name!)
  return Bun.spawnSync([program, ...rest], {
    cwd: options.cwd ?? root,
    env,
    stdout: options.stdout ?? 'pipe',
    stderr: options.stderr ?? 'pipe',
  })
}

function run(cmd: string[], options: Spawn = {}): string {
  const result = spawn(cmd, options)
  if (result.exitCode !== 0) {
    const said = options.stderr === 'inherit' ? '' : ` : ${result.stderr?.toString().trim()}`
    throw new Error(`${cmd.join(' ')} a échoué (code ${result.exitCode})${said}`)
  }
  return result.stdout ? result.stdout.toString() : ''
}

function succeeds(cmd: string[], cwd = root): boolean {
  return spawn(cmd, { cwd, stdout: 'ignore', stderr: 'ignore' }).exitCode === 0
}

function say(line: string) {
  console.error(`[release] ${line}`)
}

function loadKey(): { privateKey: KeyObject; publicHex: string } {
  const path = process.env.INSER_RELEASE_KEY || DEFAULT_KEY
  if (!existsSync(path)) {
    throw new Error(`clé de release introuvable (${path}) : publier depuis la machine qui la détient, ou INSER_RELEASE_KEY`)
  }
  const privateKey = createPrivateKey(readFileSync(path))
  if (privateKey.asymmetricKeyType !== 'ed25519') throw new Error('la clé de release doit être Ed25519')
  const publicHex = rawPublicHex(createPublicKey(privateKey))
  // La moitié publique déclarée doit être celle de la clé privée : sinon l'app refuserait tout.
  const publicPath = process.env.INSER_RELEASE_PUBLIC_KEY || (process.env.INSER_RELEASE_KEY ? '' : DEFAULT_PUBLIC_KEY)
  if (publicPath && existsSync(publicPath) && rawPublicHex(createPublicKey(readFileSync(publicPath))) !== publicHex) {
    throw new Error(`${publicPath} n'est pas la clé publique de ${path}`)
  }
  return { privateKey, publicHex }
}

function loadPublicKey(): KeyObject {
  const path = process.env.INSER_RELEASE_PUBLIC_KEY || DEFAULT_PUBLIC_KEY
  if (!existsSync(path)) throw new Error(`clé publique introuvable (${path}) : INSER_RELEASE_PUBLIC_KEY`)
  const key = createPublicKey(readFileSync(path))
  if (key.asymmetricKeyType !== 'ed25519') throw new Error('la clé publique doit être Ed25519')
  return key
}

function sha256(path: string): string {
  return createHash('sha256').update(readFileSync(path)).digest('hex')
}

function parseTag(tag: string | undefined): string {
  if (!tag || !/^v/.test(tag) || !numeric(tag.slice(1))) throw new Error(`tag vX.Y.Z attendu, pas ${tag ?? 'rien'}`)
  return tag.slice(1)
}

type Versions = { cargo?: string; packager?: string; lock?: string }

/** Les trois versions, lues par `read` (l'arbre de travail ou un commit). */
function versionsOf(read: (path: string) => string): Versions {
  return {
    cargo: readTomlVersion(read('Cargo.toml'), 'workspace.package'),
    packager: readTomlVersion(read('packaging/Packager.toml'), ''),
    lock: readLockVersion(read('Cargo.lock')),
  }
}

function agreed(versions: Versions, where: string): string {
  const { cargo, packager, lock } = versions
  if (!cargo || cargo !== packager || cargo !== lock) {
    throw new Error(`${where} : versions discordantes (Cargo.toml ${cargo}, Packager.toml ${packager}, Cargo.lock ${lock}) : bun scripts-release.ts bump X.Y.Z`)
  }
  return cargo
}

function atCommit(commit: string): (path: string) => string {
  return path => run(['git', 'show', `${commit}:${path}`])
}

function head(): string {
  return run(['git', 'rev-parse', 'HEAD']).trim()
}

function dirty(): boolean {
  return run(['git', 'status', '--porcelain', '--untracked-files=no']).trim() !== ''
}

function stableTags(): string[] {
  return run(['git', 'tag', '--list', 'v*'])
    .split('\n')
    .map(tag => tag.trim())
    .filter(tag => numeric(tag.slice(1)))
    .sort((a, b) => compare(b.slice(1), a.slice(1)))
}

/** Le texte public de cette version prime sur les sujets des commits. */
function releaseNotes(version: string, commit: string): string[] {
  const path = `docs/releases/${version}.txt`
  if (run(['git', 'ls-tree', '--name-only', commit, '--', path]).trim() === path) {
    return notesOf(atCommit(commit)(path).split('\n'))
  }
  const previous = stableTags().find(other => compare(other.slice(1), version) < 0)
  const range = previous ? [`${previous}..${commit}`] : [commit]
  return notesOf(run(['git', 'log', '--format=%s', `-n${NOTES_KEPT}`, ...range]).split('\n'))
}

/** La série commune à Inser et Orcharness. Elle part de 0.1.5 : 0.1.0 à 0.1.4 étaient déjà publiées. */
export function sharedVersion(version: string): boolean {
  return /^0\.1\.([5-9]|[1-9]\d{1,2})$/.test(version)
}

/** Le suffixe +dev est ajouté à la compilation. Les trois fichiers restent numériques. */
export function nextDevVersion(current: string): string {
  if (!sharedVersion(current)) throw new Error(`bump dev attend une version de 0.1.5 à 0.1.999 (lu : ${current})`)
  const patch = numeric(current)![2]
  if (patch === 999) throw new Error('0.1.999 est la dernière version de la série')
  return `0.1.${patch + 1}`
}

/** Inser et Orcharness sortent sous le même numéro : l'épingle doit porter celui de la version. */
export function checkPin(version: string, source: string) {
  const pinned = /^pub const KERNEL_BUILD: &str = "([^"+]+)\+[0-9a-f]{7}";$/m.exec(source)?.[1]
  if (pinned !== version) throw new Error(`Orcharness ${pinned ?? 'illisible'} est épinglé, ${version} attendu : publier Orcharness v${version}, puis changer l'épingle`)
}

// Le changement local ne doit jamais résoudre à nouveau les dépendances.
// Préparer et vérifier les trois fichiers avant toute écriture.
function bumpLocal(current: string, version: string) {
  const members = new Set<string>()
  const packages = JSON.parse(run(['cargo', 'metadata', '--offline', '--locked', '--format-version', '1', '--no-deps'])).packages
  for (const pkg of packages) {
    if (pkg.version !== current || !/^version\.workspace\s*=\s*true\s*$/m.test(readFileSync(pkg.manifest_path, 'utf8'))) {
      throw new Error('version non héritée ou discordante dans ' + pkg.name)
    }
    members.add(pkg.name)
  }
  if (!members.has('inser-app')) throw new Error('inser-app est absent du workspace')
  const files = ['Cargo.toml', 'packaging/Packager.toml', 'Cargo.lock'].map(name => {
    const path = join(root, name)
    const stat = lstatSync(path)
    if (!stat.isFile()) throw new Error('fichier ordinaire requis pour ' + name)
    const before = readFileSync(path, 'utf8')
    let after: string
    if (name === 'Cargo.lock') {
      after = before.split(/(?=^\[\[package\]\])/m).map(block => {
        const member = /^name = "([^"]+)"\r?$/m.exec(block)?.[1]
        if (!member || /^source = /m.test(block) || !members.delete(member)) return block
        if (/^version = "([^"]+)"\r?$/m.exec(block)?.[1] !== current) throw new Error('Cargo.lock discordant pour ' + member)
        return block.replace(/^version = "[^"]+"/m, 'version = "' + version + '"')
      }).join('')
      if (members.size) throw new Error('membres absents de Cargo.lock — ' + [...members].join(', '))
    } else {
      const section = name === 'Cargo.toml' ? 'workspace.package' : ''
      if (readTomlVersion(before, section) !== current) throw new Error('version modifiée dans ' + name)
      after = writeTomlVersion(before, section, version)
    }
    return { path, before, after, mode: stat.mode & 0o777 }
  })
  type Change = (typeof files)[number]
  function replace({ path, before, after, mode }: Change, undo = false) {
    const part = path + '.' + randomUUID() + '.partial'
    try {
      writeFileSync(part, undo ? before : after, { flag: 'wx', mode })
      if (!lstatSync(path).isFile() || readFileSync(path, 'utf8') !== (undo ? after : before)) {
        throw new Error('modification concurrente dans ' + path)
      }
      renameSync(part, path)
    } finally {
      rmSync(part, { force: true })
    }
  }
  const done: Change[] = []
  try {
    for (const file of files) {
      replace(file)
      done.push(file)
    }
    agreed(versionsOf(path => readFileSync(join(root, path), 'utf8')), 'contrôle après incrément')
  } catch (failure) {
    const errors = [String(failure)]
    for (const file of done.reverse()) {
      try { replace(file, true) } catch (error) { errors.push(String(error)) }
    }
    throw new Error(errors.join('\n'))
  }
}

function bump(args: string[], dryRun: boolean) {
  const requested = args[0]
  if (args.length !== 1 || !requested || (requested !== 'dev' && !numeric(requested))) throw new Error('bump X.Y.Z ou bump dev')
  const local = () => agreed(versionsOf(path => readFileSync(join(root, path), 'utf8')), 'arbre de travail')
  const version = requested === 'dev' ? nextDevVersion(local()) : requested
  if (/^0\.[01]\./.test(version) && !sharedVersion(version)) throw new Error('série commune limitée à 0.1.5 – 0.1.999')
  const label = sharedVersion(version) ? `${version}+dev` : version
  if (dryRun) return say(`version prévue : ${label}, aucun fichier modifié`)
  if (sharedVersion(version)) {
    bumpLocal(local(), version)
    return say(`version locale ${label} préparée ; Orcharness doit porter le même numéro`)
  }
  const files = [
    { path: join(root, 'Cargo.toml'), section: 'workspace.package' },
    { path: join(root, 'packaging', 'Packager.toml'), section: '' },
  ]
  let changed = false
  for (const { path, section } of files) {
    const text = readFileSync(path, 'utf8')
    const before = readTomlVersion(text, section)
    if (before === version) continue
    writeFileSync(path, writeTomlVersion(text, section, version))
    say(`${basename(path)} : ${before} → ${version}`)
    changed = true
  }
  const lockPath = join(root, 'Cargo.lock')
  if (changed || readLockVersion(readFileSync(lockPath, 'utf8')) !== version) {
    // Ne touche que les membres du workspace, sans réseau.
    run(['cargo', 'update', '--workspace', '--offline'], { stdout: 'inherit', stderr: 'inherit' })
    changed = true
  }
  if (local() !== version) throw new Error(`version ${version} attendue après bump`)
  say(changed ? `version ${version} écrite ; la commiter et la pousser avant publish v${version}` : `déjà en ${version}, rien à changer`)
}

function hostTarget(cwd: string): string {
  const target = /^host: (.+)$/m.exec(run(['rustc', '-vV'], { cwd }))?.[1]
  if (!target) throw new Error('cible de rustc introuvable')
  return target
}

/** La configuration que `buildApp` écrit dans le worktree : le seul fichier qui y soit retiré d'office. */
const PACKAGER_CONFIG = 'packaging/inser-release.packager.json'

function gitDir(cwd: string): string {
  return realpathSync(run(['git', 'rev-parse', '--path-format=absolute', '--git-common-dir'], { cwd }).trim())
}

/** Les changements de `tree` (suivis, non suivis et ignorés), hors la configuration de `buildApp`. */
function treeChanges(tree: string): string[] {
  return run(['git', 'status', '--porcelain', '--ignored', '--untracked-files=all'], { cwd: tree })
    .split('\n')
    .filter(line => line.trim() !== '' && line !== `?? ${PACKAGER_CONFIG}`)
}

/**
 * Le worktree détaché `tree` exactement à `commit`, sans fichier non suivi. Rien d'inconnu n'est
 * supprimé : ni `git clean`, ni `checkout --force`, ni `git worktree prune` (qui toucherait les
 * autres worktrees) ; un travail trouvé dans `tree`, ou un dossier qui n'en est pas un, arrête tout.
 */
export function prepareTree(commit: string, tree = TREE, cwd = root) {
  mkdirSync(dirname(tree), { recursive: true })
  const real = join(realpathSync(dirname(tree)), basename(tree))
  const registered = run(['git', 'worktree', 'list', '--porcelain'], { cwd })
    .split('\n')
    .filter(line => line.startsWith('worktree '))
    .map(line => line.slice(9))
    .some(path => path === tree || path === real || (existsSync(path) && existsSync(tree) && realpathSync(path) === realpathSync(tree)))
  // Un worktree de ce dépôt dont `tree` est la racine (sinon git remonterait au dépôt parent).
  const own =
    registered &&
    existsSync(join(tree, '.git')) &&
    realpathSync(run(['git', 'rev-parse', '--show-toplevel'], { cwd: tree }).trim()) === realpathSync(tree) &&
    gitDir(tree) === gitDir(cwd)
  if (own) {
    const changes = treeChanges(tree)
    if (changes.length) {
      const shown = changes.slice(0, 5).join(', ') + (changes.length > 5 ? `, … (${changes.length})` : '')
      throw new Error(`${tree} porte des changements (${shown}) : rien n'est supprimé ; les sauvegarder, puis git worktree remove --force ${tree} et relancer`)
    }
    rmSync(join(tree, PACKAGER_CONFIG), { force: true })
    run(['git', 'checkout', '--quiet', '--detach', commit], { cwd: tree })
  } else {
    if (existsSync(tree)) {
      if (!lstatSync(tree).isDirectory() || readdirSync(tree).length > 0) {
        throw new Error(`${tree} existe sans être un worktree de ce dépôt : rien n'est supprimé, le déplacer ou le vider à la main puis relancer`)
      }
      rmdirSync(tree)
    }
    // Inscrit mais disparu : seule cette inscription est reprise (`--force`), sans élaguer les autres.
    run(['git', 'worktree', 'add', '--quiet', ...(registered ? ['--force'] : []), '--detach', tree, commit], { cwd })
  }
  if (run(['git', 'rev-parse', 'HEAD'], { cwd: tree }).trim() !== commit) throw new Error(`${tree} n'est pas à ${commit}`)
  if (treeChanges(tree).length || existsSync(join(tree, PACKAGER_CONFIG))) throw new Error(`${tree} n'est pas propre`)
}

type Digest = { size: number; sha256: string }
type DiskImage = Digest & { notarization: string }

/** Nom public de l'image disque, court comme `googlechrome.dmg` : seule la cible Mac Apple silicon
 *  est publiée. Une seconde cible Mac demanderait un nom distinct. */
export function dmgName(target: string) {
  if (target !== 'aarch64-apple-darwin') throw new Error(`aucune image disque prévue pour ${target}`)
  return 'inser.dmg'
}

type Built = {
  version: string
  build: string
  commit: string
  target: string
  archive: string
  size: number
  sha256: string
  embedsBuild: boolean
  /** Absente des `build.json` d'avant la signature Developer ID : ad hoc. */
  signing?: SigningMode
  team?: string
  dmg?: DiskImage
  /** Identifiant de la soumission de l’app. */
  notarization?: string
}

/**
 * Ce qu'une archive doit porter : version, build id, signature, équipe, avis du commit. `offline` :
 * sans les contrôles qui interrogent Apple (`stapler validate`, `spctl`, `syspolicy_check`), à blanc.
 */
/** L'icône d'inser.app, déclarée dans Packager.toml : la ressource officielle copiée telle quelle. */
export const BUNDLE_ICON = 'assets/icons/icon.icns'
/** Les entrées d'un .icns complet en Retina : 128, 256, 512 @1x et 16, 32, 128, 256, 512 @2x. */
const RETINA_ICNS: Record<string, string> = {
  ic07: '128 px',
  ic08: '256 px',
  ic09: '512 px',
  ic10: '1024 px',
  ic11: '16 px @2x',
  ic12: '32 px @2x',
  ic13: '128 px @2x',
  ic14: '256 px @2x',
}

/**
 * Le SHA-256 d'un .icns bien formé (en-tête `icns`, entrées contiguës jusqu'à la taille annoncée)
 * qui porte toutes les tailles Retina, 1024 px compris ; sinon une erreur. Rien n'est redimensionné.
 */
export function icnsDigest(bytes: Uint8Array, where: string): string {
  const data = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  if (data.length < 8 || data.toString('latin1', 0, 4) !== 'icns') throw new Error(`${where} : pas un .icns`)
  if (data.readUInt32BE(4) !== data.length) throw new Error(`${where} : taille annoncée ${data.readUInt32BE(4)}, ${data.length} octets lus`)
  const found = new Set<string>()
  for (let at = 8; at < data.length; ) {
    const size = at + 8 <= data.length ? data.readUInt32BE(at + 4) : 0
    if (size < 8 || at + size > data.length) throw new Error(`${where} : entrée mal formée à l'octet ${at}`)
    const type = data.toString('latin1', at, at + 4)
    if (Object.hasOwn(RETINA_ICNS, type)) {
      if (found.has(type)) throw new Error(`${where} : ${type} en double`)
      // Les représentations haute résolution du fichier d'inser sont des PNG.
      // Vérifier l'IHDR, car un bloc ic10 peut aussi être une petite image mal étiquetée.
      const pixels = RETINA_ICNS[type]
      const side = parseInt(pixels, 10) * (pixels.endsWith('@2x') ? 2 : 1)
      if (size < 41 || data.toString('hex', at + 8, at + 16) !== '89504e470d0a1a0a' ||
          data.readUInt32BE(at + 16) !== 13 || data.toString('ascii', at + 20, at + 24) !== 'IHDR' ||
          data.readUInt32BE(at + 24) !== side || data.readUInt32BE(at + 28) !== side) {
        throw new Error(`${where} : ${type} doit contenir un PNG de ${side} × ${side} pixels`)
      }
    }
    found.add(type)
    at += size
  }
  const missing = Object.entries(RETINA_ICNS).filter(([type]) => !found.has(type))
  if (missing.length) throw new Error(`${where} : ${missing.map(([type, size]) => `${type} (${size})`).join(', ')} manquante(s) : icône Retina incomplète`)
  return createHash('sha256').update(data).digest('hex')
}

/** `CFBundleVersion` d'inser.app : la version publiée `X.Y.Z`, ni date (cargo-packager) ni `+sha`. */
export function bundleVersion(version: string): string {
  if (!STABLE.test(version)) throw new Error(`CFBundleVersion : « ${version} » n'est pas une version publiée X.Y.Z`)
  return version
}

/** Les octets de `path` au commit (`git show`, sans décodage : l'icône est binaire). */
function blobAt(commit: string, path: string): Buffer {
  const result = spawn(['git', 'show', `${commit}:${path}`])
  if (result.exitCode !== 0) throw new Error(`git show ${commit}:${path} a échoué : ${result.stderr.toString().trim()}`)
  return Buffer.from(result.stdout)
}

function plistValue(plist: string, key: string): string | undefined {
  const result = spawn(['plutil', '-extract', key, 'raw', '-o', '-', plist])
  return result.exitCode === 0 ? result.stdout.toString().trim() : undefined
}

/**
 * Les contrôles du bundle : versions, exécutable, icône déclarée identique à `icon` (SHA-256).
 * `stamped` : CFBundleVersion déjà posée (faux seulement juste avant de la poser).
 */
function checkBundle(app: string, version: string, icon: string, stamped = true): void {
  const plist = join(app, 'Contents', 'Info.plist')
  const short = plistValue(plist, 'CFBundleShortVersionString')
  if (short !== version) throw new Error(`Info.plist : CFBundleShortVersionString ${short}, ${version} attendue`)
  const bundle = plistValue(plist, 'CFBundleVersion')
  if (stamped && bundle !== version) throw new Error(`Info.plist : CFBundleVersion ${bundle}, ${version} attendue`)
  const executable = plistValue(plist, 'CFBundleExecutable')
  if (executable !== EXECUTABLE) throw new Error(`Info.plist : CFBundleExecutable ${executable}`)
  const declared = plistValue(plist, 'CFBundleIconFile')
  if (!declared) throw new Error(`Info.plist : CFBundleIconFile absent, ${BUNDLE_ICON} attendue`)
  if (declared.includes('/') || declared.startsWith('.')) throw new Error(`Info.plist : CFBundleIconFile « ${declared} » hors de Contents/Resources`)
  const name = declared.endsWith('.icns') ? declared : `${declared}.icns`
  const path = join(app, 'Contents', 'Resources', name)
  if (!existsSync(path) || !lstatSync(path).isFile()) throw new Error(`icône ${name} manquante sous Contents/Resources`)
  if (sha256(path) !== icon) throw new Error(`icône ${name} : n'est pas ${BUNDLE_ICON} du commit (régénérée par cargo-packager ?)`)
}

/**
 * Après cargo-packager et les avis, avant toute signature : l'icône Retina du commit (`icon`, octets
 * de `BUNDLE_ICON`) doit être celle du bundle, puis `CFBundleVersion` devient `version` (au lieu de
 * l'horodatage de cargo-packager). Rien n'est écrit si un contrôle échoue ; rejouable.
 */
export function prepareBundle(app: string, version: string, icon: Uint8Array): void {
  const digest = icnsDigest(icon, BUNDLE_ICON)
  const stamped = bundleVersion(version)
  const plist = join(app, 'Contents', 'Info.plist')
  checkBundle(app, version, digest, false)
  for (const key of ['CFBundleName', 'CFBundleDisplayName']) {
    if (plistValue(plist, key) !== DISPLAY_NAME) throw new Error(`Info.plist : ${key} doit être ${DISPLAY_NAME}`)
  }
  if (plistValue(plist, 'CFBundleVersion') !== stamped) run(['plutil', '-replace', 'CFBundleVersion', '-string', stamped, plist])
  checkBundle(app, version, digest)
}

export type Expected = { version: string; build: string; signing: SigningMode; team?: string; notices: Map<string, string>; icon: string; offline?: boolean; image?: { path: string; digest: DiskImage } }
/** Le verdict sur une archive, et la taille et le SHA-256 des octets mêmes qui ont été vérifiés. */
export type Checked = { embedsBuild: boolean; size: number; sha256: string }

/** `codesign -dvvv` (la sortie part sur stderr). */
function codesignDetails(app: string): string {
  const result = spawn(['codesign', '-dvvv', app])
  if (result.exitCode !== 0) throw new Error(`codesign -dvvv ${app} a échoué : ${result.stderr.toString().trim()}`)
  return result.stderr.toString()
}

/**
 * Les contrôles de Gatekeeper sur une app Developer ID : ticket agrafé, puis, sauf `offline`,
 * `stapler validate` (qui relit le ticket chez Apple), spctl et syspolicy_check.
 */
function checkDistribution(app: string, team: string, offline: boolean) {
  if (!existsSync(join(app, 'Contents', 'CodeResources'))) throw new Error(`${APP} : ticket de notarisation non agrafé (Contents/CodeResources absent)`)
  if (offline) return
  run(['xcrun', 'stapler', 'validate', app])
  const assessed = spawn(['spctl', '--assess', '--type', 'execute', '-vvvv', app])
  const said = `${assessed.stdout.toString()}${assessed.stderr.toString()}`
  if (assessed.exitCode !== 0) throw new Error(`spctl : app refusée par Gatekeeper (${said.trim()})`)
  checkAssessment(said, team)
  // macOS 14 et suivants : les contrôles de pré-distribution d'Apple (cherché dans PATH, /usr/bin d'ordinaire).
  const policy = Bun.which('syspolicy_check', { PATH: process.env.PATH ?? '' })
  if (policy) run([policy, 'distribution', app])
  else say('syspolicy_check absent (macOS < 14) : spctl et stapler seuls')
}

/**
 * Les contrôles d'une archive : contenu, signature, version, build, avis. Ils portent sur un
 * instantané privé lu une seule fois, listé, extrait et haché : un `archive` remplacé pendant ce
 * temps ne fait pas certifier d'autres octets. `keep` : où copier cet instantané une fois vérifié.
 */
export function checkArchive(archive: string, expected: Expected, keep?: string): Checked {
  const { version, build, signing, team, notices, icon, offline = false } = expected
  if (signing === 'developer-id' && !team) throw new Error('équipe Developer ID attendue pour vérifier l’archive')
  const scratch = mkdtempSync(join(tmpdir(), 'inser-release-check-'))
  try {
    const snapshot = join(scratch, 'archive.tar.gz')
    const { size, sha256: digest } = snapshotFile(archive, snapshot)
    const listed = run(['tar', '-tzf', snapshot]).split('\n').filter(Boolean)
    for (const path of listed) {
      if (path !== `${APP}/` && !path.startsWith(`${APP}/`)) throw new Error(`${basename(archive)} : ${path} hors de ${APP}/`)
      if (path.split('/').some(part => part.startsWith('._'))) throw new Error(`${basename(archive)} : métadonnée AppleDouble ${path}`)
    }
    const needed = [`${APP}/Contents/Info.plist`, `${APP}/Contents/MacOS/${EXECUTABLE}`, ...[...notices.keys()].map(target => `${APP}/Contents/Resources/${target}`)]
    for (const path of needed) {
      if (!listed.includes(path)) throw new Error(`${basename(archive)} : ${path} manquant`)
    }
    const unpacked = join(scratch, 'extrait')
    mkdirSync(unpacked)
    run(['tar', '-xzf', snapshot, '-C', unpacked])
    const app = join(unpacked, APP)
    run(['codesign', '--verify', '--deep', '--strict', '--verbose=2', app])
    checkSignature(codesignDetails(app), signing, team)
    // Absents des versions publiées avant la dictée locale, puis avant les voix téléchargées.
    for (const helper of HELPERS) {
      if (listed.includes(`${APP}/Contents/MacOS/${helper.file}`)) checkHelper(app, helper, signing, team)
    }
    if (signing === 'developer-id') checkDistribution(app, team!, offline)
    if (expected.image) {
      const dmg = stageAsset(expected.image.path, expected.image.digest, scratch)
      checkDmg(dmg, app, team!, offline)
    }
    checkNotices(app, notices)
    checkBundle(app, version, icon)
    const embedsBuild = readFileSync(join(app, 'Contents', 'MacOS', EXECUTABLE)).includes(Buffer.from(build))
    if (keep) copyFileSync(snapshot, keep, constants.COPYFILE_EXCL)
    return { embedsBuild, size, sha256: digest }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}

/** Les avis du commit (`TREE`) copiés sous `Contents/Resources/`, avant toute signature. */
function copyNotices(app: string) {
  for (const [source, target] of Object.entries(NOTICES)) {
    const destination = join(app, 'Contents', 'Resources', target)
    mkdirSync(dirname(destination), { recursive: true })
    copyFileSync(join(TREE, source), destination)
  }
}

/** Un exécutable Mach-O (mince ou universel) ? */
function machO(path: string): boolean {
  const magic = Buffer.alloc(4)
  const fd = openSync(path, 'r')
  try {
    readSync(fd, magic, 0, 4, 0)
  } finally {
    closeSync(fd)
  }
  return ['feedface', 'feedfacf', 'cefaedfe', 'cffaedfe', 'cafebabe', 'bebafeca'].includes(magic.toString('hex'))
}

/**
 * La signature Developer ID ne recourt pas à `--deep` : l'app ne doit porter que son exécutable
 * principal et les programmes d'écoute et de lecture, signés à part. Tout autre code imbriqué (bibliothèque, outil, extension) demanderait d'être signé à part.
 */
function refuseNestedCode(app: string) {
  const expected = [EXECUTABLE, ...HELPERS.map(helper => helper.file)].map(name => join(app, 'Contents', 'MacOS', name))
  for (const relative of readdirSync(app, { recursive: true }) as string[]) {
    const path = join(app, relative)
    if (expected.includes(path) || !lstatSync(path).isFile()) continue
    if (machO(path)) throw new Error(`${APP} : code imbriqué ${relative} non prévu par la signature Developer ID`)
  }
}

/** Signe les programmes d'écoute et de lecture, avant l'app qui les scelle. Sous runtime renforcé, le micro se demande. */
function signHelpers(app: string, tree: string, identity?: string) {
  const options = identity ? ['--options', 'runtime', '--timestamp'] : []
  for (const { file, id, entitlements } of HELPERS) {
    run(['codesign', '--force', ...options, '--identifier', id, '--entitlements', join(tree, entitlements), '--sign', identity ?? '-', join(app, 'Contents', 'MacOS', file)], { stderr: 'inherit' })
  }
}

/** Chacun porte son identité, pas celle d'inser : macOS accorde le micro à une identité. */
function checkHelper(app: string, { file, id }: (typeof HELPERS)[number], mode: SigningMode, team?: string) {
  const details = codesignDetails(join(app, 'Contents', 'MacOS', file))
  if (!details.split('\n').includes(`Identifier=${id}`)) throw new Error(`${file} : identifiant ${id} attendu, ses autorisations iraient à une autre identité`)
  checkSignature(details, mode, team, false, id)
}

const NOTARIZATION = 'notarization.json'
const NOTARY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
/** Attente maximale d'une soumission ; au-delà, la même commande la reprend. */
const NOTARY_TIMEOUT = '2h'

/** Une soumission en cours ou acceptée, gardée pour reprendre sans renvoyer ni resigner. */
export type Notarization = { build: string; target: string; cdhash: string; id: string; status: 'Submitted' | 'Accepted' | 'Archived' | string }

function cdhashOf(app: string): string {
  const cdhash = /^CDHash=([0-9a-f]{40,64})$/m.exec(codesignDetails(app))?.[1]
  if (!cdhash) throw new Error(`${APP} : CDHash introuvable`)
  return cdhash
}

/** Écrit `text` dans `path` et le pose sur disque (fichier puis dossier) avant de rendre la main. */
function writeDurably(path: string, text: string) {
  // Fichier temporaire propre au processus : deux écritures ne mêlent jamais leurs octets.
  const partial = `${path}.${process.pid}.partial`
  try {
    const file = openSync(partial, 'w')
    try {
      writeFileSync(file, text)
      fsyncSync(file)
    } finally {
      closeSync(file)
    }
    renameSync(partial, path)
  } catch (error) {
    rmSync(partial, { force: true })
    throw error
  }
  const dir = openSync(dirname(path), 'r')
  try {
    fsyncSync(dir)
  } finally {
    closeSync(dir)
  }
}

function writeNotarization(out: string, record: Notarization) {
  writeDurably(join(out, NOTARIZATION), `${JSON.stringify(record, null, 2)}\n`)
}

/**
 * Noté sur disque avant `notarytool submit`, retiré une fois l'identifiant rendu et le reçu écrit :
 * s'il reste (délai dépassé, processus tué, réponse sans identifiant, reçu non écrit), Apple a peut-être
 * reçu l'app, et rien ne repart avant un rapprochement volontaire (`notarize-reconcile`).
 */
const SUBMITTING = 'notarization-submitting.json'

function reconcileTag(out: string) {
  return basename(out) === 'dmg' ? `${basename(dirname(out))} --dmg` : basename(out)
}

/** Ce qui part chez Apple : la build, son CDHash et le SHA-256 du fichier envoyé, l'heure de l'envoi. */
export type Submitting = { build: string; target: string; cdhash: string; sha256: string; started: string }

function readSubmitting(out: string): Submitting | undefined {
  try {
    const marker = JSON.parse(readFileSync(join(out, SUBMITTING), 'utf8')) as Partial<Submitting> | null
    const fields = ['build', 'target', 'cdhash', 'sha256', 'started'] as const
    if (marker && typeof marker === 'object' && fields.every(field => typeof marker[field] === 'string' && marker[field] !== '')) return marker as Submitting
  } catch {}
  return undefined
}

/**
 * Le diagnostic d'un envoi d'issue inconnue dans `out`, `undefined` s'il n'y en a pas, ou si le reçu
 * écrit après lui (même build, cible et CDHash) le règle. Ne modifie rien.
 */
export function unsettledSubmission(out: string): string | undefined {
  const path = join(out, SUBMITTING)
  if (!existsSync(path)) return undefined
  const marker = readSubmitting(out)
  let receipt: Notarization | undefined
  try {
    receipt = readNotarization(out)
  } catch {
    receipt = undefined
  }
  if (marker && receipt && receipt.build === marker.build && receipt.target === marker.target && receipt.cdhash === marker.cdhash) return undefined
  const what = marker ? `de ${marker.build} (CDHash ${marker.cdhash}, ${basename(out) === 'dmg' ? 'dmg' : 'zip'} sha256 ${marker.sha256}, ${marker.started})` : '(marqueur illisible)'
  const tag = reconcileTag(out)
  return (
    `${path} : envoi à Apple ${what} d'issue inconnue, aucune soumission notée : rien n'est renvoyé à Apple, même avec --rebuild ; ` +
    `chercher l'envoi dans xcrun notarytool history --keychain-profile <profil> (${basename(out) === 'dmg' ? '*.dmg' : 'inser-notarize.zip'}, après cette heure), le confirmer par ` +
    `xcrun notarytool log <identifiant> (sha256, cdhash), puis bun scripts-release.ts notarize-reconcile ${tag} <identifiant> ; aucun : notarize-reconcile ${tag} none`
  )
}

/** Retire le marqueur réglé par son reçu ; un envoi d'issue inconnue arrête tout. */
function settleSubmission(out: string) {
  const path = join(out, SUBMITTING)
  if (!existsSync(path)) return
  const unsettled = unsettledSubmission(out)
  if (unsettled) throw new Error(unsettled)
  rmSync(path, { force: true })
  say(`${path} retiré : ${NOTARIZATION} note la soumission de cet envoi`)
}

/** Garde `path` à côté sous `<stem>[-n].json`, jamais par-dessus un autre ; rend le nouveau chemin. */
function keepAside(path: string, stem: string): string {
  const out = dirname(path)
  let kept = join(out, `${stem}.json`)
  for (let at = 1; existsSync(kept); at++) kept = join(out, `${stem}-${at}.json`)
  renameSync(path, kept)
  return kept
}

/**
 * Rapprochement volontaire d'un envoi d'issue inconnue, après lecture de l'historique d'Apple :
 * `id`, la soumission retrouvée, notée `Submitted` (la reprise demande son état à Apple, puis
 * l'agrafe échoue si son ticket n'est pas celui du CDHash) ; `none`, aucune soumission (le marqueur
 * est gardé à côté, un nouvel envoi peut partir). Un reçu en place n'est jamais écrasé. Rend ce qui
 * a été fait.
 */
export function reconcileSubmission(out: string, choice: string): string {
  const path = join(out, SUBMITTING)
  if (!existsSync(path)) throw new Error(`${path} absent : aucun envoi à rapprocher`)
  if (choice !== 'none' && !NOTARY_ID.test(choice)) throw new Error(`identifiant de soumission (notarytool history) ou none attendu, pas « ${choice} »`)
  let receipt: Notarization | undefined
  try {
    receipt = readNotarization(out)
  } catch {
    // Illisible : gardé à côté tel quel par keepPreviousReceipt.
    receipt = undefined
  }
  if (!unsettledSubmission(out)) {
    // Déjà réglé par le reçu de cet envoi : seul son identifiant est accepté, sans rien réécrire.
    if (receipt && choice.toLowerCase() === receipt.id.toLowerCase()) {
      rmSync(path, { force: true })
      return `${NOTARIZATION} note déjà la soumission ${receipt.id} de cet envoi : ${path} retiré`
    }
    throw new Error(`${NOTARIZATION} note déjà la soumission ${receipt?.id} de cet envoi, pas « ${choice} » : rien n'est changé`)
  }
  if (choice === 'none') {
    const kept = keepAside(path, 'notarization-submitting-abandoned')
    return `envoi sans soumission chez Apple : marqueur gardé dans ${kept}, le prochain build --notarize renvoie ${basename(out) === 'dmg' ? 'le dmg' : "l'app"}`
  }
  const marker = readSubmitting(out)
  if (!marker) throw new Error(`${path} illisible : build et CDHash inconnus, ${choice} ne peut pas y être rattachée ; vérifier puis notarize-reconcile ${reconcileTag(out)} none`)
  if (receipt?.id.toLowerCase() === choice.toLowerCase()) {
    throw new Error(`${join(out, NOTARIZATION)} note déjà ${choice} pour ${receipt.build} (CDHash ${receipt.cdhash}), pas pour cet envoi : rien n'est changé`)
  }
  keepPreviousReceipt(out)
  writeNotarization(out, { build: marker.build, target: marker.target, cdhash: marker.cdhash, id: choice, status: 'Submitted' })
  rmSync(path, { force: true })
  return `soumission ${choice} notée Submitted pour ${marker.build} dans ${join(out, NOTARIZATION)} : build --notarize ou publish la reprend (état demandé à Apple)`
}

/**
 * Passe à `Archived` le reçu de la soumission même dont l'archive vient d'être vérifiée : même
 * identifiant, build, cible et CDHash, état `Accepted` (déjà `Archived` : rien à faire). Un autre
 * reçu (soumission plus récente d'un `--rebuild`, autre build), illisible, absent ou dans un autre
 * état n'est jamais touché : il reste visible de `outstandingNotarization`. Rend `true` si le reçu
 * de `archived` est noté archivé.
 */
export function archiveReceipt(out: string, archived: Notarization): boolean {
  const path = join(out, NOTARIZATION)
  let found: Notarization | undefined
  try {
    found = readNotarization(out)
  } catch (error) {
    say(`${(error as Error).message} ; soumission ${archived.id} archivée, reçu laissé tel quel`)
    return false
  }
  const same =
    found !== undefined &&
    found.id.toLowerCase() === archived.id.toLowerCase() &&
    found.build === archived.build &&
    found.target === archived.target &&
    found.cdhash === archived.cdhash
  if (!found || !same) {
    say(`${path} : ${found ? `soumission ${found.id} de ${found.build} (${found.status})` : 'absent'}, pas celle de l'archive (${archived.id} de ${archived.build}) : laissé tel quel`)
    return false
  }
  if (found.status === 'Archived') return true
  if (found.status !== 'Accepted') {
    say(`${path} : soumission ${found.id} ${found.status}, Accepted attendu pour la noter archivée : laissé tel quel`)
    return false
  }
  writeNotarization(out, { ...found, status: 'Archived' })
  return true
}

/** Les inscriptions des builds en cours dans un `target-release` : une par processus, `<pid>-<jeton>`. */
const LOCKS = 'build-locks'
const LOCK_NAME = /^([1-9][0-9]*)-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

/** Le processus `pid` existe-t-il (même d'un autre utilisateur) ? */
function alive(pid: number): boolean {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return (error as { code?: unknown }).code === 'EPERM'
  }
}

/**
 * Réserve `releaseDir` (worktree, cible cargo, apps, archives, reçus) pour ce processus, ou
 * s'arrête si une autre build y travaille ; rend de quoi le libérer. Chaque processus inscrit son
 * propre fichier avant de lire les autres : de deux builds simultanées, au moins une voit l'autre et
 * s'arrête, jamais les deux ne passent. L'inscription d'un processus mort (build tuée, plantage)
 * est retirée ; rien d'autre n'est effacé.
 */
export function lockOutputs(releaseDir: string): () => void {
  const dir = join(releaseDir, LOCKS)
  mkdirSync(dir, { recursive: true })
  const mine = `${process.pid}-${randomUUID()}`
  const path = join(dir, mine)
  writeFileSync(path, `${JSON.stringify({ pid: process.pid, argv: process.argv.slice(1), started: new Date().toISOString() })}\n`, { flag: 'wx' })
  const others: string[] = []
  for (const name of readdirSync(dir)) {
    const pid = Number(LOCK_NAME.exec(name)?.[1])
    if (name === mine || !pid) continue
    if (alive(pid)) others.push(join(dir, name))
    else {
      rmSync(join(dir, name), { force: true })
      say(`inscription ${name} d'une build interrompue (processus ${pid} disparu) retirée`)
    }
  }
  if (others.length) {
    rmSync(path, { force: true })
    const pids = others.map(other => LOCK_NAME.exec(basename(other))![1]).join(', ')
    throw new Error(
      `une autre build travaille dans ${releaseDir} (processus ${pids}) : rien n'est compilé, signé ni envoyé ; attendre sa fin puis relancer ` +
        `(si ce processus n'est pas une build, retirer ${others.join(', ')})`,
    )
  }
  let held = true
  return () => {
    if (!held) return
    held = false
    rmSync(path, { force: true })
  }
}

/**
 * Garde le reçu précédent (`notarization-<identifiant>.json`, jamais écrasé) avant qu'une nouvelle
 * soumission ne prenne sa place : celui d'une autre build, d'un rejet ou d'un `--rebuild` reste
 * consultable.
 */
function keepPreviousReceipt(out: string) {
  const path = join(out, NOTARIZATION)
  if (!existsSync(path)) return
  let id: unknown
  try {
    id = (JSON.parse(readFileSync(path, 'utf8')) as { id?: unknown } | null)?.id
  } catch {
    id = undefined
  }
  const stem = typeof id === 'string' && NOTARY_ID.test(id) ? `notarization-${id.toLowerCase()}` : 'notarization-illisible'
  let kept = join(out, `${stem}.json`)
  for (let at = 1; existsSync(kept); at++) kept = join(out, `${stem}-${at}.json`)
  renameSync(path, kept)
  say(`reçu précédent gardé dans ${kept}`)
}

/** Les états d'une soumission qui se reprennent sans renvoyer l'app à Apple. */
const RESUMABLE = ['Submitted', 'In Progress', 'Accepted', 'Archived']
/** Les rejets d'Apple, clos : seuls ces états laissent partir une nouvelle soumission. */
const REJECTED = ['Invalid', 'Rejected']

/**
 * La soumission d'une exécution interrompue pour `build`, identifiée par ses preuves gardées :
 * `notarization.json` et une app signée de même CDHash, cherchée dans `apps` dans l'ordre (le
 * dossier de la version, puis l'ancien dossier commun). Un fichier illisible ou incomplet, un état
 * inconnu, ou une soumission en cours (`Submitted`, `Accepted`) dont aucune app ne concorde, arrête
 * tout plutôt que d'envoyer une nouvelle soumission ; `--rebuild` repart de zéro. `Archived` se
 * reprend comme `Accepted` (agrafe et archive refaites, rien n'est renvoyé). Seuls `Invalid` et
 * `Rejected` laissent repartir.
 */
export function pendingNotarization(out: string, build: string, apps: string | string[]): { notarization: Notarization; app: string } | undefined {
  const path = join(out, NOTARIZATION)
  const found = readNotarization(out)
  if (!found) return undefined
  if (found.build !== build) {
    say(`soumission ${found.id} de ${found.build} (${found.status}) : pas celle de ${build}, ignorée`)
    return undefined
  }
  // Invalid, Rejected : la soumission est close, une nouvelle part (ce reçu gardé à côté).
  if (REJECTED.includes(found.status)) return undefined
  if (!RESUMABLE.includes(found.status)) {
    throw new Error(`${path} : soumission ${found.id} dans un état inconnu « ${found.status} » : rien n'est renvoyé à Apple ni effacé ; ${RECEIPT_FIX}`)
  }
  const reasons: string[] = []
  for (const app of typeof apps === 'string' ? [apps] : apps) {
    const changed = !existsSync(join(app, 'Contents', 'MacOS', EXECUTABLE))
      ? 'manque'
      : !succeeds(['codesign', '--verify', '--deep', '--strict', app])
        ? 'ne passe plus codesign --verify'
        : cdhashOf(app) !== found.cdhash
          ? `a changé (CDHash différent de ${found.cdhash})`
          : undefined
    if (!changed) return { notarization: found.status === 'Archived' ? { ...found, status: 'Accepted' } : found, app }
    reasons.push(`${app} ${changed}`)
  }
  if (found.status === 'Archived') {
    say(`soumission ${found.id} déjà archivée, mais ${reasons.join(', ')} : nouvelle build`)
    return undefined
  }
  throw new Error(
    `soumission ${found.id} de ${build} (${found.status}) gardée dans ${path}, mais ${reasons.join(', ')} : rien n'est renvoyé à Apple ; restaurer l'app signée, ou relancer avec --rebuild (nouvelle soumission)`,
  )
}

/**
 * Une soumission de `build` notée dans `out` que l'archive du cache ne porte pas (`archived` :
 * l'identifiant de son `build.json`) : en cours, acceptée sans être archivée, ou dans un état
 * inconnu. Un `--rebuild` interrompu après son envoi la laisse à côté de l'archive précédente,
 * toujours valide : celle-ci ne doit pas la masquer. Close (`Invalid`, `Rejected`), archivée,
 * d'une autre build ou celle de l'archive même : `undefined`. Un reçu illisible arrête tout.
 */
export function outstandingNotarization(out: string, build: string, archived: string | undefined): Notarization | undefined {
  const found = readNotarization(out)
  if (!found || found.build !== build) return undefined
  if (typeof archived === 'string' && found.id.toLowerCase() === archived.toLowerCase()) return undefined
  if (REJECTED.includes(found.status) || found.status === 'Archived') return undefined
  return found
}

const RECEIPT_FIX =
  "vérifier les soumissions avec xcrun notarytool history --keychain-profile <profil>, puis corriger ce fichier, ou relancer avec --rebuild (nouvelle soumission, ce reçu gardé à côté)"

/** Le reçu `notarization.json` de `out`, `undefined` s'il n'y en a pas ; illisible ou incomplet, une erreur. */
function readNotarization(out: string): Notarization | undefined {
  const path = join(out, NOTARIZATION)
  if (!existsSync(path)) return undefined
  const fix = RECEIPT_FIX
  let record: Partial<Notarization> | null
  try {
    record = JSON.parse(readFileSync(path, 'utf8')) as Partial<Notarization> | null
  } catch (error) {
    throw new Error(`${path} illisible (${(error as Error).message}) : ${fix}`)
  }
  if (typeof record !== 'object' || record === null || Array.isArray(record)) throw new Error(`${path} : objet JSON attendu : ${fix}`)
  const problems: string[] = []
  if (typeof record.build !== 'string' || record.build === '') problems.push('build absent')
  if (typeof record.target !== 'string' || record.target === '') problems.push('target absente')
  if (typeof record.cdhash !== 'string' || !/^[0-9a-f]{40,64}$/.test(record.cdhash)) problems.push(`cdhash ${JSON.stringify(record.cdhash) ?? 'absent'} invalide`)
  if (typeof record.id !== 'string' || !NOTARY_ID.test(record.id)) problems.push(`id ${JSON.stringify(record.id) ?? 'absent'} invalide`)
  if (typeof record.status !== 'string' || record.status === '') problems.push('status absent')
  if (problems.length) throw new Error(`${path} mal formé (${problems.join(', ')}) : ${fix}`)
  return record as Notarization
}

/**
 * Envoie `app` (ou reprend sa soumission), exige `Accepted`, agrafe et valide le ticket. Rend le reçu
 * de cette soumission-là, pour n'archiver qu'elle.
 */
export function notarize(app: string, out: string, build: string, target: string, signing: Signing, pending: Notarization | undefined, imageCopy?: string): Notarization {
  const profile = ['--keychain-profile', signing.profile]
  let record = pending
  if (!record) {
    // Un envoi précédent d'issue inconnue : jamais de second envoi, même pour un --rebuild.
    settleSubmission(out)
    const cdhash = cdhashOf(app)
    keepPreviousReceipt(out)
    const payload = imageCopy ? app : join(out, 'inser-notarize.zip')
    if (!imageCopy) {
      rmSync(payload, { force: true })
      run(['ditto', '-c', '-k', '--keepParent', app, payload])
    }
    // Sur disque avant l'envoi : une interruption, même SIGKILL, laisse ce marqueur ; le fichier reste aussi.
    const marker: Submitting = { build, target, cdhash, sha256: sha256(payload), started: new Date().toISOString() }
    writeDurably(join(out, SUBMITTING), `${JSON.stringify(marker, null, 2)}\n`)
    const uncertain = () => unsettledSubmission(out) ?? ''
    say(`envoi de ${basename(payload)} au service de notarisation d'Apple (profil de trousseau ${signing.profile})`)
    let said: string
    try {
      said = run(['xcrun', 'notarytool', 'submit', payload, ...profile, '--output-format', 'json'])
    } catch (error) {
      // Délai dépassé ou coupure après le téléversement : Apple a peut-être la soumission.
      throw new Error(`${(error as Error).message} ; ${uncertain()}`)
    }
    let id: unknown
    try {
      id = (JSON.parse(said) as { id?: unknown }).id
    } catch {
      id = undefined
    }
    if (typeof id !== 'string' || !NOTARY_ID.test(id)) throw new Error(`notarytool submit : identifiant de soumission illisible (${said.trim()}) ; ${uncertain()}`)
    record = { build, target, cdhash, id, status: 'Submitted' }
    try {
      writeNotarization(out, record)
    } catch (error) {
      throw new Error(
        `soumission ${id} envoyée, mais ${join(out, NOTARIZATION)} non écrit (${(error as Error).message}) ; ${join(out, SUBMITTING)} gardé : ` +
          `bun scripts-release.ts notarize-reconcile ${reconcileTag(out)} ${id}`,
      )
    }
    rmSync(join(out, SUBMITTING), { force: true })
    if (!imageCopy) rmSync(payload, { force: true })
    say(`soumission ${id} enregistrée dans ${join(out, NOTARIZATION)}`)
  }
  if (record.status !== 'Accepted') {
    say(`attente de la notarisation ${record.id} (${NOTARY_TIMEOUT} au plus) ; interrompue, la même commande la reprend`)
    // Le code de sortie de `wait` ne dit pas l'état : `info` le donne.
    spawn(['xcrun', 'notarytool', 'wait', record.id, ...profile, '--timeout', NOTARY_TIMEOUT], { stdout: 'inherit', stderr: 'inherit' })
    const info = run(['xcrun', 'notarytool', 'info', record.id, ...profile, '--output-format', 'json'])
    try {
      notarizationVerdict(info, record.id)
    } catch (error) {
      let status: unknown
      try {
        status = (JSON.parse(info) as { status?: unknown }).status
      } catch {
        status = undefined
      }
      if (status === 'In Progress' || status === undefined) throw error
      // Un état qu'Apple ne documente pas : le reçu reste tel quel, la même commande reprend
      // cette soumission plutôt que d'en envoyer une autre.
      if (typeof status !== 'string' || !REJECTED.includes(status)) {
        throw new Error(
          `notarisation ${record.id} : état inconnu ${JSON.stringify(status)} ; ${join(out, NOTARIZATION)} gardé (${record.status}), rien n'est renvoyé à Apple : ` +
            `vérifier avec xcrun notarytool info ${record.id} --keychain-profile ${signing.profile}, puis relancer la même commande`,
        )
      }
      writeNotarization(out, { ...record, status })
      // Un journal par soumission : celui d'un rejet précédent n'est jamais pris pour celui-ci.
      const log = join(out, `notarization-log-${record.id}.json`)
      const partial = `${log}.partial`
      rmSync(partial, { force: true })
      const fetched = spawn(['xcrun', 'notarytool', 'log', record.id, ...profile, partial], { stdout: 'ignore' })
      if (fetched.exitCode === 0 && existsSync(partial)) {
        renameSync(partial, log)
        throw new Error(`${(error as Error).message} ; journal d'Apple : ${log}`)
      }
      rmSync(partial, { force: true })
      const said = fetched.stderr.toString().trim()
      throw new Error(
        `${(error as Error).message} ; journal d'Apple non récupéré (notarytool log, code ${fetched.exitCode}${said ? ` : ${said}` : ''}) : ` +
          `xcrun notarytool log ${record.id} --keychain-profile ${signing.profile}`,
      )
    }
    record = { ...record, status: 'Accepted' }
    writeNotarization(out, record)
    say(`notarisation ${record.id} : Accepted`)
  }
  if (imageCopy) copyFileSync(app, imageCopy, constants.COPYFILE_EXCL)
  run(['xcrun', 'stapler', 'staple', imageCopy ?? app])
  if (!imageCopy) run(['xcrun', 'stapler', 'validate', app])
  return record
}

/** Contrôle aussi le ticket et les ressources qui ne figurent pas dans le CDHash. */
function sameBundle(source: string, mounted: string) {
  const a = readdirSync(source).sort()
  const b = readdirSync(mounted).sort()
  if (a.length !== b.length || a.some((name, i) => b[i] !== name)) throw new Error(`${mounted} diffère de ${source}`)
  for (const name of a) {
    const from = join(source, name)
    const to = join(mounted, name)
    const left = lstatSync(from)
    const right = lstatSync(to)
    if (left.isDirectory() && right.isDirectory()) sameBundle(from, to)
    else if (!left.isFile() || !right.isFile() || left.size !== right.size || sha256(from) !== sha256(to)) {
      throw new Error(`${to} diffère de ${from}`)
    }
  }
}

function verifyImageSignature(path: string, team: string) {
  run(['codesign', '--verify', '--strict', '--verbose=2', path])
  checkSignature(codesignDetails(path), 'developer-id', team, true)
}

export function checkDmg(path: string, app: string, team: string, offline: boolean) {
  verifyImageSignature(path, team)
  if (!offline) {
    run(['xcrun', 'stapler', 'validate', path])
    run(['spctl', '--assess', '--type', 'open', '--context', 'context:primary-signature', '-vvvv', path])
  }
  // Hors du dossier de travail : jamais de suppression récursive d'un point de montage.
  const volume = mkdtempSync(join(tmpdir(), 'inser-volume-'))
  run(['hdiutil', 'attach', '-readonly', '-nobrowse', '-noautoopen', '-mountpoint', volume, path])
  try {
    if (readlinkSync(join(volume, 'Applications')) !== '/Applications') throw new Error('dmg : lien Applications inattendu')
    // Les images déjà publiées portaient le nom en minuscules.
    const apps = readdirSync(volume).filter(name => name === DISPLAY_APP || name === APP)
    if (apps.length !== 1) throw new Error(`dmg : un seul dossier ${DISPLAY_APP} attendu`)
    const mounted = join(volume, apps[0]!)
    if (!lstatSync(mounted).isDirectory()) throw new Error(`dmg : dossier ${DISPLAY_APP} absent`)
    run(['codesign', '--verify', '--deep', '--strict', mounted])
    checkSignature(codesignDetails(mounted), 'developer-id', team)
    if (cdhashOf(mounted) !== cdhashOf(app)) throw new Error('dmg : CDHash différent de l’app notarisée')
    sameBundle(app, mounted)
  } finally {
    run(['hdiutil', 'detach', volume])
    if (existsSync(volume)) rmdirSync(volume)
  }
}

/** L'image envoyée reste intacte, même en cas d'interruption pendant l'agrafage de sa copie. */
export function buildDmg(app: string, out: string, build: string, target: string, signing: Signing, appId: string, output: string) {
  const dir = join(out, 'dmg')
  mkdirSync(dir, { recursive: true })
  settleSubmission(dir)
  const key = `${build}@${appId}`
  const path = join(dir, dmgName(target))
  const previous = readNotarization(dir)
  let pending: Notarization | undefined
  if (previous && !REJECTED.includes(previous.status)) {
    if (!RESUMABLE.includes(previous.status)) throw new Error(`dmg : état inconnu ${previous.status}`)
    if (previous.build === key) {
      if (previous.target !== target || !existsSync(path) || cdhashOf(path) !== previous.cdhash) {
        throw new Error(`dmg : restaurer ${path} pour reprendre ${previous.id}, aucun nouvel envoi`)
      }
      pending = previous.status === 'Archived' ? { ...previous, status: 'Accepted' } : previous
    } else if (previous.status !== 'Archived') {
      throw new Error(`dmg : soumission ${previous.id} de ${previous.build} inachevée, la terminer avant une nouvelle build`)
    }
  }
  if (!pending) {
    const scratch = mkdtempSync(join(dir, 'creation-'))
    try {
      const source = join(scratch, 'source')
      mkdirSync(source)
      run(['ditto', app, join(source, DISPLAY_APP)])
      symlinkSync('/Applications', join(source, 'Applications'))
      const image = join(scratch, dmgName(target))
      run(['hdiutil', 'create', '-srcfolder', source, '-volname', DISPLAY_NAME, '-fs', 'HFS+', '-format', 'UDZO', image])
      run(['codesign', '--timestamp', '--sign', signing.identity, image])
      verifyImageSignature(image, signing.team)
      keepPreviousReceipt(dir)
      renameSync(image, path)
    } finally {
      rmSync(scratch, { recursive: true })
    }
  }
  verifyImageSignature(path, signing.team)
  const receipt = notarize(path, dir, key, target, signing, pending, output)
  checkDmg(output, app, signing.team, false)
  const dmg = { size: statSync(output).size, sha256: sha256(output), notarization: receipt.id }
  if (!dmg.size || dmg.size > ARCHIVE_LIMIT) throw new Error(`dmg : taille ${dmg.size} hors limites`)
  return { receipt, dmg }
}

/**
 * HEAD compilé dans le worktree, empaqueté avec ses avis, signé (ad hoc, ou Developer ID puis
 * notarisé et agrafé si `signing`), archivé et vérifié extrait. Une soumission interrompue de la
 * même build est reprise telle quelle, sauf `fresh`. Une seule build à la fois dans `RELEASE_DIR` :
 * une seconde (deux `--rebuild`, `publish` pendant `build`) s'arrête avant tout envoi ; une build
 * tuée ne bloque pas la suivante.
 */
function buildApp(commit: string, signing?: Signing, fresh = false): Built {
  const unlock = lockOutputs(RELEASE_DIR)
  try {
    return buildLocked(commit, signing, fresh)
  } finally {
    unlock()
  }
}

/** `RELEASE_DIR` déjà réservé à ce processus par `buildApp` ou `selectAndStage`. */
function buildLocked(commit: string, signing: Signing | undefined, fresh: boolean): Built {
  if (process.platform !== 'darwin') throw new Error('build : macOS seulement (inser.app)')
  const version = agreed(versionsOf(atCommit(commit)), `commit ${commit.slice(0, 7)}`)
  const build = `${version}+${commit.slice(0, 7)}`
  const mode: SigningMode = signing ? 'developer-id' : 'adhoc'
  const notices = expectedNotices(atCommit(commit))
  // L'icône Retina du commit, exigée complète avant de compiler.
  const iconBytes = blobAt(commit, BUNDLE_ICON)
  const icon = icnsDigest(iconBytes, `${BUNDLE_ICON} de ${commit.slice(0, 7)}`)
  const { packager, out } = outputsOf(RELEASE_DIR, version, mode)
  mkdirSync(out, { recursive: true })
  let app = join(packager, APP)
  const started = Date.now()
  let compiled = started
  // L'app de cette version d'abord, puis celle de l'ancien dossier commun (soumission faite avant
  // les dossiers par version), retenue seulement si son CDHash est celui du reçu. Un envoi d'issue
  // inconnue arrête tout avant de recompiler, donc avant d'effacer l'app envoyée (--rebuild compris).
  const imageDir = join(out, 'dmg')
  if (signing) {
    settleSubmission(out)
    settleSubmission(imageDir)
    const previous = readNotarization(imageDir)
    if (previous && previous.status !== 'Archived' && !REJECTED.includes(previous.status)) {
      const appReceipt = readNotarization(out)
      if (fresh || !appReceipt || previous.build !== `${build}@${appReceipt.id}`) {
        throw new Error(`dmg : reprendre ${previous.build} sans --rebuild avant une nouvelle soumission`)
      }
    }
  }
  const resumed = signing && !fresh ? pendingNotarization(out, build, [app, legacyApp(RELEASE_DIR)]) : undefined
  const pending = resumed?.notarization
  if (resumed) app = resumed.app
  let target: string
  if (pending) {
    say(`build ${build} : soumission ${pending.id} reprise, ${app} n'est ni recompilée ni resignée`)
    target = pending.target
  } else {
    say(`build ${build} (${mode}) depuis un worktree de ${commit.slice(0, 7)} (${TREE})`)
    prepareTree(commit)
    target = hostTarget(TREE)
    if (target !== 'aarch64-apple-darwin') say(`attention : cible ${target}, le contrat prévoit aarch64-apple-darwin`)

    const shown = { cwd: TREE, stdout: 'inherit', stderr: 'inherit' } as const
    run(['cargo', 'build', '--release', '--locked', '-p', 'inser-app'], { ...shown, env: { CARGO_TARGET_DIR: CARGO_TARGET, INSER_BUILD: build } })
    run(['cargo', 'build', ...VOICE_BUILD], { ...shown, env: { CARGO_TARGET_DIR: CARGO_TARGET, INSER_BUILD: build } })
    compiled = Date.now()

    // Packager.toml du commit, avec les dossiers de la build de release (chemins absolus) ; les
    // autres chemins restent relatifs à packaging/, d'où cargo-packager lit sa configuration.
    const config = Bun.TOML.parse(readFileSync(join(TREE, 'packaging', 'Packager.toml'), 'utf8')) as Record<string, unknown>
    config['out-dir'] = packager
    config['binaries-dir'] = join(CARGO_TARGET, 'release')
    config.formats = ['app']
    config.binaries = [...(Array.isArray(config.binaries) ? config.binaries : [{ path: EXECUTABLE, main: true }]), ...HELPERS.map(helper => ({ path: helper.file }))]
    const configPath = join(TREE, PACKAGER_CONFIG)
    writeFileSync(configPath, JSON.stringify(config, null, 2))
    try {
      // L'app de ce mode et de cette version seulement : celle d'une notarisation en cours d'une
      // autre version, ou de l'ancien dossier commun, n'est pas touchée.
      rmSync(app, { recursive: true, force: true })
      run(['cargo', 'packager', '--config', configPath, '--formats', 'app'], shown)
      // Garder le chemin interne historique pour tar et la reprise de notarisation,
      // y compris sur les volumes sensibles à la casse. Le dmg reprend le nom public.
      renameSync(join(packager, DISPLAY_APP), app)
    } finally {
      // Le worktree reste propre : la build suivante n'y trouve que le commit.
      rmSync(configPath, { force: true })
    }
    for (const name of [EXECUTABLE, ...HELPERS.map(helper => helper.file)]) {
      if (!existsSync(join(app, 'Contents', 'MacOS', name))) throw new Error(`${app} : exécutable ${name} manquant après cargo-packager`)
    }
    // Avant la signature, qui les scelle.
    copyNotices(app)
    // Toujours avant la signature : l'icône du commit telle quelle, CFBundleVersion = la version.
    prepareBundle(app, version, iconBytes)

    // Aucun attribut étendu (quarantaine, FinderInfo) : codesign les refuse, l'archive ne doit pas en porter.
    run(['xattr', '-cr', app])
    if (signing) {
      refuseNestedCode(app)
      signHelpers(app, TREE, signing.identity)
      run(['codesign', '--force', '--options', 'runtime', '--timestamp', '--sign', signing.identity, app], { stderr: 'inherit' })
    } else {
      signHelpers(app, TREE)
      // Sans `--deep`, qui effacerait les autorisations que ces programmes viennent de recevoir.
      run(['codesign', '--force', '--sign', '-', app])
    }
    run(['codesign', '--verify', '--deep', '--strict', '--verbose=2', app])
    checkSignature(codesignDetails(app), mode, signing?.team)
    for (const helper of HELPERS) checkHelper(app, helper, mode, signing?.team)
  }
  const accepted = signing ? notarize(app, out, build, target, signing, pending) : undefined
  const notarization = accepted?.id

  // L'archive précédente et son build.json restent en place tant que la nouvelle n'a pas passé ses
  // contrôles ; ce qui la remplace est l'instantané vérifié, pas le fichier que tar a écrit.
  const archive = join(out, archiveName(target))
  const partial = join(out, `.${archiveName(target)}.${process.pid}.partial`)
  const verified = join(out, `.${archiveName(target)}.${process.pid}.verified`)
  const recordPath = join(out, 'build.json')
  const imagePath = join(out, `.${randomUUID()}.dmg`)
  let image: ReturnType<typeof buildDmg> | undefined
  let built: Built
  try {
    for (const path of [partial, verified, `${recordPath}.partial`]) rmSync(path, { force: true })
    run(['tar', '--no-xattrs', '--no-mac-metadata', '--no-acls', '--no-fflags', '-czf', partial, APP], {
      // Le dossier de l'app retenue : celui de la version, ou l'ancien dossier commun d'une reprise.
      cwd: dirname(app),
      env: { COPYFILE_DISABLE: '1' },
    })
    const checked = checkArchive(partial, { version, build, signing: mode, team: signing?.team, notices, icon }, verified)
    if (signing && accepted) image = buildDmg(app, out, build, target, signing, accepted.id, imagePath)
    built = {
      version,
      build,
      commit,
      target,
      archive,
      size: checked.size,
      sha256: checked.sha256,
      embedsBuild: checked.embedsBuild,
      signing: mode,
      ...(signing ? { team: signing.team, notarization, dmg: image?.dmg } : {}),
    }
    writeFileSync(`${recordPath}.partial`, `${JSON.stringify({ ...built, archive: basename(archive) }, null, 2)}\n`)
    if (image) renameSync(imagePath, join(out, dmgName(target)))
    renameSync(verified, archive)
    renameSync(`${recordPath}.partial`, recordPath)
  } finally {
    for (const path of [partial, verified, imagePath, `${recordPath}.partial`]) rmSync(path, { force: true })
  }
  const { embedsBuild } = built
  // Des catalogues à blanc d'une archive précédente ne la décriraient plus.
  for (const name of Object.values(CHANNELS)) rmSync(join(out, name), { force: true })
  // Seul le reçu de la soumission que porte l'archive vérifiée passe `Archived` : un autre reste
  // tel quel, toujours repris ou diagnostiqué.
  if (image) {
    archiveReceipt(imageDir, image.receipt)
    say(`${dmgName(target)} : ${image.dmg.size} octets, sha256 ${image.dmg.sha256}, notarisation ${image.receipt.id}`)
  }
  if (accepted) archiveReceipt(out, accepted)
  const seconds = (ms: number) => `${Math.round(ms / 1000)} s`
  say(`${archive} : ${built.size} octets, sha256 ${built.sha256}, ${mode}${notarization ? `, notarisation ${notarization}` : ''}`)
  say(`compilation ${seconds(compiled - started)}, total ${seconds(Date.now() - started)}`)
  if (!embedsBuild) say(`attention : le binaire ne contient pas « ${build} » (INSER_BUILD non lu par l'app ?)`)
  return built
}

/**
 * L'archive de `out` faite pour `build` si elle est intacte, sert `wanted` et passe ses contrôles
 * (l'équipe configurée `team` d'abord) ; `undefined` s'il faut la refaire. Ce qu'elle rend (taille,
 * SHA-256) vient de l'instantané vérifié, jamais d'une relecture du cache. Une archive Developer ID
 * n'est pas reprise tant qu'une soumission plus récente de la même build attend dans
 * `notarization.json` (`--rebuild` interrompu) : `buildApp` reprend alors cette soumission, ou
 * s'arrête sur son diagnostic (état inconnu, app disparue). `offline` : rien n'interroge Apple,
 * l'archive Developer ID est seulement écartée.
 */
export function cachedArchive(out: string, commit: string, version: string, wanted: SigningMode | 'any', team: string | undefined, offline: boolean): Built | undefined {
  const build = `${version}+${commit.slice(0, 7)}`
  const recordPath = join(out, 'build.json')
  if (!existsSync(recordPath)) return undefined
  let record: Built | undefined
  try {
    record = JSON.parse(readFileSync(recordPath, 'utf8')) as Built
  } catch {
    say(`${recordPath} illisible : archive refaite`)
    return undefined
  }
  const archive = record && typeof record.archive === 'string' ? join(out, basename(record.archive)) : undefined
  if (!record || !archive || record.build !== build || !existsSync(archive)) return undefined
  if (statSync(archive).size !== record.size || sha256(archive) !== record.sha256) {
    say(`${archive} ne correspond plus à son build.json : archive refaite`)
    return undefined
  }
  const mode = record.signing ?? 'adhoc'
  if (!cacheServes(mode, wanted)) {
    say(`archive de ${build} en cache signée ${mode} : jamais publiée, refaite signée Developer ID et notarisée`)
    return undefined
  }
  if (mode === 'developer-id') {
    // Avant toute reprise du cache : la soumission notée à côté doit être celle de cette archive.
    const uncertain = unsettledSubmission(out) ?? unsettledSubmission(join(out, 'dmg'))
    if (uncertain) {
      if (!offline) throw new Error(`archive en cache ${archive} non reprise : ${uncertain}`)
      say(`à blanc : ${uncertain} ; archive Developer ID du cache écartée, rien n'est demandé à Apple`)
      return undefined
    }
    let newer: Notarization | undefined
    try {
      newer = outstandingNotarization(out, build, record.notarization) ??
        outstandingNotarization(join(out, 'dmg'), `${build}@${record.notarization}`, record.dmg?.notarization)
    } catch (error) {
      if (!offline) throw new Error(`archive en cache ${archive} non reprise : ${(error as Error).message}`)
      say(`à blanc : ${(error as Error).message} ; archive Developer ID du cache écartée, rien n'est demandé à Apple`)
      return undefined
    }
    if (newer) {
      const pending = `soumission ${newer.id} de ${build} (${newer.status}) plus récente que l'archive du cache (${record.notarization ?? 'sans soumission notée'})`
      say(offline ? `à blanc : ${pending} ; archive Developer ID du cache écartée, rien n'est demandé à Apple (publish reprend cette soumission)` : `${pending} : cette soumission passe d'abord (reprise, ou arrêt sur son diagnostic) ; l'archive du cache reste en place tant qu'une nouvelle n'est pas vérifiée`)
      return undefined
    }
  }
  const notices = expectedNotices(atCommit(commit))
  const icon = icnsDigest(blobAt(commit, BUNDLE_ICON), `${BUNDLE_ICON} de ${commit.slice(0, 7)}`)
  let image: Expected['image']
  if (mode === 'developer-id') {
    const path = join(out, dmgName(record.target))
    if (!record.dmg || !NOTARY_ID.test(record.dmg.notarization) || !existsSync(path)) {
      say(`${path} ou reçu absent : reprendre la build`)
      return undefined
    }
    image = { path, digest: record.dmg }
  }
  let checked: Checked
  try {
    checked = checkArchive(archive, { version, build, ...cachedExpectation(record, team), notices, icon, offline, image })
  } catch (error) {
    throw new Error(`archive en cache ${archive} refusée : ${(error as Error).message} (--rebuild pour la refaire)`)
  }
  if (checked.sha256 !== record.sha256 || checked.size !== record.size) {
    throw new Error(`archive en cache ${archive} remplacée pendant sa vérification (une autre build en cours ?) : relancer`)
  }
  if (offline && mode === 'developer-id') say("à blanc : stapler validate, spctl et syspolicy_check (en ligne chez Apple) ne sont pas refaits ; publish les refait")
  say(`archive de ${build} (${mode}) déjà faite : ${archive} (--rebuild pour la refaire)`)
  return { ...record, archive, signing: mode, ...checked }
}

/**
 * L'archive déjà faite pour `build` si elle est intacte, sert `wanted` et passe ses contrôles,
 * sinon une nouvelle. Une archive ad hoc ne sert jamais la publication : elle est refaite signée.
 * `any` (à blanc) : l'archive Developer ID du cache, sinon l'ad hoc, sinon une ad hoc nouvelle,
 * dans ses propres dossiers ; `offline` : rien n'interroge Apple. `team` : l'équipe configurée,
 * exigée d'une archive Developer ID du cache même sans profil de notarisation. Appelée seulement
 * sous la réservation de `RELEASE_DIR` (`selectAndStage`), cache compris.
 */
function ensureBuilt(commit: string, version: string, rebuild: boolean, wanted: SigningMode | 'any', signing?: Signing, offline = false, team = signing?.team): Built {
  if (wanted === 'developer-id' && !signing) throw new Error('signature Developer ID demandée sans configuration')
  if (signing && team !== signing.team) throw new Error(`équipe ${team ?? 'absente'}, ${signing.team} configurée`)
  if (!rebuild) {
    const places: SigningMode[] = wanted === 'any' ? ['developer-id', 'adhoc'] : [wanted]
    for (const place of places) {
      const found = cachedArchive(outputsOf(RELEASE_DIR, version, place).out, commit, version, wanted, team, offline)
      if (found) return found
    }
  }
  return buildLocked(commit, wanted === 'developer-id' ? signing : undefined, rebuild)
}

/**
 * Choisit l'archive à publier (`select` : cache ou nouvelle build, vérifiée) puis en fait la copie
 * privée qui part (dans `dir`), `releaseDir` réservé à ce processus du début du choix à la fin de
 * la copie : un `build --notarize --rebuild` concurrent ne peut ni soumettre ni remplacer l'archive
 * entre la lecture des reçus du cache et la copie, il s'arrête avant tout envoi ; une build déjà en
 * cours arrête ce choix avant toute lecture. Réservation libérée ensuite, erreur comprise ; rien de
 * ce qui suit (tag, release, catalogue) ne la tient.
 */
export function selectAndStage(releaseDir: string, select: () => Built, dir: string): { built: Built; asset: string; image?: string } {
  const unlock = lockOutputs(releaseDir)
  try {
    const built = select()
    const asset = stageAsset(built.archive, built, dir)
    if (!built.dmg) return { built, asset }
    const image = stageAsset(join(dirname(built.archive), dmgName(built.target)), built.dmg, dir)
    return { built, asset, image }
  } finally {
    unlock()
  }
}

function build(args: string[], dryRun: boolean) {
  let notarizing = false
  let rebuild = false
  for (const arg of args) {
    if (arg === '--rebuild') rebuild = true
    else if (arg === '--notarize') notarizing = true
    else throw new Error(`option inconnue ${arg}`)
  }
  if (notarizing && dryRun) throw new Error('build --notarize --dry-run : --dry-run n’envoie rien à Apple, retirer l’une des deux options')
  if (dryRun) say('--dry-run sans effet sur build : rien n’est envoyé de toute façon')
  let signing: Signing | undefined
  if (notarizing) {
    const config = signingFrom(process.env)
    if (!config.signing) throw new Error(`build --notarize : ${config.problems.join(' ; ')}`)
    signing = config.signing
  }
  if (dirty()) say('attention : modifications non commitées ignorées, la build part de HEAD')
  const commit = head()
  const local = versionsOf(path => readFileSync(join(root, path), 'utf8'))
  const atHead = versionsOf(atCommit(commit))
  if (local.cargo !== atHead.cargo) say(`attention : l'arbre de travail est en ${local.cargo}, HEAD en ${atHead.cargo} (bump non commité ?)`)
  buildApp(commit, signing, rebuild)
}

function outputDir(out: string, dest: Destination) {
  return dest.legacy ? join(out, 'legacy') : out
}

// Wrangler crée .wrangler/cache dans son dossier courant, y compris pour whoami.
function publicationDir(prefix: string) {
  const tmp = realpathSync(tmpdir())
  const repo = realpathSync(root)
  return mkdtempSync(join(tmp === repo || tmp.startsWith(repo + '/') ? '/tmp' : tmp, prefix))
}

function requireWrangler(work: string) {
  const result = spawn(['bunx', 'wrangler', 'whoami'], { cwd: work })
  // whoami peut réussir même hors session. Sa sortie contient des données de compte.
  if (result.exitCode !== 0 || !/\byou are logged in\b/i.test(result.stdout.toString())) {
    throw new Error('Connexion Cloudflare non confirmée. Vérifier bunx wrangler whoami avant de relancer.')
  }
}

// Ne jamais déduire l'absence d'une clé d'un 404 potentiellement en cache sur le domaine public.
function getObject(work: string, key: string): string | undefined {
  const path = join(work, randomUUID())
  const result = spawn(['bunx', 'wrangler', 'r2', 'object', 'get', BUCKET + '/' + key, '--file', path, '--remote'], { cwd: work })
  if (result.exitCode !== 0) {
    if (result.stderr.toString().includes('The specified key does not exist.')) return undefined
    throw new Error(`R2 : lecture de ${key} impossible (wrangler, code ${result.exitCode}). Vérifier le bucket et les droits.`)
  }
  if (!existsSync(path)) throw new Error(`R2 : wrangler n'a pas rendu ${key}`)
  return path
}

function putObject(work: string, key: string, path: string, type: string, immutable = false) {
  const cache = immutable ? 'public, max-age=31536000, immutable' : 'no-cache'
  run(['bunx', 'wrangler', 'r2', 'object', 'put', BUCKET + '/' + key, '--file', path,
    '--content-type', type, '--cache-control', cache, '--remote'], { cwd: work })
}

async function publishAsset(work: string, tag: string, path: string, type: string, expected: Digest) {
  const key = tag + '/' + basename(path)
  const existing = getObject(work, key)
  if (existing) {
    if (statSync(existing).size !== expected.size || sha256(existing) !== expected.sha256) {
      throw new Error(`${key} immuable : autres octets sur R2, restaurer le cache publié ou changer de version`)
    }
  } else putObject(work, key, path, type, true)
  const mismatch = `${key} : taille ou SHA-256 différent à l'adresse publique, catalogue inchangé`
  const bytes = await publishedBytes(key, ARCHIVE_LIMIT, mismatch)
  if (bytes.length !== expected.size || createHash('sha256').update(bytes).digest('hex') !== expected.sha256) {
    throw new Error(mismatch)
  }
}

async function publishInstaller(work: string, installer: Buffer) {
  const name = 'install.sh'
  const previous = getObject(work, name)
  if (!previous || !readFileSync(previous).equals(installer)) {
    const path = join(work, name)
    writeFileSync(path, installer)
    putObject(work, name, path, 'text/x-shellscript')
  }
  const mismatch = 'install.sh servi différent du commit publié'
  const bytes = await publishedBytes(name, installer.length, mismatch)
  if (!bytes.equals(installer)) throw new Error(mismatch)
}

async function publicCatalog(name: string) {
  const reply = await httpGet(RELEASES + name, { 'Cache-Control': 'no-cache' })
  if (reply.status === 404) return undefined
  if (reply.status !== 200 || reply.text === undefined) throw new Error(`${name} : ${failure(reply)}`)
  return reply.text
}

async function publishCatalog(dir: string, channel: Channel, file: string, key: KeyObject) {
  const name = CHANNELS[channel]
  const snapshot = join(dir, name)
  const before = existsSync(snapshot) ? readFileSync(snapshot, 'utf8') : undefined
  if (file !== before) {
    readCatalog(file, key, name)
    const current = getObject(dir, name)
    if ((current && readFileSync(current, 'utf8')) !== before) throw new Error(`${name} a changé sur R2, relancer`)
    writeFileSync(snapshot, file)
    putObject(dir, name, snapshot, 'application/json')
  }
  const served = await publicCatalog(name)
  if (served === undefined) throw new Error(`${name} absent de l'adresse publique, relancer`)
  readCatalog(served, key, name)
  if (servedState(file, served) !== 'same') throw new Error(`${name} différent à l'adresse publique, relancer`)
}

function channelDir(work: string, dest: Destination, dryRun: boolean, tag: string): string {
  if (dryRun) {
    const dirs = ['dist', 'adhoc'].map(place => outputDir(join(RELEASE_DIR, place, tag), dest))
    return dirs.find(dir => existsSync(join(dir, CHANNELS.latest))) ?? dirs[0]!
  }
  if (!dest.legacy) {
    for (const name of Object.values(CHANNELS)) {
      const current = getObject(work, name)
      if (current) renameSync(current, join(work, name))
    }
    return work
  }
  const cwd = join(work, 'legacy')
  const address = process.env.INSER_LEGACY_RELEASES_GIT || `https://github.com/${LEGACY.repository}.git`
  run(['git', 'clone', '--quiet', '--branch', 'main', '--single-branch', '--depth=1', '--no-tags', address, cwd])
  for (const name of readdirSync(cwd)) {
    if (Object.values(CHANNELS).some(file => file === name) && !lstatSync(join(cwd, name)).isFile()) {
      throw new Error(`${name} : fichier ordinaire attendu`)
    }
  }
  return cwd
}

function readChannel(clone: string, channel: Channel, key: KeyObject, dest: Destination): Entry[] {
  const path = join(clone, CHANNELS[channel])
  if (!existsSync(path)) return []
  const entries = readCatalog(readFileSync(path, 'utf8'), key, CHANNELS[channel])
  for (const entry of entries) checkEntry(entry, dest)
  return entries
}

async function commitLegacy(clone: string, channel: Channel, file: string, message: string) {
  const name = CHANNELS[channel]
  writeFileSync(join(clone, name), file)
  run(['git', 'add', '--', name], { cwd: clone })
  if (run(['git', 'show', ':' + name], { cwd: clone }) !== file) throw new Error(`${name} : octets différents dans Git, envoi refusé`)
  if (!succeeds(['git', 'diff', '--cached', '--quiet'], clone)) {
    run(['git', 'commit', '--quiet', '-m', message], { cwd: clone })
    run(['git', 'push', '--quiet', 'origin', 'HEAD:refs/heads/main'], { cwd: clone })
  }
  if (!process.env.INSER_LEGACY_RELEASES_GIT) say(servedSentence(name, await awaitServed(name, file, httpGet, CLOCK)))
}

/** La release `tag` telle que GitHub la décrit, ou `undefined` si elle n'existe pas. */
function viewRelease(tag: string, dest: Destination): ReleaseView | undefined {
  const result = spawn(['gh', 'release', 'view', tag, '--repo', dest.repository, '--json', 'isDraft,assets,body'])
  if (result.exitCode !== 0) {
    const said = result.stderr.toString().trim()
    if (/not found/i.test(said)) return undefined
    throw new Error(`gh release view ${tag} a échoué : ${said}`)
  }
  const view = JSON.parse(result.stdout.toString()) as Partial<ReleaseView>
  if (typeof view.isDraft !== 'boolean' || !Array.isArray(view.assets)) throw new Error(`gh release view ${tag} : réponse inattendue`)
  return { isDraft: view.isDraft, assets: view.assets, body: view.body }
}

/**
 * L'asset retéléchargé de la release : les octets que le catalogue décrit (`sha256`), sinon une
 * erreur ; publique, la release n'est jamais réécrite.
 */
export function checkDownloaded(path: string, sha256Expected: string, tag: string, plan: 'create' | 'upload' | 'compare'): void {
  if (!existsSync(path)) throw new Error(`release ${tag} : ${basename(path)} introuvable au retéléchargement`)
  if (sha256(path) === sha256Expected) return
  throw new Error(
    plan === 'compare'
      ? `release ${tag} déjà publique avec une autre ${basename(path)} : rien n'est réécrit (restaurer l'archive publiée dans target-release/dist/${tag}, ou publier une nouvelle version)`
      : `${basename(path)} : l'asset de la release ne correspond pas au sha256 ${sha256Expected} du catalogue`,
  )
}

function publishPage(tag: string, body: string, work: string) {
  const view = viewRelease(tag, NATIVE)
  if (view?.assets.length) throw new Error(`${tag} : fichiers joints inattendus sur inser-native`)
  if (view && !view.isDraft) {
    if (view.body?.replaceAll('\r\n', '\n').trim() !== body.trim()) throw new Error(`${tag} : page publique différente`)
    return
  }
  const path = join(work, 'page.md')
  writeFileSync(path, body)
  const action = view ? ['edit', tag, '--draft=false'] : ['create', tag, '--verify-tag']
  run(['gh', 'release', ...action, '--repo', REPOSITORY, '--title', `${DISPLAY_NAME} ${tag}`, '--notes-file', path])
}

/** L'ancien client exige une pièce jointe GitHub sous le préfixe historique. */
function uploadLegacy(tag: string, entry: Entry, asset: string, body: string, work: string) {
  const dest = LEGACY
  const gh = (args: string[], options: Spawn = {}) => run(['gh', ...args, '--repo', dest.repository], options)
  const notesFile = join(work, 'notes.md')
  writeFileSync(notesFile, body)
  const view = viewRelease(tag, dest)
  const plan = releasePlan(view, basename(asset))
  if (plan === 'create') {
    gh(['release', 'create', tag, '--draft', '--target', 'main', '--title', `${DISPLAY_NAME} ${tag}`, '--notes-file', notesFile])
  }
  const check = mkdtempSync(join(work, 'check-'))
  const name = basename(asset)
  if (plan !== 'compare') {
    if (releasePlan(viewRelease(tag, dest), name) !== 'upload') throw new Error(`release ${tag} devenue publique ou absente : relancer`)
    gh(['release', 'upload', tag, asset, '--clobber'], { stderr: 'inherit' })
  }
  gh(['release', 'download', tag, '--pattern', name, '--dir', check])
  checkDownloaded(join(check, name), entry.sha256, tag, plan)
  if (plan === 'compare') say(`${dest.repository} : release ${tag} déjà publique, fichiers identiques`)
  else gh(['release', 'edit', tag, '--notes-file', notesFile, '--draft=false'])
}

/** Le dépôt public des binaires est autonome. La page affiche le guide livré dans l'app. */
export function releaseBody(entry: Entry, guide: string, dmg?: Digest): string {
  if (!guide.trim()) throw new Error('GETTING_STARTED.md vide')
  const title = `${DISPLAY_NAME} ${entry.version} · ${entry.target}`
  const notes = (entry.notes ?? []).map(note => `- ${note}`).join('\n')
  return [
    title,
    notes,
    `Build \`${entry.build}\` · [${basename(entry.url)}](${entry.url})`,
    `SHA-256 \`${entry.sha256}\``,
    dmg && dmgLine(entry, dmg),
    guide.trim(),
  ].filter(Boolean).join('\n\n') + '\n'
}

function dmgUrl(entry: Entry) {
  return `${RELEASES}v${entry.version}/${dmgName(entry.target)}`
}

function dmgLine(entry: Entry, dmg: Digest) {
  return `[${dmgName(entry.target)}](${dmgUrl(entry)}) · ${dmg.size} octets · SHA-256 \`${dmg.sha256}\``
}

/** Ne jamais télécharger une URL fournie librement par la page. */
export function dmgFromPage(entry: Entry, body: string): Digest {
  const lines = body.split(/\r?\n/).filter(line => line.startsWith(`[${dmgName(entry.target)}]`))
  const match = / · ([1-9][0-9]*) octets · SHA-256 `([0-9a-f]{64})`$/.exec(lines[0] ?? '')
  if (lines.length !== 1 || !match) throw new Error('dmg : empreinte ou taille absente, ambiguë ou invalide')
  const digest = { size: Number(match[1]), sha256: match[2]! }
  if (digest.size > ARCHIVE_LIMIT || lines[0] !== dmgLine(entry, digest)) throw new Error('dmg : adresse ou taille inattendue')
  return digest
}

/** L'adresse publique répond, comme l'app la téléchargera. */
async function reachable(url: string) {
  const response = await fetch(url, { headers: { Range: 'bytes=0-0' }, redirect: 'follow', signal: AbortSignal.timeout(30_000) })
  await response.body?.cancel()
  if (!response.ok) throw new Error(`${url} : HTTP ${response.status}`)
}

/**
 * Le tag sur origin, s'il y est. Les deux motifs sont demandés : avec le seul `refs/tags/<tag>`,
 * `git ls-remote` ne rend pas la ligne déréférencée `^{}` d'un tag annoté, et l'objet du tag
 * passerait pour un autre commit.
 */
export function remoteTag(tag: string, cwd = root): { object: string; peeled?: string } | undefined {
  return parseRemoteTag(run(['git', 'ls-remote', '--tags', 'origin', `refs/tags/${tag}`, `refs/tags/${tag}^{}`], { cwd }), tag)
}

/** Refuse un tag d'origin qui n'est pas un tag annoté sur `commit` : il n'est jamais réécrit. */
export function refuseRemoteTag(remote: { object: string; peeled?: string } | undefined, tag: string, commit: string): void {
  if (!remote) return
  if (!remote.peeled) throw new Error(`le tag ${tag} d'origin n'est pas annoté (${remote.object.slice(0, 7)}) : il n'est pas réécrit, le remplacer à la main`)
  if (remote.peeled !== commit) throw new Error(`le tag ${tag} d'origin est sur ${remote.peeled.slice(0, 7)}, pas sur HEAD ${commit.slice(0, 7)}`)
}

/** Le tag local existe-t-il ? S'il est ailleurs que sur `commit`, ou léger, il est refusé. */
export function refuseLocalTag(tag: string, commit: string, cwd = root): boolean {
  if (!succeeds(['git', 'rev-parse', '--verify', '--quiet', `refs/tags/${tag}`], cwd)) return false
  const at = run(['git', 'rev-parse', `refs/tags/${tag}^{commit}`], { cwd }).trim()
  if (at !== commit) throw new Error(`le tag ${tag} existe déjà sur ${at.slice(0, 7)}, pas sur HEAD ${commit.slice(0, 7)}`)
  if (run(['git', 'cat-file', '-t', `refs/tags/${tag}`], { cwd }).trim() !== 'tag') throw new Error(`le tag ${tag} local n'est pas annoté : le supprimer (git tag -d ${tag}) puis relancer`)
  return true
}

/**
 * Ce que `pushTag` refuserait, vérifié avant toute build, notarisation ou signature de catalogue
 * (et à blanc) : un tag local ou d'origin léger, ou sur un autre commit.
 */
export function refuseTags(tag: string, commit: string, cwd = root): void {
  refuseLocalTag(tag, commit, cwd)
  refuseRemoteTag(remoteTag(tag, cwd), tag, commit)
}

/**
 * Le tag annoté `tag` sur `commit`, ici et sur origin. Repris après une interruption : déjà sur
 * origin, il est rapatrié s'il manque ici et n'est pas renvoyé ; posé ici seulement, il est poussé.
 */
export function pushTag(tag: string, commit: string, cwd = root) {
  const remote = remoteTag(tag, cwd)
  refuseRemoteTag(remote, tag, commit)
  const local = refuseLocalTag(tag, commit, cwd)
  if (remote) {
    if (!local) {
      run(['git', 'fetch', '--quiet', '--no-tags', 'origin', `refs/tags/${tag}:refs/tags/${tag}`], { cwd })
      say(`tag ${tag} d'origin rapatrié (déjà sur ${commit.slice(0, 7)})`)
    } else if (run(['git', 'rev-parse', `refs/tags/${tag}`], { cwd }).trim() !== remote.object) {
      say(`tag ${tag} : origin a déjà un tag annoté sur ${commit.slice(0, 7)}, il est gardé tel quel`)
    }
    return
  }
  if (!local) {
    run(['git', 'tag', '--annotate', tag, '--message', `${DISPLAY_NAME} ${tag}`, commit], { cwd })
    say(`tag ${tag} posé sur ${commit.slice(0, 7)}`)
  }
  run(['git', 'push', '--quiet', 'origin', `refs/tags/${tag}`], { cwd })
}

async function publish(args: string[], dryRun: boolean, legacy: boolean) {
  let rebuild = false
  const positional: string[] = []
  for (const arg of args) {
    if (arg === '--rebuild') rebuild = true
    else if (arg.startsWith('--')) throw new Error(`option inconnue ${arg}`)
    else positional.push(arg)
  }
  if (positional.length !== 1) throw new Error('publish vX.Y.Z [--rebuild] [--dry-run] [--legacy]')
  const tag = positional[0]!
  const version = parseTag(tag)
  if (version.startsWith('0.0.')) throw new Error('0.0.X est une ancienne série locale, hors catalogue')
  const { privateKey, publicHex } = loadKey()
  const commit = head()
  const build = `${version}+${commit.slice(0, 7)}`
  say(`${tag} (${build}), clé publique ${publicHex}${dryRun ? ', à blanc' : ''}`)

  // HEAD propre, poussé, à la bonne version ; le tag, s'il existe, sur HEAD.
  const refuse = (why: string) => {
    if (!dryRun) throw new Error(why)
    say(`attention (bloquant pour de vrai) : ${why}`)
  }
  // Avant tout accès réseau : sans signature de distribution, rien ne se publie.
  // `team` : l'équipe d'INSER_SIGN_IDENTITY, gardée à blanc même sans INSER_NOTARY_PROFILE.
  const { signing, team, problems } = signingFrom(process.env)
  if (!signing) refuse(`signature Developer ID non configurée : ${problems.join(' ; ')}`)
  if (dirty()) refuse('modifications non commitées : commiter ou les mettre de côté (la build part de HEAD)')
  const work = publicationDir(`inser-release-${tag}-`)
  try {
    if (!dryRun) {
      requireWrangler(work)
      run(['git', 'fetch', '--quiet', 'origin'])
    }
    if (run(['git', 'branch', '--remotes', '--contains', commit, '--list', 'origin/*']).trim() === '') refuse(`HEAD ${commit.slice(0, 7)} n'est pas poussé sur origin`)
    const atHead = agreed(versionsOf(atCommit(commit)), `HEAD ${commit.slice(0, 7)}`)
    if (atHead !== version) throw new Error(`HEAD est en ${atHead}, pas ${version} : bun scripts-release.ts bump ${version}, commiter, pousser`)
    try { checkPin(version, atCommit(commit)('crates/inser-core/src/harness/package.rs')) } catch (error) { refuse((error as Error).message) }
    // Avant toute notarisation : un tag local ou d'origin léger, ou ailleurs, bloquerait pushTag.
    if (dryRun) refuseLocalTag(tag, commit)
    else refuseTags(tag, commit)

    const publicKey = createPublicKey(privateKey)
    const target = hostTarget(root)
    const installer = blobAt(commit, 'packaging/install.sh')
    if (!installer.length) throw new Error('packaging/install.sh vide')
    const repos = destinations(legacy).map(dest => {
      const clone = channelDir(work, dest, dryRun, tag)
      if (!dryRun && !dest.legacy) readChannel(clone, 'stable', publicKey, dest)
      const latest = dryRun ? [] : readChannel(clone, 'latest', publicKey, dest)
      const found = latest.find(e => e.target === target && e.version === version)
      if (latest.some(e => e.target === target && compare(e.version, version) > 0) || (found && found.build !== build)) {
        throw new Error(`${dest.repository} : version ${version} déjà prise ou dépassée`)
      }
      return { dest, clone, latest, found }
    })

    // Pour de vrai : une archive Developer ID notarisée, refaite (donc envoyée à Apple) si celle du
    // cache est ad hoc. À blanc : celle du cache telle quelle (Developer ID vérifiée pour l'équipe
    // configurée, sans interroger Apple), sinon une ad hoc dans ses propres dossiers.
    // Choix (cache compris), vérification et copie privée sous la réservation de `RELEASE_DIR`, à
    // blanc comme pour de vrai : une soumission concurrente plus récente ne peut pas s'intercaler
    // entre la lecture des reçus du cache et la copie. Ce qui part : une copie privée des octets
    // vérifiés, dont le SHA-256 est celui du catalogue ; une archive remplacée depuis arrête tout.
    // L'archive est le premier objet envoyé. Une coupure peut avoir précédé la page
    // et le catalogue : même --rebuild doit alors préserver le cache signé.
    const published = !dryRun && (
      repos.some(repo => repo.found) || viewRelease(tag, NATIVE)?.isDraft === false ||
      getObject(work, tag + '/' + archiveName(target)) !== undefined
    )
    const { built, asset, image } = selectAndStage(RELEASE_DIR, () => {
      const built = published
        ? cachedArchive(outputsOf(RELEASE_DIR, version, 'developer-id').out, commit, version, 'developer-id', team, false)
        : ensureBuilt(commit, version, rebuild, dryRun ? 'any' : 'developer-id', signing, dryRun, team)
      if (!built) throw new Error(`${tag} déjà publiée : restaurer le cache signé (archive, dmg et build.json) avant de reprendre`)
      if (basename(built.archive) !== archiveName(target)) throw new Error(`archive inattendue : ${built.archive}`)
      if (built.target !== target) throw new Error(`archive pour ${built.target}, machine ${target}`)
      // Dernier verrou : ensureBuilt l'a vérifiée extraite ; une archive ad hoc n'est jamais publiée.
      if ((built.signing ?? 'adhoc') !== 'developer-id' || !built.notarization) refuse(`archive ${built.signing ?? 'adhoc'} non notarisée : publish la refait signée Developer ID et notarisée`)
      if (!built.dmg?.notarization) refuse('image disque notarisée absente')
      if (!built.embedsBuild) refuse(`le binaire ne contient pas « ${build} » : l'app ne lit pas INSER_BUILD`)
      return built
    }, join(work, 'asset'))
    const notes = releaseNotes(version, commit)
    const entry: Entry = {
      version,
      build,
      target,
      size: built.size,
      sha256: built.sha256,
      url: `${RELEASES}${tag}/${basename(built.archive)}`,
      notes,
      publishedAt: repos[0]?.found?.publishedAt ?? new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
    }
    const guide = atCommit(commit)('GETTING_STARTED.md')
    const plans = repos.map(({ dest, clone, latest, found }) => {
      const item = forDestination(entry, dest)
      checkEntry(item, dest)
      const missing = missingEntries(latest, [item], CHANNELS.latest)
      const file = missing.length ? merge(latest, missing, privateKey).file : readFileSync(join(clone, CHANNELS.latest), 'utf8')
      readCatalog(file, publicKey, CHANNELS.latest)
      const dmg = dest.legacy ? undefined : built.dmg
      const body = releaseBody(found ?? item, guide, dmg)
      const out = outputDir(dirname(built.archive), dest)
      mkdirSync(out, { recursive: true })
      writeFileSync(join(out, 'release.md'), body)
      writeFileSync(join(out, CHANNELS.latest), file)
      say(`${dest.repository} : ${item.size} octets, sha256 ${item.sha256}, fichiers dans ${out}`)
      return { dest, clone, item, file, body, dmg }
    })
    if (dryRun) return say(`à blanc : tag ${tag}, releases et catalogues non envoyés`)
    pushTag(tag, commit)
    for (const { dest, clone, item, file, body, dmg } of plans) {
      if (dest.legacy) {
        uploadLegacy(tag, item, asset, body, work)
        await reachable(item.url)
        await commitLegacy(clone, 'latest', file, `Publier ${DISPLAY_NAME} ${tag} dans le canal Dernière`)
        continue
      }
      if (!image || !dmg) throw new Error(`${tag} : dmg manquant`)
      await publishAsset(work, tag, asset, 'application/gzip', item)
      await publishAsset(work, tag, image, 'application/x-apple-diskimage', dmg)
      publishPage(tag, body, work)
      if (!existsSync(join(clone, CHANNELS.stable))) {
        await publishCatalog(clone, 'stable', signCatalog([], privateKey), publicKey)
      }
      await publishInstaller(work, installer)
      await publishCatalog(clone, 'latest', file, publicKey)
    }
    say(`${tag} publiée dans le canal Dernière ; une fois éprouvée : bun scripts-release.ts promote ${tag}${legacy ? ' --legacy' : ''}`)
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
}

async function promote(args: string[], dryRun: boolean, legacy: boolean) {
  const unknown = args.find(arg => arg.startsWith('--'))
  if (unknown) throw new Error(`option inconnue ${unknown}`)
  if (args.length !== 1) throw new Error('promote vX.Y.Z [--dry-run] [--legacy]')
  const tag = args[0]!
  const version = parseTag(tag)
  if (version.startsWith('0.0.')) throw new Error('0.0.X est une ancienne série locale, hors catalogue')
  const { privateKey, publicHex } = loadKey()
  say(`promotion de ${tag}, clé publique ${publicHex}${dryRun ? ', à blanc' : ''}`)
  say("règle : installer et lancer cette version depuis le canal Dernière avant de la promouvoir")
  const work = publicationDir(`inser-promote-${tag}-`)
  try {
    if (!dryRun) requireWrangler(work)
    const key = createPublicKey(privateKey)
    const repos = destinations(legacy).map(dest => {
      const clone = channelDir(work, dest, dryRun, tag)
      const latest = readChannel(clone, 'latest', key, dest)
      const stable = readChannel(clone, 'stable', key, dest)
      return { dest, clone, latest, stable }
    })
    const candidates = repos[0]!.latest.filter(entry => entry.version === version)
    if (!candidates.length) throw new Error(`${tag} absente de ${CHANNELS.latest} : la publier d'abord`)
    const plans = repos.map(({ dest, clone, latest, stable }) => {
      const expected = candidates.map(entry => forDestination(entry, dest))
      if (missingEntries(latest, expected, CHANNELS.latest).length) throw new Error(`${tag} absente de ${dest.repository} : relancer publish ${tag} --legacy`)
      const missing = missingEntries(stable, expected, CHANNELS.stable)
      if (!missing.length) return { dest, clone }
      const { file } = merge(stable, missing, privateKey)
      readCatalog(file, key, CHANNELS.stable)
      return { dest, clone, file }
    })
    for (const { dest, clone, file } of plans) {
      if (!file) {
        if (!dryRun && !dest.legacy) await publishCatalog(clone, 'stable', readFileSync(join(clone, CHANNELS.stable), 'utf8'), key)
        say(`${dest.repository} : ${tag} est déjà dans ${CHANNELS.stable}`)
        continue
      }
      const out = dryRun ? clone : outputDir(join(RELEASE_DIR, 'dist', tag), dest)
      mkdirSync(out, { recursive: true })
      writeFileSync(join(out, CHANNELS.stable), file)
      if (dryRun) {
        say(`à blanc : ${join(out, CHANNELS.stable)} écrit, rien d'envoyé`)
        continue
      }
      if (dest.legacy) await commitLegacy(clone, 'stable', file, `Promouvoir ${DISPLAY_NAME} ${tag} dans le canal Stable`)
      else await publishCatalog(clone, 'stable', file, key)
      say(`${dest.repository} : ${tag} promue dans le canal Stable`)
    }
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
}

// La limite anonyme de l’API s’applique aussi au second canal. Le CDN reste indépendant.
export function withCatalogBackoff(get: Get, clock: { now(): number }): Get {
  const limits = new Map<string, { until: number; status: number }>()
  return async (url, headers, remainingMs) => {
    const key = url.startsWith('https://api.github.com/') ? 'https://api.github.com/' : url
    const limit = limits.get(key)
    const now = clock.now()
    if (limit && limit.until > now) return { status: limit.status, delayMs: limit.until - now }
    const reply = await get(url, headers, remainingMs)
    if (reply.delayMs && (reply.status === 403 || reply.status === 429 || reply.status === 503)) {
      limits.set(key, { until: clock.now() + reply.delayMs, status: reply.status })
    }
    return reply
  }
}

// La taille annoncée ne suffit pas en cas de réponse compressée ou envoyée en plusieurs blocs.
export async function catalogBody(response: Response): Promise<string> {
  const reader = response.body?.getReader()
  if (!reader) throw new Error('réponse sans catalogue')
  const body: Uint8Array[] = []
  let size = 0
  try {
    for (;;) {
      const { value, done } = await reader.read()
      if (done) return Buffer.concat(body).toString('utf8')
      size += value.byteLength
      if (size > CATALOG_LIMIT) {
        await reader.cancel()
        throw new Error(`catalogue de plus de ${CATALOG_LIMIT} octets`)
      }
      body.push(value)
    }
  } finally {
    reader.releaseLock()
  }
}

/** La lecture réelle d'un catalogue : 15 s au plus, taille bornée, délai demandé relevé. Aucun jeton. */
async function fetchCatalog(url: string, headers: Record<string, string>, remainingMs = 15_000): Promise<Reply> {
  if (remainingMs <= 0) return { status: 0, error: 'attente terminée' }
  const response = await fetch(url, { headers, redirect: 'follow', signal: AbortSignal.timeout(Math.min(remainingMs, 15_000)) })
  if (response.status !== 200) {
    await response.body?.cancel()
    return { status: response.status, delayMs: requestedDelay(response.headers, Date.now()) }
  }
  if (Number(response.headers.get('content-length') ?? 0) > CATALOG_LIMIT) {
    await response.body?.cancel()
    throw new Error(`${url} : plus de ${CATALOG_LIMIT} octets annoncés`)
  }
  return { status: 200, text: await catalogBody(response) }
}

const CLOCK = { now: () => Date.now(), sleep: (ms: number) => new Promise<void>(done => setTimeout(done, ms)) }

const httpGet = withCatalogBackoff(fetchCatalog, CLOCK)

/** Seules les erreurs de transport et les 404 peuvent justifier une nouvelle lecture. */
type Download = Buffer | { status: 404; headers: Headers } | { status: 0; error: unknown }

async function downloadOnce(url: string, limit: number, timeoutMs: number): Promise<Download> {
  const signal = AbortSignal.timeout(timeoutMs)
  let response: Response
  try {
    response = await fetch(url, { redirect: 'follow', signal })
  } catch (error) {
    return { status: 0, error }
  }
  if (response.status === 404) {
    await response.body?.cancel()
    return { status: 404, headers: response.headers }
  }
  if (!response.ok) {
    await response.body?.cancel()
    throw new Error(`${url} : HTTP ${response.status}`)
  }
  const length = Number(response.headers.get('content-length') ?? 0)
  if (length > limit) {
    await response.body?.cancel()
    throw new Error(`${url} : ${length} octets annoncés, plus que ${limit}`)
  }
  let data: ArrayBuffer
  try {
    data = await response.arrayBuffer()
  } catch (error) {
    return { status: 0, error }
  }
  const body = Buffer.from(data)
  if (body.length > limit) throw new Error(`${url} : plus de ${limit} octets`)
  return body
}

/** Le contenu de `url`, ou `undefined` sur un 404. */
async function download(url: string, limit: number): Promise<Buffer | undefined> {
  const result = await downloadOnce(url, limit, 1_800_000)
  if (Buffer.isBuffer(result)) return result
  if (result.status === 0) throw result.error
  return undefined
}

// Même à la reprise, vérifier l'URL exacte des clients : un paramètre masquerait un 404 en cache.
async function publishedBytes(key: string, limit: number, mismatch: string, clock = CLOCK, limitMs = 360_000, pauseMs = 15_000) {
  const deadline = clock.now() + limitMs
  for (;;) {
    const remaining = deadline - clock.now()
    if (remaining <= 0) break
    const result = await downloadOnce(RELEASES + key, limit, remaining)
    if (Buffer.isBuffer(result)) return result
    let reason: string
    if (result.status === 404) {
      const age = result.headers.get('age')
      reason = result.headers.get('cf-cache-status') === 'HIT' ? 'HTTP 404 en cache chez Cloudflare' : 'HTTP 404, cache Cloudflare possible'
      if (age !== null) reason += ` (âge ${age} s)`
    } else reason = `erreur réseau (${result.error})`
    if (clock.now() + pauseMs >= deadline) {
      say(`${key} : ${reason}, délai insuffisant pour un nouvel essai`)
      break
    }
    say(`${key} : ${reason}, prochain essai dans ${pauseMs / 1000} s`)
    await clock.sleep(pauseMs)
  }
  throw new Error(`${mismatch} ; relancer la même commande`)
}

export async function verifyDmg(entry: Entry, local?: string, get = download) {
  const name = dmgName(entry.target)
  let page: string
  if (local) {
    const path = join(local, 'release.md')
    page = existsSync(path) ? readFileSync(path, 'utf8') : ''
    if (!existsSync(join(local, name))) {
      if (page.includes(`[${name}]`)) throw new Error(`${name} annoncé mais absent`)
      return // Build ad hoc à blanc.
    }
  } else {
    const url = `https://api.github.com/repos/${REPOSITORY}/releases/tags/v${entry.version}`
    const bytes = await get(url, 4 * 1024 * 1024)
    if (!bytes) throw new Error(`release introuvable : ${url}`)
    const release = JSON.parse(bytes.toString()) as { body?: string; assets?: { name: string }[] }
    if (!Array.isArray(release.assets)) throw new Error(`${url} : liste des fichiers absente`)
    if (release.assets.length) throw new Error(`${url} : fichiers joints inattendus`)
    page = release.body ?? ''
  }
  const expected = dmgFromPage(entry, page)
  const bytes = local ? readFileSync(join(local, name)) : await get(dmgUrl(entry), expected.size)
  if (!bytes || bytes.length !== expected.size || createHash('sha256').update(bytes).digest('hex') !== expected.sha256) {
    throw new Error(`${name} : taille ou SHA-256 différent de la page`)
  }
  say(`${name} conforme (${bytes.length} octets, sha256 ${expected.sha256})`)
}

async function verifyPublished(args: string[], legacy: boolean, dryRun: boolean) {
  let local: string | undefined
  const positional: string[] = []
  for (let at = 0; at < args.length; at++) {
    if (args[at] === '--local') {
      const value = args[++at]
      if (!value) throw new Error('--local attend un dossier')
      local = resolve(value)
    } else if (args[at]!.startsWith('--')) throw new Error(`option inconnue ${args[at]}`)
    else positional.push(args[at]!)
  }
  if (positional.length > 1) throw new Error('verify [vX.Y.Z] [--local <dossier>] [--legacy]')
  const only = positional[0] === undefined ? undefined : parseTag(positional[0])
  if (dryRun && !local) throw new Error('verify --dry-run exige --local <dossier>')
  const key = loadPublicKey()
  const native = new Map<Channel, Entry[]>()
  let confirmed = true
  for (const dest of destinations(legacy)) {
    if (!await verifyRepository(dest, native, key, only, local)) confirmed = false
  }
  if (confirmed) say('tout est conforme')
}

async function verifyRepository(dest: Destination, native: Map<Channel, Entry[]>, key: KeyObject, only?: string, assets?: string) {
  const local = assets && outputDir(assets, dest)
  say(`clé publique ${rawPublicHex(key)} ; catalogues de ${local ?? (dest.legacy ? dest.repository : RELEASES)}`)

  // Les catalogues lus sur le CDN seulement, l'origine n'ayant pas répondu.
  let unconfirmed = 0
  const failures: string[] = []
  const fail = (why: string) => {
    failures.push(why)
    say(`ÉCHEC ${why}`)
  }
  const seen = new Map<string, Entry>()
  const checked = new Map<string, boolean>()
  let found = 0
  for (const channel of ['stable', 'latest'] as const) {
    const name = CHANNELS[channel]
    let text: string | undefined
    if (local) text = existsSync(join(local, name)) ? readFileSync(join(local, name), 'utf8') : undefined
    else if (!dest.legacy) text = await publicCatalog(name)
    else {
      const read = await readPublished(name, httpGet)
      read.lines.forEach(say)
      if (!read.confirmed) unconfirmed++
      text = read.text
    }
    if (text === undefined) {
      if (!dest.legacy && !local) fail(`${name} : absent de R2`)
      if (dest.legacy && native.get(channel)?.length) fail(`${name} : passerelle absente`)
      say(`${name} : absent`)
      continue
    }
    found++
    let entries: Entry[]
    try {
      entries = readCatalog(text, key, name)
    } catch (error) {
      fail((error as Error).message)
      continue
    }
    say(`${name} : signature valide, ${entries.length} entrée(s) : ${entries.map(e => `${e.version} ${e.target}`).join(', ') || 'aucune'}`)
    const selected = entries.filter(entry => !only || entry.version === only)
    if (!dest.legacy) native.set(channel, selected)
    else {
      const expected = (native.get(channel) ?? []).map(entry => forDestination(entry, dest))
      if (missingEntries(selected, expected, name).length) fail(`${name} : passerelle incomplète`)
    }
    for (const entry of entries) {
      if (only && entry.version !== only) continue
      const label = `${name} ${entry.version} ${entry.target}`
      try {
        checkEntry(entry, dest)
      } catch (error) {
        fail((error as Error).message)
        continue
      }
      // Une même version pour une même cible : les mêmes octets dans les deux canaux.
      const twin = seen.get(`${entry.version} ${entry.target}`)
      if (twin && (twin.build !== entry.build || twin.sha256 !== entry.sha256 || twin.size !== entry.size || twin.url !== entry.url)) {
        fail(`${label} : diffère de l'entrée de l'autre canal`)
      }
      seen.set(`${entry.version} ${entry.target}`, entry)
      if (checked.has(entry.url)) continue
      let body: Buffer | undefined
      try {
        if (!dest.legacy) await verifyDmg(entry, assets)
        if (assets) {
          const path = join(assets, basename(entry.url))
          body = existsSync(path) ? readFileSync(path) : undefined
        } else body = await download(entry.url, ARCHIVE_LIMIT)
      } catch (error) {
        fail(`${label} : ${(error as Error).message}`)
        checked.set(entry.url, false)
        continue
      }
      if (!body) fail(`${label} : archive introuvable (${assets ? join(assets, basename(entry.url)) : entry.url})`)
      else if (body.length !== entry.size) fail(`${label} : ${body.length} octets, ${entry.size} annoncés`)
      else if (createHash('sha256').update(body).digest('hex') !== entry.sha256) fail(`${label} : sha256 différent`)
      else say(`${label} : archive conforme (${entry.size} octets, build ${entry.build})`)
      checked.set(entry.url, true)
    }
  }
  const pending = unconfirmed ? ' (lus sur le CDN seulement : une publication de moins de 5 min peut manquer, relancer verify)' : ''
  if (found === 0) fail(`aucun catalogue publié${pending}`)
  else if (only && seen.size === 0) fail(`v${only} dans aucun catalogue${pending}`)
  if (failures.length) throw new Error(`${failures.length} échec(s)`)
  if (unconfirmed) say(`conforme, mais ${unconfirmed} catalogue(s)${pending}`)
  return unconfirmed === 0
}

async function main(argv: string[]) {
  const dryRun = argv.includes('--dry-run')
  const [command, ...args] = argv.filter(arg => arg !== '--dry-run')
  const legacy = args.includes('--legacy')
  if (legacy && !['publish', 'promote', 'verify'].includes(command ?? '')) throw new Error('option inconnue --legacy')
  const rest = args.filter(arg => arg !== '--legacy')
  if (dryRun) {
    process.env.CARGO_NET_OFFLINE = 'true'
    process.env.GIT_ALLOW_PROTOCOL = 'file'
    process.env.GIT_NO_LAZY_FETCH = '1'
  }
  if (command === 'bump') return bump(rest, dryRun)
  if (command === 'build') return build(rest, dryRun)
  if (command === 'publish' || command === 'promote') {
    // Le Mac de publication sérialise aussi les écritures R2 entre worktrees.
    const unlock = dryRun ? undefined : lockOutputs(join(tmpdir(), 'inser-releases'))
    try {
      return await (command === 'publish' ? publish : promote)(rest, dryRun, legacy)
    } finally {
      unlock?.()
    }
  }
  if (command === 'verify') return verifyPublished(rest, legacy, dryRun)
  if (command === 'notarize-reconcile' && !dryRun) return reconcile(rest)
  throw new Error(
    'usage : bun scripts-release.ts bump X.Y.Z | bump dev [--dry-run] | build [--rebuild] [--notarize] | publish vX.Y.Z [--rebuild] [--dry-run] [--legacy] | promote vX.Y.Z [--dry-run] [--legacy] | verify [vX.Y.Z] [--local <dossier>] [--legacy] | notarize-reconcile vX.Y.Z [--dmg] <identifiant|none>',
  )
}

/** `notarize-reconcile vX.Y.Z [--dmg] <identifiant|none>` : rapproche un envoi d'issue inconnue, sans rien demander à Apple. */
function reconcile(args: string[]) {
  const image = args.includes('--dmg')
  const [tag, choice, ...extra] = args.filter(arg => arg !== '--dmg')
  const version = parseTag(tag)
  if (!choice || extra.length) throw new Error('usage : bun scripts-release.ts notarize-reconcile vX.Y.Z [--dmg] <identifiant|none>')
  // Jamais pendant une build qui pourrait écrire le même reçu.
  const unlock = lockOutputs(RELEASE_DIR)
  try {
    const { out } = outputsOf(RELEASE_DIR, version, 'developer-id')
    say(reconcileSubmission(image ? join(out, 'dmg') : out, choice))
  } finally {
    unlock()
  }
}

if (import.meta.main) {
  try {
    await main(process.argv.slice(2))
  } catch (error) {
    say((error as Error).message)
    process.exit(1)
  }
}
