#!/usr/bin/env bun
// Lanceur des scénarios e2e du mode Agents (thread et compositeur). Voir e2e/README.md.
//
//   bun e2e/run.ts liste   [--niveau 1,2] [--filtre B0] [--harness simulé|réel]
//   bun e2e/run.ts prepare [--harness simulé|réel] [--langue en|fr]
//   bun e2e/run.ts lance   [--niveau …] [--filtre …] [--harness …] [--sans-build] [--garder-donnees]
//                          [--resultats <dossier>]
//
// `lance` compile `inser-app` avec la feature `automation` dans `target/e2e`, démarre le serveur MCP
// `mcp-app-desktop` sur stdio (le même que celui des agents) et, pour chaque scénario : crée des
// dossiers de données neufs pour l'app et chaque génération du harness sous le dossier temporaire
// du système, lance l'app en mode Agents (harness simulé : `INSER_HARNESS=mock`), rejoue le flow avec
// `run_flow` (découpé aux lignes `# @hôte: <action>` qui exécutent une action côté machine entre deux
// morceaux), prend une capture finale, relève les journaux, ferme l'app et range tout sous
// `e2e/results/<horodatage>/`. Le verdict tient compte du `Statut` déclaré dans l'en-tête du scénario.
//
// Les signaux d'hôte ne visent que le noyau enfant de l'app de test et ses descendants.
import { spawn, spawnSync, type Subprocess, YAML } from 'bun'
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'
import { setTimeout as pause } from 'node:timers/promises'

export const E2E_DIR = import.meta.dir
export const REPO = resolve(E2E_DIR, '..')
export const LEVELS = ['1-basique', '2-moyen', '3-difficile', '4-tres-difficile', '5-pratiquement-impossible'] as const
export const BINARY = join(REPO, 'target/e2e/debug/inser')

export type Harness = 'simulé' | 'réel'
export type Language = 'en' | 'fr'
export type Expected = 'doit passer' | 'échec attendu' | 'à vérifier'
export type Verdict = 'passé' | 'échoué' | 'échec attendu' | 'passé (retirer la marque)' | 'erreur du lanceur'

export interface Scenario {
  id: string
  file: string
  level: string
  levelNum: number
  title: string
  harness: Harness
  language: Language
  expected: Expected
  expectedNote: string
  maxSeconds: number
  header: Record<string, string>
}

type SessionHost = 'kernel' | 'bash'
export type Segment = { kind: 'flow'; yaml: string; part: number; expectedHost?: SessionHost } | { kind: 'host'; action: string; arg: string }

const DEFAULT_MAX_SECONDS = 600

/** En-tête en commentaires : lignes `# Clé : valeur`, suites `#   …` rattachées à la clé précédente. */
export function parseHeader(text: string): Record<string, string> {
  const header: Record<string, string> = {}
  let key: string | null = null
  for (const line of text.split('\n')) {
    if (!line.startsWith('#')) break
    const body = line.replace(/^#\s?/, '')
    const m = /^([A-ZÀ-Ýa-zà-ÿ][\wÀ-ÿ' ]*?)\s*:\s*(.*)$/.exec(body)
    if (m && !/^\s/.test(body)) {
      key = m[1].trim().toLowerCase()
      header[key] = m[2].trim()
    } else if (key && body.trim()) {
      header[key] = `${header[key]}\n${body.trim()}`.trim()
    }
  }
  return header
}

function normalizeHarness(value: string | undefined, file: string): Harness {
  const v = (value ?? '').toLowerCase()
  if (v.startsWith('simul')) return 'simulé'
  if (v.startsWith('r')) return 'réel'
  throw new Error(`${file} : « Harness » doit valoir simulé ou réel (trouvé « ${value ?? ''} »)`)
}

function normalizeLanguage(value: string | undefined, file: string): Language {
  // Les scénarios historiques pilotent l'interface par ses libellés français.
  const language = value ?? 'fr'
  if (language === 'en' || language === 'fr') return language
  throw new Error(`${file} : « Langue » doit valoir en ou fr (trouvé « ${language} »)`)
}

function normalizeExpected(value: string | undefined, file: string): { expected: Expected; note: string } {
  const v = (value ?? '').trim()
  const lower = v.toLowerCase()
  const note = v.replace(/^[^—-]*[—-]\s*/, '').trim()
  if (lower.startsWith('doit passer')) return { expected: 'doit passer', note: '' }
  if (lower.startsWith('échec attendu') || lower.startsWith('echec attendu')) return { expected: 'échec attendu', note: note === v ? '' : note }
  if (lower.startsWith('à vérifier') || lower.startsWith('a verifier')) return { expected: 'à vérifier', note: note === v ? '' : note }
  throw new Error(`${file} : « Statut » doit commencer par « doit passer », « échec attendu » ou « à vérifier » (trouvé « ${v} »)`)
}

export function parseScenario(file: string): Scenario {
  const text = readFileSync(file, 'utf8')
  const header = parseHeader(text)
  const level = basename(dirname(file))
  const levelNum = LEVELS.indexOf(level as (typeof LEVELS)[number]) + 1
  if (levelNum === 0) throw new Error(`${file} : dossier de niveau inconnu « ${level} »`)
  const id = basename(file).replace(/\.ya?ml$/, '')
  const { expected, note } = normalizeExpected(header['statut'], file)
  const max = Number(header['délai max'] ?? DEFAULT_MAX_SECONDS)
  if (!Number.isFinite(max) || max <= 0) throw new Error(`${file} : « Délai max » invalide`)
  const size = header['fenêtre']
  if (size !== undefined) {
    const [width, height] = size.split('x').map(Number)
    if (!/^\d+x\d+$/.test(size) || width < 720 || height < 480 || width > 7680 || height > 4320) {
      throw new Error(`${file} : « Fenêtre » doit aller de 720x480 à 7680x4320`)
    }
  }
  return {
    id,
    file,
    level,
    levelNum,
    title: (header['scénario'] ?? id).replace(/^\S+\s*·\s*/, ''),
    harness: normalizeHarness(header['harness'], file),
    language: normalizeLanguage(header['langue'], file),
    expected,
    expectedNote: note,
    maxSeconds: max,
    header,
  }
}

export function discover(root = E2E_DIR): Scenario[] {
  const out: Scenario[] = []
  for (const level of LEVELS) {
    const dir = join(root, level)
    if (!existsSync(dir)) continue
    for (const name of readdirSync(dir).sort()) {
      if (/\.ya?ml$/.test(name)) out.push(parseScenario(join(dir, name)))
    }
  }
  return out
}

export interface Filters {
  levels?: number[]
  pattern?: string
  harness?: Harness
}

export function filterScenarios(list: Scenario[], f: Filters): Scenario[] {
  const re = f.pattern ? new RegExp(f.pattern, 'i') : null
  return list.filter(
    (s) => (!f.levels?.length || f.levels.includes(s.levelNum)) && (!re || re.test(s.id) || re.test(s.title)) && (!f.harness || s.harness === f.harness),
  )
}

/** Découpe un flow aux lignes `# @hôte: action arg` ; chaque morceau garde l'en-tête Maestro, et les
 *  `runFlow:` relatifs deviennent absolus (le morceau est passé en texte, sans dossier de référence). */
export function splitSegments(text: string, baseDir: string): Segment[] {
  const sep = /^---\s*$/m.exec(text)
  if (!sep) throw new Error('flow sans séparateur « --- » entre l\'en-tête et les commandes')
  const head = text.slice(0, sep.index)
  const body = text.slice(sep.index + sep[0].length)
  const absolute = (chunk: string) =>
    chunk.replace(/^(\s*-?\s*runFlow:\s*)(["']?)([^"'\s]+\.ya?ml)\2\s*$/gm, (_m, pre: string, _q: string, p: string) => `${pre}${JSON.stringify(resolve(baseDir, p))}`)
  const segments: Segment[] = []
  let chunk: string[] = []
  let expectedHost: SessionHost | undefined
  let part = 0
  const flush = () => {
    const joined = chunk.join('\n')
    if (/^\s*-\s/m.test(joined)) {
      part += 1
      segments.push({ kind: 'flow', yaml: `${head.trimEnd()}\n---\n${absolute(joined)}\n`, part, expectedHost })
      expectedHost = undefined
    }
    chunk = []
  }
  for (const line of body.split('\n')) {
    const host = /^#\s*@h[ôo]te\s*:\s*(\S+)\s*(.*)$/.exec(line)
    if (host) {
      flush()
      // Après la seule observation d'une panne, le morceau qui envoie attend
      // une nouvelle lecture du profil dans la connexion rétablie.
      const arg = host[2].trim()
      if (host[1] !== 'verifier-profil') {
        segments.push({ kind: 'host', action: host[1], arg })
      } else if (arg) {
        if (arg !== 'kernel' && arg !== 'bash') throw new Error(`hôte de session inconnu « ${arg} »`)
        if (expectedHost) throw new Error('deux hôtes attendus pour le même morceau')
        expectedHost = arg
      }
    } else {
      chunk.push(line)
    }
  }
  flush()
  if (expectedHost) throw new Error('verifier-profil sans morceau à vérifier')
  return segments
}

export function verdict(expected: Expected, passed: boolean): Verdict {
  if (expected === 'échec attendu') return passed ? 'passé (retirer la marque)' : 'échec attendu'
  return passed ? 'passé' : 'échoué'
}

// ---------- client MCP (stdio, JSON-RPC ligne à ligne) ----------

interface CallResult {
  text: string
  isError: boolean
}

export class Mcp {
  private proc: Subprocess<'pipe', 'pipe', 'inherit'>
  private next = 0
  private pending = new Map<number, (v: { result?: any; error?: any }) => void>()
  private closed = false

  private constructor(artifacts: string) {
    this.proc = spawn(['mcp-app-desktop', '-artifacts', artifacts, '-idle-timeout', '0'], { stdin: 'pipe', stdout: 'pipe', stderr: 'inherit' })
    void this.read()
    void this.proc.exited.then(() => {
      this.closed = true
      for (const done of this.pending.values()) done({ error: { message: 'le serveur mcp-app-desktop s\'est arrêté' } })
      this.pending.clear()
    })
  }

  static async start(artifacts: string): Promise<Mcp> {
    const which = spawnSync(['which', 'mcp-app-desktop'])
    if (which.exitCode !== 0) throw new Error('mcp-app-desktop introuvable dans le PATH (voir e2e/README.md, Prérequis)')
    const mcp = new Mcp(artifacts)
    try {
      await mcp.rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'inser-e2e', version: '1' } }, 30_000)
      mcp.notify('notifications/initialized')
      return mcp
    } catch (e) {
      await mcp.close()
      throw e
    }
  }

  private async read() {
    const decoder = new TextDecoder()
    let buf = ''
    for await (const chunk of this.proc.stdout) {
      buf += decoder.decode(chunk, { stream: true })
      let i: number
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim()
        buf = buf.slice(i + 1)
        if (!line) continue
        let msg: any
        try {
          msg = JSON.parse(line)
        } catch {
          continue
        }
        if (msg.id != null && this.pending.has(msg.id)) {
          this.pending.get(msg.id)!(msg)
          this.pending.delete(msg.id)
        }
      }
    }
  }

  private send(msg: object) {
    this.proc.stdin.write(`${JSON.stringify(msg)}\n`)
    this.proc.stdin.flush()
  }

  private notify(method: string) {
    this.send({ jsonrpc: '2.0', method })
  }

  private rpc(method: string, params: object, timeoutMs: number): Promise<any> {
    if (this.closed) return Promise.reject(new Error('le serveur mcp-app-desktop est arrêté'))
    const id = ++this.next
    return new Promise((resolveCall, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(new Error(`${method} : pas de réponse en ${Math.round(timeoutMs / 1000)} s`))
      }, timeoutMs)
      this.pending.set(id, (msg) => {
        clearTimeout(timer)
        if (msg.error) reject(new Error(msg.error.message ?? JSON.stringify(msg.error)))
        else resolveCall(msg.result)
      })
      this.send({ jsonrpc: '2.0', id, method, params })
    })
  }

  async call(name: string, args: object, timeoutMs = 60_000): Promise<CallResult> {
    const result = await this.rpc('tools/call', { name, arguments: args }, timeoutMs)
    const text = (result?.content ?? [])
      .filter((c: any) => c.type === 'text')
      .map((c: any) => c.text)
      .join('\n')
    return { text, isError: Boolean(result?.isError) }
  }

  close() {
    if (!this.closed) {
      this.closed = true
      this.proc.kill('SIGTERM')
    }
    return this.proc.exited
  }
}

// ---------- exécution ----------

interface SegmentReport {
  kind: 'flow' | 'host' | 'profil'
  label: string
  ok: boolean
  output: string
  seconds: number
}

export interface ScenarioResult {
  id: string
  niveau: string
  harness: Harness
  statutDeclare: Expected
  verdict: Verdict
  cause: string
  secondes: number
  dossier: string
  captures: string[]
  segments: SegmentReport[]
  arretIncertain?: string
}

interface RunContext {
  mcp: Pick<Mcp, 'call'>
  scenario: Scenario
  dataDir: string
  env: Record<string, string>
  session: string | null
  window: number
  appPid: number | null
  artifactDirs: string[]
  clipboard: string | null
  signal: AbortSignal
  deadline: number
  appEnCours: boolean
  stopping?: Promise<void>
  gate: ProfileGate
  reports: SegmentReport[]
}

export function envFor(s: { harness: Harness; header?: Scenario['header'] }, dataDir: string): Record<string, string> {
  // Le noyau RPC 4 ignore TERMORCHARNESS_DATA. Sans son propre dossier, il ouvrirait
  // les sessions et le verrou de l'utilisateur, éventuellement en cours d'utilisation par orcli.
  const root = resolve(dataDir)
  const env: Record<string, string> = {
    // Le serveur hérite du shell. Un scénario réel doit neutraliser un éventuel mock hérité.
    INSER_HARNESS: s.harness === 'simulé' ? 'mock' : '',
    // Racine de la garde d'Inser avant émission. Absente en simulé : format inchangé.
    ...(s.harness === 'réel' ? { INSER_E2E_ROOT: root } : {}),
    INSER_DATA_DIR: join(root, 'inser'),
    TERMORCHARNESS_DATA: join(root, 'harness'),
    ORCHARNESS_KERNEL_DATA: join(root, 'orcharness'),
    ORCHARNESS_BASH_DATA: join(root, 'orcharness-bash'),
  }
  // Activer uniquement les doubles définis ici. Un scénario ne peut pas fournir
  // des variables d'environnement arbitraires ni modifier un lancement réel.
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'guidage') {
    env.INSER_MOCK_ACCOUNTS = 'single'
    env.INSER_MOCK_STEER = 'on'
    env.INSER_MOCK_PLAN_DECISION = '1'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'reglages') {
    // Annonce l’inventaire RPC 4 qui rend les pages de maintenance accessibles.
    env.INSER_MOCK_RPC_PROTOCOL = '4'
    env.INSER_MOCK_PLAN_DECISION = '1'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'comparaison') {
    env.INSER_MOCK_ACCOUNTS = 'single'
    env.INSER_COMPARISON_DOUBLE = 'fixture'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'taches') {
    env.INSER_MOCK_ACCOUNTS = 'single'
    env.INSER_MOCK_TICKETS = 'us35'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'revue-github') {
    env.INSER_MOCK_FORGE = 'review'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'appareils') {
    env.INSER_PAIR_RECIPE = 'mob02'
  }
  if (s.header?.['fenêtre']) env.INSER_AUTOMATION_WINDOW_SIZE = s.header['fenêtre']
  return env
}

// ---------- profil réellement ouvert par le harness (commande harness_test_profile) ----------

export type HarnessFamily = 'kernel' | 'bash' | 'legacy'
export type ReadyProfile = {
  state: 'ready'
  family: HarnessFamily
  dataDir: string | null
  rpcProtocol: 4 | 2 | 1 | null
  epoch: number
  fallback: boolean
}
export type TestProfile = { state: 'pending' } | { state: 'failed'; reason: string } | ReadyProfile

/** Dossier propre à chaque famille, dans l'environnement rendu par `envFor`. */
const FAMILY_DIR: Record<HarnessFamily, string> = {
  kernel: 'ORCHARNESS_KERNEL_DATA',
  bash: 'ORCHARNESS_BASH_DATA',
  legacy: 'TERMORCHARNESS_DATA',
}
const OTHER_DIRS: Record<string, string> = { ...FAMILY_DIR, inser: 'INSER_DATA_DIR' }

/** Attente totale (bornée en plus par le temps restant du scénario), pas entre deux lectures,
 *  délai d'une lecture. Modifiable par les tests seulement. */
export const PROFILE_WAIT = { totalMs: 60_000, pollMs: 250, callMs: 10_000 }

function sameKeys(o: object, keys: string[]) {
  const own = Object.keys(o).sort()
  return own.length === keys.length && [...keys].sort().every((k, i) => k === own[i])
}

/** Lit le texte de `invoke harness_test_profile`. Tout autre format est refusé. */
export function parseTestProfile(text: string): TestProfile {
  const bad = () => new Error("format de profil inconnu")
  let parsed: unknown
  try {
    // Le pont stdio préfixe la réponse par le nom de la commande et sa durée.
    const payload = text.trim().replace(/^harness_test_profile → \(\d+(?:\.\d+)?(?:ms|s)\)\r?\n/, '')
    parsed = JSON.parse(payload)
  } catch {
    throw bad()
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw bad()
  const v: Record<string, unknown> = Object.fromEntries(Object.entries(parsed))
  if (v.state === 'pending' && sameKeys(v, ['state'])) return { state: 'pending' }
  if (v.state === 'failed' && sameKeys(v, ['state', 'reason']) && typeof v.reason === 'string') return { state: 'failed', reason: v.reason }
  if (
    v.state === 'ready' &&
    sameKeys(v, ['state', 'family', 'dataDir', 'rpcProtocol', 'epoch', 'fallback']) &&
    (v.family === 'kernel' || v.family === 'bash' || v.family === 'legacy') &&
    (v.dataDir === null || typeof v.dataDir === 'string') &&
    (v.rpcProtocol === 4 || v.rpcProtocol === 2 || v.rpcProtocol === 1 || v.rpcProtocol === null) &&
    typeof v.epoch === 'number' && Number.isSafeInteger(v.epoch) && v.epoch >= 0 &&
    typeof v.fallback === 'boolean'
  ) {
    return { state: 'ready', family: v.family, dataDir: v.dataDir, rpcProtocol: v.rpcProtocol, epoch: v.epoch, fallback: v.fallback }
  }
  throw bad()
}

function real(path: string): string | null {
  try {
    return realpathSync(path)
  } catch {
    return null
  }
}

function under(path: string, root: string) {
  return path.startsWith(root.endsWith(sep) ? root : `${root}${sep}`)
}

/** Le dossier annoncé doit être, après résolution physique, celui de la famille active et rester
 *  sous la racine du scénario. L'erreur donne la famille, l'attendu et le chemin reçu. */
export function checkProfilePath(p: ReadyProfile, env: Record<string, string>): { family: HarnessFamily; expected: string; received: string; note: string } {
  const expected = env[FAMILY_DIR[p.family]]
  const root = env.INSER_E2E_ROOT
  const label = `${p.family}${p.fallback ? ' (repli Bash → Kernel)' : ''}`
  const fail = (why: string) => new Error(`profil ${label} : ${why} · attendu ${expected} · reçu ${p.dataDir ?? 'aucun chemin'}`)
  if (!root || !expected) throw fail('racine du scénario inconnue')
  if (p.fallback && p.family !== 'kernel') throw fail('repli annoncé sans famille Kernel')
  if (p.family === 'legacy' ? p.rpcProtocol !== 1 && p.rpcProtocol !== 2 : p.rpcProtocol !== 4) {
    throw fail('protocole RPC inconnu ou incompatible avec la famille')
  }
  if (p.dataDir === null) throw fail('chemin indéterminé, le harness n’annonce aucun dataDir')
  if (!isAbsolute(p.dataDir)) throw fail('chemin relatif')
  const realRoot = real(root)
  if (!realRoot) throw fail(`racine du scénario introuvable (${root})`)
  const received = real(p.dataDir)
  if (!received) throw fail('chemin introuvable')
  if (!statSync(received, { throwIfNoEntry: false })?.isDirectory()) throw fail('le chemin reçu ne désigne pas un dossier')
  if (received === realRoot) throw fail('racine du scénario, pas celui de la famille active')
  if (!under(received, realRoot)) {
    throw fail(under(resolve(p.dataDir), resolve(root)) || under(resolve(p.dataDir), realRoot) ? `lien sortant vers ${received}` : 'dossier extérieur au scénario')
  }
  // Avant l'égalité : un dossier attendu relié à celui d'une autre famille partagerait son verrou.
  for (const [name, key] of Object.entries(OTHER_DIRS)) {
    if (name !== p.family && real(env[key]) === received) throw fail(`autre profil du scénario (${name})`)
  }
  const realExpected = real(expected)
  if (realExpected !== received || received !== join(realRoot, basename(expected))) {
    if (realExpected && !under(realExpected, realRoot)) throw fail(`lien sortant du profil attendu vers ${realExpected}`)
    throw fail('dossier qui n’est pas celui de la famille active')
  }
  return { family: p.family, expected, received: p.dataDir, note: p.fallback ? 'repli Bash → Kernel' : '' }
}

export type GateDecision = 'autorisé' | 'attendre' | 'sans autorisation'

/** Ce qui peut autoriser le prochain morceau d'une instance. Une relance remet tout à zéro ;
 *  un redémarrage provoqué du daemon rend l'époque observée caduque ; le morceau qui suit une
 *  panne provoquée l'observe sans autorisation (la garde d'Inser bloque tout envoi). */
export class ProfileGate {
  session: string | null = null
  epoch: number | null = null
  family: HarnessFamily | null = null
  previousFamily: HarnessFamily | null = null
  stale: number | null = null
  private lenient = false

  begin(session: string | null) {
    if (this.family) this.previousFamily = this.family
    this.session = session
    this.epoch = null
    this.family = null
    this.stale = null
    this.lenient = false
  }

  disrupt(kind: 'redémarrage' | 'gel') {
    this.lenient = true
    if (kind === 'redémarrage' && this.epoch !== null) this.stale = Math.max(this.stale ?? -1, this.epoch)
  }

  takeLenient() {
    const lenient = this.lenient
    this.lenient = false
    return lenient
  }

  decide(session: string, p: TestProfile, lenient: boolean): GateDecision {
    if (session !== this.session) throw new Error(`réponse d’une autre session (${session}, attendu ${this.session})`)
    if (p.state === 'pending') return lenient ? 'sans autorisation' : 'attendre'
    if (p.state === 'failed') {
      if (lenient) return 'sans autorisation'
      throw new Error(`harness en échec : ${p.reason}`)
    }
    if (this.epoch !== null && p.epoch < this.epoch) throw new Error(`époque en recul (${p.epoch} après ${this.epoch})`)
    if (this.epoch === p.epoch && this.family !== null && this.family !== p.family) {
      throw new Error(`famille ${this.family} → ${p.family} sans nouvelle connexion (époque ${p.epoch})`)
    }
    if (this.stale !== null && p.epoch <= this.stale) return lenient ? 'sans autorisation' : 'attendre'
    this.stale = null
    this.epoch = p.epoch
    this.family = p.family
    return 'autorisé'
  }
}

function describeProfile(p: ReadyProfile) {
  return `${p.family} · RPC ${p.rpcProtocol ?? '?'} · époque ${p.epoch} · ${p.dataDir}`
}

/** Pendant une panne provoquée, seuls les constats et le bouton de relance sont admis. */
export function observesDisruption(yaml: string): boolean {
  const documents: unknown = YAML.parse(yaml)
  if (!Array.isArray(documents) || documents.length !== 2 || !Array.isArray(documents[1])) return false
  return documents[1].length > 0 && documents[1].every((step: unknown) => {
    if (!step || typeof step !== 'object' || Object.keys(step).length !== 1) return false
    const [key, value] = Object.entries(step)[0]
    if (key === 'tapOn') {
      return value?.role === 'button' && value.text === 'Relancer' && value.optional === true &&
        sameKeys(value, ['role', 'text', 'optional'])
    }
    return key === 'extendedWaitUntil' || key === 'takeScreenshot' || key === 'assertVisible' || key === 'assertNotVisible'
  })
}

/** Avant chaque morceau d'un scénario réel : lit le profil de l'instance courante. Rien n'est
 *  envoyé si la lecture échoue, si le chemin est faux, si le délai expire ou si on annule. */
async function verifyProfile(ctx: RunContext, yaml: string, expectedHost?: SessionHost) {
  if (ctx.scenario.harness !== 'réel') {
    if (expectedHost) throw new Error('la vérification de l’hôte exige un harness réel')
    return
  }
  const t0 = performance.now()
  const session = ctx.session
  const lenient = ctx.gate.takeLenient() && !expectedHost && observesDisruption(yaml)
  const end = performance.now() + Math.min(PROFILE_WAIT.totalMs, remaining(ctx))
  const lines: string[] = []
  const report = (ok: boolean, output: string) =>
    ctx.reports.push({ kind: 'profil', label: 'profil du harness', ok, output, seconds: (performance.now() - t0) / 1000 })
  let last = 'aucune réponse'
  const timeout = () => new Error(`délai de contrôle du profil dépassé · profil du harness non confirmé en ${PROFILE_WAIT.totalMs / 1000} s (dernier état : ${last}) · attendu sous ${ctx.env.INSER_E2E_ROOT}`)
  try {
    if (!session) throw new Error('aucune session lancée')
    for (;;) {
      const left = Math.min(Math.ceil(end - performance.now()), remaining(ctx))
      if (left <= 0) throw timeout()
      const wait = Math.min(PROFILE_WAIT.callMs, left)
      let res: CallResult
      try {
        res = await ctx.mcp.call('invoke', { session, command: 'harness_test_profile', args: {}, timeout_ms: wait }, wait)
      } catch (e) {
        throw new Error(`réponse absente · ${e instanceof Error ? e.message : e}`)
      }
      // Une réponse arrivée après annulation ou relance n'autorise rien.
      ctx.signal.throwIfAborted()
      if (ctx.session !== session) throw new Error(`session changée pendant la lecture (${session} → ${ctx.session})`)
      if (performance.now() >= end) throw timeout()
      if (res.isError) throw new Error(`réponse absente · ${res.text.slice(0, 300)}`)
      const p = parseTestProfile(res.text)
      if (p.state === 'ready') checkProfilePath(p, ctx.env)
      const before = ctx.gate.family ?? ctx.gate.previousFamily
      const decision = ctx.gate.decide(session, p, lenient)
      if (decision === 'autorisé' && p.state === 'ready') {
        if (expectedHost && (p.family !== expectedHost || p.fallback)) {
          throw new Error(`hôte attendu ${expectedHost}, reçu ${p.family}${p.fallback ? ' par repli' : ''}`)
        }
        lines.push(describeProfile(p))
        if (p.fallback) lines.push('repli Bash → Kernel')
        if (before && before !== p.family) lines.push(`famille ${before} → ${p.family}`)
        report(true, lines.join('\n'))
        return
      }
      if (decision === 'sans autorisation') {
        const état = p.state === 'ready' ? `ancienne connexion (époque ${p.epoch})` : p.state === 'failed' ? `échec : ${p.reason}` : 'pending'
        report(true, `après une panne provoquée : ${état}, observation de la panne, aucun envoi`)
        return
      }
      last = p.state === 'ready' ? `ancienne connexion (époque ${p.epoch})` : p.state
      await pause(Math.max(1, Math.min(PROFILE_WAIT.pollMs, end - performance.now())), undefined, { signal: ctx.signal })
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    report(false, msg)
    throw new Error(`profil du harness · ${msg}`)
  }
}

/** Prépare uniquement le profil temporaire d'un nouveau scénario, jamais une relance. */
export function seedLanguage(inserDir: string, language: Language) {
  // Un test en anglais doit détecter une régression de la valeur par défaut de l'app.
  if (language === 'en') return
  const roaming = join(inserDir, 'roaming')
  mkdirSync(roaming, { recursive: true })
  try {
    writeFileSync(join(roaming, 'appearance.json'), JSON.stringify({ version: 3, language }), { flag: 'wx' })
  } catch (e) {
    if (!(e instanceof Error && 'code' in e && e.code === 'EEXIST')) throw e
  }
}

/** `Projet : git` : un dépôt d'un commit dans le dossier du scénario, connu d'Inser au lancement. */
export function seedProject(dataDir: string, inserDir: string): string {
  const repo = join(realpathSync(dataDir), 'projet', 'app')
  mkdirSync(repo, { recursive: true })
  writeFileSync(join(repo, 'LISEZMOI.md'), 'Projet de recette.\n')
  const identity = ['-c', 'user.name=Recette', '-c', 'user.email=recette@example.invalid', '-c', 'commit.gpgsign=false']
  for (const args of [['init', '-q', '-b', 'main'], ['add', '.'], [...identity, 'commit', '-qm', 'Projet de recette']]) {
    const r = spawnSync(['git', '-C', repo, ...args], { env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null' } })
    if (r.exitCode !== 0) throw new Error(`git ${args[0]} : ${r.stderr.toString().trim()}`)
  }
  const agents = join(inserDir, 'roaming', 'agents')
  mkdirSync(agents, { recursive: true })
  writeFileSync(join(agents, 'inser.agents.projects.json'), JSON.stringify([repo]), { flag: 'wx' })
  return repo
}

/** « chemin » doit exister, « !chemin » non ; les deux dans le dossier du projet de recette. */
export function checkProjectFile(dataDir: string, arg: string): string {
  const absent = arg.startsWith('!')
  const name = absent ? arg.slice(1).trim() : arg
  const root = join(realpathSync(dataDir), 'projet')
  const path = resolve(root, name)
  if (!name || !path.startsWith(root + sep)) throw new Error(`chemin hors du projet de recette : « ${arg} »`)
  if (existsSync(path) === absent) throw new Error(`${name} ${absent ? 'ne devrait pas exister' : 'introuvable'} dans ${root}`)
  return `${name} ${absent ? 'absent' : 'présent'}`
}

function remaining(ctx: RunContext): number {
  ctx.signal.throwIfAborted()
  const ms = Math.ceil(ctx.deadline - performance.now())
  if (ms <= 0) throw new Error('délai max du scénario dépassé')
  return ms
}

async function launch(ctx: RunContext) {
  const timeout = Math.min(150_000, remaining(ctx))
  if (ctx.appEnCours) throw new Error("arrêt de l'app précédente non confirmé")
  ctx.appEnCours = true
  ctx.stopping = undefined
  const res = await ctx.mcp.call(
    'launch',
    { target: BINARY, args: ['--agents'], framework: 'gpui', env: ctx.env, name: ctx.scenario.id, startup_timeout_ms: 120_000 },
    timeout,
  )
  if (res.isError) throw new Error(`lancement de l'app : ${res.text}`)
  ctx.session = /as session (\S+?) \(/.exec(res.text)?.[1] ?? null
  ctx.window = 0
  ctx.appPid = Number(/pid (\d+)/.exec(res.text)?.[1] ?? 0) || null
  // Nouvelle instance : rien de l'ancienne connexion ne peut autoriser un envoi.
  ctx.gate.begin(ctx.session)
  if (!ctx.session) throw new Error(`lancement de l'app : session introuvable dans « ${res.text.slice(0, 200)} »`)
}

async function stopSession(ctx: RunContext) {
  if (ctx.stopping) return ctx.stopping
  if (!ctx.session) return
  const session = ctx.session
  ctx.stopping = ctx.mcp.call('stop', { session, keep_artifacts: true }, 60_000).then((res) => {
    if (res.isError || !res.text.startsWith(`session ${session} closed`)) {
      throw new Error(res.text || `fermeture de ${session} non confirmée`)
    }
    ctx.session = null
    ctx.appPid = null
    ctx.appEnCours = false
    const dir = /artifacts kept in (.+?) \(/.exec(res.text)?.[1]
    if (dir) ctx.artifactDirs.push(dir)
  })
  return ctx.stopping
}

/** Un paquet de développement peut être commun à plusieurs apps. Seul le PID rendu par
 *  launch, avec le bon exécutable et un noyau directement enfant, établit la filiation. */
export function harnessPids(appPid: number | null, withChildren: boolean, processes: string): number[] {
  if (!appPid) return []
  const rows = processes.split('\n').flatMap((line) => {
    const m = /^\s*(\d+)\s+(\d+)\s+(.+)$/.exec(line)
    return m ? [{ pid: Number(m[1]), parent: Number(m[2]), path: m[3] }] : []
  })
  if (!rows.some((p) => p.pid === appPid && p.path === BINARY)) return []
  const daemons = new Set(['orcharness-kerneld', 'termorcharnessd', 'codeharnessd'])
  const pids = new Set(rows.filter((p) => p.parent === appPid && daemons.has(basename(p.path))).map((p) => p.pid))
  if (withChildren) {
    for (const pid of pids) {
      for (const p of rows) if (p.parent === pid) pids.add(p.pid)
    }
  }
  return [...pids]
}

function signalHarness(ctx: RunContext, signal: string, withChildren: boolean): string {
  const ps = spawnSync(['ps', '-ax', '-o', 'pid=,ppid=,comm='])
  if (ps.exitCode !== 0) throw new Error(`lecture des processus impossible · ${ps.stderr.toString().trim()}`)
  const pids = harnessPids(ctx.appPid, withChildren, ps.stdout.toString())
  if (!pids.length) throw new Error(`aucun noyau isolé trouvé pour ${ctx.session} (scénario en harness simulé ?)`)
  const result = spawnSync(['kill', `-${signal}`, ...pids.map(String)])
  if (result.exitCode !== 0) throw new Error(`${signal} · ${result.stderr.toString().trim()}`)
  return `${signal} → ${pids.join(', ')}`
}

function saveClipboard(ctx: RunContext) {
  if (ctx.clipboard !== null) return
  const read = spawnSync(['pbpaste'])
  if (read.exitCode !== 0) throw new Error('impossible de sauvegarder le texte du presse-papiers')
  ctx.clipboard = read.stdout.toString()
}

function copyText(text: string) {
  const write = spawnSync(['pbcopy'], { stdin: Buffer.from(text) })
  if (write.exitCode !== 0) throw new Error('écriture du presse-papiers impossible')
}

export function restoreClipboard(ctx: { clipboard: string | null }) {
  if (ctx.clipboard === null) return
  copyText(ctx.clipboard)
  ctx.clipboard = null
}

async function hostAction(ctx: RunContext, action: string, arg: string): Promise<string> {
  switch (action) {
    case 'fenêtre': {
      if (!/^(0|[1-9]\d*)$/.test(arg) || !Number.isSafeInteger(Number(arg))) {
        throw new Error(`index de fenêtre invalide « ${arg} », entier attendu à partir de 0`)
      }
      ctx.window = Number(arg)
      return `fenêtre ${ctx.window}`
    }
    case 'presse-papiers': {
      saveClipboard(ctx)
      copyText(arg.replace(/\\n/g, '\n'))
      return `presse-papiers = ${JSON.stringify(arg)}`
    }
    case 'presse-papiers-fichier': {
      const path = resolve(E2E_DIR, arg)
      if (!existsSync(path)) throw new Error(`fichier introuvable : ${path}`)
      saveClipboard(ctx)
      const r = spawnSync(['osascript', '-e', `set the clipboard to (POSIX file ${JSON.stringify(path)})`])
      if (r.exitCode !== 0) throw new Error(`osascript : ${r.stderr.toString().trim()}`)
      return `presse-papiers = fichier ${path}`
    }
    case 'verifier-fichier':
      return checkProjectFile(ctx.dataDir, arg)
    case 'pause': {
      const ms = Number(arg || 1000)
      await pause(ms, undefined, { signal: ctx.signal })
      return `pause ${ms} ms`
    }
    // Marquer avant le signal : même partiel, il rend l'époque observée caduque.
    case 'tuer-harness':
      ctx.gate.disrupt('redémarrage')
      return signalHarness(ctx, 'KILL', false)
    case 'arreter-harness':
      ctx.gate.disrupt('redémarrage')
      return signalHarness(ctx, 'TERM', false)
    case 'geler-harness':
      ctx.gate.disrupt('gel')
      return signalHarness(ctx, 'STOP', true)
    case 'degeler-harness':
      return signalHarness(ctx, 'CONT', true)
    case 'relancer-app': {
      ctx.gate.disrupt('redémarrage')
      await stopSession(ctx)
      await launch(ctx)
      return `app relancée (session ${ctx.session})`
    }
    default:
      throw new Error(`action d'hôte inconnue « ${action} »`)
  }
}

function firstFailure(output: string): string {
  const line = output.split('\n').find((l) => l.startsWith('✗'))
  return (line ?? output.split('\n')[0] ?? '').slice(0, 400)
}

export async function runScenario(
  mcp: Pick<Mcp, 'call'>, s: Scenario, outDir: string, keepData: boolean, signal: AbortSignal,
): Promise<ScenarioResult> {
  const started = performance.now()
  const dataDir = mkdtempSync(join(tmpdir(), `inser-e2e-${s.id.split('-')[0]}-`))
  const budget = s.maxSeconds * 1000 + 180_000
  const reports: SegmentReport[] = []
  const ctx: RunContext = {
    mcp, scenario: s, dataDir, env: envFor(s, dataDir), session: null, window: 0, appPid: null, artifactDirs: [], clipboard: null,
    deadline: started + budget, signal: AbortSignal.any([signal, AbortSignal.timeout(budget)]), appEnCours: false,
    gate: new ProfileGate(), reports,
  }
  let passed = false
  let cause = ''
  let toolError = false
  const dir = join(outDir, s.level, s.id)
  mkdirSync(dir, { recursive: true })

  const body = async () => {
    seedLanguage(ctx.env.INSER_DATA_DIR, s.language)
    if (s.header?.['projet'] === 'git') seedProject(ctx.dataDir, ctx.env.INSER_DATA_DIR)
    if (s.harness === 'simulé' && ctx.env.INSER_COMPARISON_DOUBLE === 'fixture') {
      const agents = join(ctx.env.INSER_DATA_DIR, 'roaming', 'agents')
      mkdirSync(agents, { recursive: true })
      writeFileSync(join(agents, 'inser.agents.projects.json'), JSON.stringify(['C:/Projets/inser']), { flag: 'wx' })
    }
    await launch(ctx)
    for (const seg of splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file))) {
      remaining(ctx)
      const t0 = performance.now()
      if (seg.kind === 'host') {
        try {
          const out = await hostAction(ctx, seg.action, seg.arg)
          reports.push({ kind: 'host', label: `@hôte ${seg.action}`, ok: true, output: out, seconds: (performance.now() - t0) / 1000 })
        } catch (e) {
          const msg = e instanceof Error ? e.message : String(e)
          reports.push({ kind: 'host', label: `@hôte ${seg.action}`, ok: false, output: msg, seconds: (performance.now() - t0) / 1000 })
          cause = `action d'hôte ${seg.action} : ${msg}`
          return
        }
        continue
      }
      // `runFlow:` n'est résolu que pour un flow chargé d'un fichier : chaque morceau est écrit
      // dans le dossier du résultat (il y sert aussi de trace de ce qui a été joué).
      const segFile = join(dir, `partie-${seg.part}.yaml`)
      writeFileSync(segFile, seg.yaml)
      // Scénario réel : profil de l'instance courante relu juste avant le morceau. Le calcul du
      // délai ci-dessous relève aussi une annulation survenue pendant la lecture.
      await verifyProfile(ctx, seg.yaml, seg.expectedHost)
      const res = await mcp.call('run_flow', { session: ctx.session, window: ctx.window, file: segFile }, Math.min(s.maxSeconds * 1000, remaining(ctx)))
      const ok = !res.isError && /: PASSED in /.test(res.text)
      reports.push({ kind: 'flow', label: `flow partie ${seg.part}`, ok, output: res.text, seconds: (performance.now() - t0) / 1000 })
      if (!ok) {
        cause = firstFailure(res.text)
        // Pas de tableau d'étapes : le flow n'a pas tourné (syntaxe, session) — défaut de l'outillage.
        if (!/: FAILED in /.test(res.text)) throw new Error(`flow non joué : ${cause}`)
        return
      }
    }
    remaining(ctx)
    passed = true
  }

  try {
    // Une expiration ne doit pas laisser une ancienne promesse relancer l'app après le nettoyage.
    await body()
  } catch (e) {
    toolError = true
    cause = e instanceof Error ? e.message : String(e)
  } finally {
    try {
      restoreClipboard(ctx)
    } catch (e) {
      toolError = true
      cause = [cause, `restauration du presse-papiers · ${e instanceof Error ? e.message : e}`].filter(Boolean).join(' · ')
    }
    try {
      if (ctx.session && !ctx.stopping && !ctx.signal.aborted) {
        await mcp.call('screenshot', { session: ctx.session, window: ctx.window, save: true, format: 'png', name: 'fin.png' }, 30_000).catch(() => undefined)
        const logs = await mcp.call('logs', { session: ctx.session, last: 400 }, 30_000).catch(() => null)
        if (logs) writeFileSync(join(dir, 'journal-app.txt'), logs.text)
      }
    } finally {
      await stopSession(ctx).catch((e) => {
        cause = [cause, `arrêt de l'app · ${e instanceof Error ? e.message : e}`].filter(Boolean).join(' · ')
      })
    }
    if (ctx.appEnCours) {
      toolError = true
      cause = [cause, `fermeture non confirmée, campagne interrompue, données conservées dans ${dataDir}`].filter(Boolean).join(' · ')
    }
    for (const art of ctx.artifactDirs) {
      if (!existsSync(art)) continue
      cpSync(art, join(dir, basename(art)), { recursive: true })
      rmSync(art, { recursive: true, force: true })
    }
    if (!keepData && !ctx.appEnCours) removeDataDir(dataDir)
  }

  writeFileSync(join(dir, 'deroulement.txt'), reports.map((r) => `== ${r.label} (${r.ok ? 'ok' : 'ÉCHEC'}, ${r.seconds.toFixed(1)} s)\n${r.output}\n`).join('\n'))
  const captures = listFiles(dir).filter((f) => f.endsWith('.png')).map((f) => relative(outDir, f))
  return {
    id: s.id,
    niveau: s.level,
    harness: s.harness,
    statutDeclare: s.expected,
    verdict: toolError ? 'erreur du lanceur' : verdict(s.expected, passed),
    cause,
    ...(ctx.appEnCours ? { arretIncertain: dataDir } : {}),
    secondes: Math.round((performance.now() - started) / 100) / 10,
    dossier: relative(outDir, dir),
    captures,
    segments: reports,
  }
}

/** Le harness rend son environnement Python en lecture seule : on rend tout inscriptible avant de
 *  supprimer. Un échec n'arrête pas la campagne, il est signalé avec le chemin à effacer. */
export function removeDataDir(dir: string) {
  try {
    rmSync(dir, { recursive: true, force: true })
  } catch {
    spawnSync(['chmod', '-R', 'u+w', dir])
    try {
      rmSync(dir, { recursive: true, force: true })
    } catch (e) {
      console.error(`\n    données non supprimées (${e instanceof Error ? e.message : e}) : ${dir}`)
    }
  }
}

function listFiles(dir: string): string[] {
  if (!existsSync(dir)) return []
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? listFiles(join(dir, e.name)) : [join(dir, e.name)]))
}

export function summaryMarkdown(results: ScenarioResult[], when: string): string {
  const rows = results.map(
    (r) => `| ${r.id} | ${r.harness} | ${r.statutDeclare} | **${r.verdict}** | ${r.secondes} s | ${r.cause.replace(/\|/g, '\\|').replace(/\n/g, ' ') || '—'} | ${r.captures[0] ?? '—'} |`,
  )
  const count = (v: Verdict) => results.filter((r) => r.verdict === v).length
  return [
    `# Résultats e2e du ${when}`,
    '',
    `Passés : ${count('passé')} · échoués : ${count('échoué')} · échecs attendus : ${count('échec attendu')} · à démarquer : ${count('passé (retirer la marque)')} · erreurs du lanceur : ${count('erreur du lanceur')}`,
    '',
    '| Scénario | Harness | Statut déclaré | Verdict | Durée | Cause | Capture |',
    '|---|---|---|---|---|---|---|',
    ...rows,
    '',
  ].join('\n')
}

// ---------- ligne de commande ----------

interface Options extends Filters {
  command: string
  language?: Language
  build: boolean
  keepData: boolean
  results: string
}

export function parseArgs(argv: string[]): Options {
  const opts: Options = { command: argv[0] ?? 'aide', build: true, keepData: false, results: join(E2E_DIR, 'results') }
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i]
    const value = () => {
      const v = argv[++i]
      if (v === undefined) throw new Error(`${a} attend une valeur`)
      return v
    }
    if (a === '--niveau') {
      opts.levels = value()
        .split(',')
        .map((v) => {
          const n = Number(v) || LEVELS.findIndex((l) => l.includes(v)) + 1
          if (!n || n > LEVELS.length) throw new Error(`niveau inconnu « ${v} »`)
          return n
        })
    } else if (a === '--filtre') opts.pattern = value()
    else if (a === '--harness') opts.harness = normalizeHarness(value(), '--harness')
    else if (a === '--langue' && opts.command === 'prepare') opts.language = normalizeLanguage(value(), '--langue')
    else if (a === '--sans-build') opts.build = false
    else if (a === '--garder-donnees') opts.keepData = true
    else if (a === '--resultats') opts.results = resolve(value())
    else throw new Error(`option inconnue « ${a} »`)
  }
  return opts
}

const HELP = `Usage :
  bun e2e/run.ts liste   [--niveau 1,2] [--filtre motif] [--harness simulé|réel]
  bun e2e/run.ts prepare [--harness simulé|réel] [--langue en|fr]
  bun e2e/run.ts lance   [--niveau …] [--filtre …] [--harness …] [--sans-build] [--garder-donnees] [--resultats dossier]`

function build() {
  console.log('Compilation de inser-app (feature automation) dans target/e2e…')
  const r = spawnSync(['cargo', 'build', '-p', 'inser-app', '--features', 'automation'], {
    cwd: REPO,
    env: { ...process.env, CARGO_TARGET_DIR: join(REPO, 'target/e2e') },
    stdout: 'inherit',
    stderr: 'inherit',
  })
  if (r.exitCode !== 0) throw new Error('la compilation a échoué')
}

async function main(argv: string[]) {
  const opts = parseArgs(argv)
  if (opts.command === 'aide' || opts.command === '--help' || opts.command === '-h') {
    console.log(HELP)
    return 0
  }
  if (opts.command === 'liste') {
    const list = filterScenarios(discover(), opts)
    for (const s of list) console.log(`${s.id.padEnd(48)} ${s.harness.padEnd(7)} ${s.expected.padEnd(14)} ${relative(REPO, s.file)}`)
    console.log(`\n${list.length} scénario(s)`)
    return 0
  }
  if (opts.command === 'prepare') {
    const harness = opts.harness ?? 'simulé'
    const dataDir = mkdtempSync(join(tmpdir(), 'inser-e2e-manuel-'))
    const env = envFor({ harness }, dataDir)
    seedLanguage(env.INSER_DATA_DIR, opts.language ?? 'fr')
    console.log(`Dossiers isolés : ${dataDir}  (à supprimer après usage)\n`)
    console.log('Appel MCP mcp-app-desktop `launch` à faire par l\'agent :')
    console.log(JSON.stringify({ target: BINARY, args: ['--agents'], framework: 'gpui', env, name: `e2e-manuel-${harness}` }, null, 2))
    if (harness === 'réel') {
      console.log('\nAvant le premier `run_flow`, puis après chaque relance ou panne du harness, appeler `invoke` :')
      console.log(JSON.stringify({ session: '<session>', command: 'harness_test_profile', args: {}, timeout_ms: PROFILE_WAIT.callMs }))
      console.log('Ne rien envoyer tant que la réponse n\'est pas {"state":"ready",…} avec un dataDir qui, après résolution, est :')
      for (const [family, key] of Object.entries(FAMILY_DIR)) console.log(`  ${family.padEnd(6)} ${env[key]}`)
      console.log('(repli Bash → Kernel : fallback=true et dossier kernel). Tout autre chemin, lien sortant ou format : arrêter.')
    }
    console.log('\nPuis `run_flow` avec `file` = chemin absolu du scénario (un morceau par ligne `# @hôte:`), voir e2e/README.md.')
    if (!existsSync(BINARY)) console.log(`\nAttention : ${BINARY} n'existe pas encore (bun e2e/run.ts lance la compile, ou cargo build, voir README).`)
    return 0
  }
  if (opts.command !== 'lance') throw new Error(`commande inconnue « ${opts.command} »\n${HELP}`)

  const list = filterScenarios(discover(), opts)
  if (!list.length) throw new Error('aucun scénario ne correspond aux filtres')
  if (opts.build) build()
  if (!existsSync(BINARY)) throw new Error(`${BINARY} introuvable : compiler d'abord (sans --sans-build)`)

  const when = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
  const outDir = join(opts.results, when)
  mkdirSync(outDir, { recursive: true })
  const mcp = await Mcp.start(join(outDir, '.artefacts'))
  const campaign = new AbortController()
  const interrupt = () => {
    if (campaign.signal.aborted) return
    campaign.abort()
    console.error('\nInterruption : fermeture du serveur MCP (et de l\'app qu\'il a lancée)…')
    void mcp.close()
  }
  process.on('SIGINT', interrupt)
  process.on('SIGTERM', interrupt)

  const results: ScenarioResult[] = []
  try {
    for (const s of list) {
      if (campaign.signal.aborted) break
      process.stdout.write(`▶ ${s.id} (${s.harness}, ${s.expected}) … `)
      const r = await runScenario(mcp, s, outDir, opts.keepData, campaign.signal)
      results.push(r)
      console.log(`${r.verdict} en ${r.secondes} s${r.cause ? `\n    ${r.cause}` : ''}`)
      writeFileSync(join(outDir, 'resultats.json'), JSON.stringify(results, null, 2))
      writeFileSync(join(outDir, 'resume.md'), summaryMarkdown(results, when))
      if (r.arretIncertain) break
    }
  } finally {
    await mcp.close()
    process.off('SIGINT', interrupt)
    process.off('SIGTERM', interrupt)
    if (!results.some((r) => r.arretIncertain)) rmSync(join(outDir, '.artefacts'), { recursive: true, force: true })
  }
  console.log(`\nRésultats : ${relative(REPO, join(outDir, 'resume.md'))}`)
  return campaign.signal.aborted || results.some((r) => r.verdict === 'échoué' || r.verdict === 'erreur du lanceur') ? 1 : 0
}

if (import.meta.main) {
  main(process.argv.slice(2))
    .then((code) => process.exit(code))
    .catch((e) => {
      console.error(e instanceof Error ? e.message : e)
      process.exit(2)
    })
}
