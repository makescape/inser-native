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
import { Database } from 'bun:sqlite'
import { checkRename, checkReview, checkReviewDraft, editReview, renameForBash, seedRename, seedReview } from './review'
import { checkFresh } from './fresh-context'
import { checkManaged } from './managed-worktree'
import { createHash } from 'node:crypto'
import {
  closeSync, constants, cpSync, existsSync, fstatSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync,
  fsyncSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync, writeSync,
} from 'node:fs'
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

type LaunchTarget = { id?: string; harness: Harness; header?: Scenario['header'] }

function realReview(s: LaunchTarget) {
  return s.id === 'D32-revue-multi-fichiers' && s.header?.projet === 'git' && s.harness === 'réel'
}

function renameFixture(s: LaunchTarget) {
  if (s.header?.projet !== 'git' || s.harness !== 'réel') return
  if (s.id === 'D57-renommage-kernel') return 'D57' as const
  if (s.id === 'D58-renommage-bash') return 'D58' as const
}

function realImport(s: LaunchTarget) {
  return (s.id === 'D44-import-historique-reel' || s.id === 'D60-derniers-echanges' || s.id === 'D62-conflits-import')
    && s.header?.projet === 'historique' && s.harness === 'réel'
}

/** `Aperçu : moteur` : Chromium vient de la machine, jamais du scénario. Sans lui, rien ne se lance. */
export function appArgs(s: Pick<LaunchTarget, 'header'>, engine = process.env.INSER_TEST_CHROME): string[] {
  if (s.header?.['aperçu'] !== 'moteur') return ['--agents']
  if (!engine || !isAbsolute(engine) || !existsSync(engine)) {
    throw new Error('« Aperçu : moteur » demande INSER_TEST_CHROME, le chemin absolu de chrome-headless-shell')
  }
  return ['--agents', `--preview-engine=${engine}`]
}

export function envFor(s: LaunchTarget, dataDir: string): Record<string, string> {
  // Le noyau RPC 4 ignore TERMORCHARNESS_DATA. Sans son propre dossier, il ouvrirait
  // les sessions et le verrou de l'utilisateur, éventuellement en cours d'utilisation par orcli.
  const root = resolve(dataDir)
  const env: Record<string, string> = {
    // Le serveur hérite du shell. Un scénario réel doit neutraliser un éventuel mock hérité.
    INSER_HARNESS: s.harness === 'simulé' ? 'mock' : '',
    // Racine de la garde d'Inser avant émission. Absente en simulé : format inchangé.
    ...(s.harness === 'réel' ? { INSER_E2E_ROOT: root, ORCHARNESS_MASK_HOST: '1' } : {}),
    ...(realReview(s) ? { ZDOTDIR: join(root, 'shell'), HISTFILE: '/dev/null', PS1: 'D32> ' } : {}),
    ...(realImport(s) ? { INSER_E2E_FS09: '1' } : {}),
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
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'revue-gitlab') {
    env.INSER_MOCK_FORGE = 'gitlab'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'relecture-agent') {
    env.INSER_MOCK_FORGE = 'review'
    env.INSER_MOCK_REVIEW = '1'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'memoire') {
    env.INSER_MOCK_MEMORY = '1'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'extensions') {
    env.INSER_MOCK_EXTENSIONS = '1'
  }
  if (s.harness === 'simulé' && s.header?.['simulation'] === 'regles') {
    env.INSER_MOCK_POLICY = '1'
    // Ouvre les pages de maintenance, où se voit le verrou d'un moteur.
    env.INSER_MOCK_RPC_PROTOCOL = '4'
    env.INSER_MOCK_PLAN_DECISION = '1'
    // Lu par la seule application d'automatisation : jamais le fichier de l'administrateur.
    env.INSER_POLICY_FILE = join(root, 'regles', 'policy.json')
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
export function seedProject(dataDir: string, inserDir: string, review?: 'D32' | 'D57' | 'D58'): string {
  const repo = join(realpathSync(dataDir), 'projet', 'app')
  mkdirSync(repo, { recursive: true })
  writeFileSync(join(repo, 'LISEZMOI.md'), 'Projet de recette.\n')
  if (review === 'D32') seedReview(dataDir)
  else if (review) seedRename(dataDir, review)
  const identity = ['-c', 'user.name=Recette', '-c', 'user.email=recette@example.invalid', '-c', 'commit.gpgsign=false']
  const git = (...args: string[]) => {
    const r = spawnSync(['git', '-C', repo, ...args], { env: { PATH: process.env.PATH, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null' } })
    if (r.exitCode !== 0) throw new Error(`git ${args[0]} : ${r.stderr.toString().trim()}`)
  }
  git('init', '-q', '-b', 'main')
  git('add', '.')
  git(...identity, 'commit', '-qm', 'Projet de recette')
  if (review === 'D32') editReview(dataDir, 'début')
  if (review === 'D58') {
    renameForBash(dataDir)
    git('add', '-A', '--', 'calculs.py', 'tarifs printemps.py')
  }
  const agents = join(inserDir, 'roaming', 'agents')
  mkdirSync(agents, { recursive: true })
  writeFileSync(join(agents, 'inser.agents.projects.json'), JSON.stringify([repo]), { flag: 'wx' })
  return repo
}

/** Ce que l'administrateur d'une organisation inventée pose, change ou retire pendant D105. */
const POLICIES: Record<string, string | null> = {
  appliquees: JSON.stringify({
    schema: 1, organization: 'Exemple', engines: ['claude'], maxMode: 'auto', hostCommands: false,
    mcp: { recherche: { command: ['/usr/local/bin/recherche'], environment: { JETON: '' } } },
    remote: 'off', updates: 'off', audit: { retentionDays: 365 },
  }, null, 2),
  illisibles: JSON.stringify({ schema: 1, organization: 'Exemple', engines: ['Claude Code'] }),
  retirees: null,
}

/** Écrit les règles d'essai dans le profil temporaire, avec les droits que le lecteur exige. */
export function setPolicy(dataDir: string, name: string): string {
  if (!Object.hasOwn(POLICIES, name)) throw new Error(`règles inconnues « ${name} » (${Object.keys(POLICIES).join(', ')})`)
  const folder = join(resolve(dataDir), 'regles')
  mkdirSync(folder, { recursive: true, mode: 0o755 })
  const file = join(folder, 'policy.json')
  // Un fichier entier ou aucun : l'application peut lire pendant l'écriture.
  const text = POLICIES[name]
  if (text === null || text === undefined) rmSync(file, { force: true })
  else {
    writeFileSync(`${file}.nouveau`, text, { mode: 0o644 })
    renameSync(`${file}.nouveau`, file)
  }
  return `règles ${name}`
}

function importRoot(dataDir: string) {
  const root = realpathSync(dataDir)
  if (!/^inser-e2e-D(?:44|60|62)-[a-zA-Z0-9]{6}$/.test(basename(root)) || basename(dataDir) !== basename(root)
    || !lstatSync(dataDir).isDirectory() || dirname(root) !== realpathSync(tmpdir()) || realpathSync(dirname(dataDir)) !== dirname(root)) {
    throw new Error('D44/D60/D62 · profil temporaire direct requis')
  }
  return root
}

/** D44 double une question dans deux flux. D60 mêle plusieurs identités. D62 modifie la première question. */
function importCorpus(root: string, divergent = false) {
  if (divergent && !basename(root).startsWith('inser-e2e-D62-')) throw new Error('D62 · profil de recette requis')
  const cwd = join(root, 'Abricot')
  const id = '0198c0de-0000-7000-8000-00000000000a'
  const jsonl = (...lines: unknown[]) => lines.map(line => JSON.stringify(line)).join('\n') + '\n'
  const question = { type: 'event_msg', payload: { type: 'user_message', message: 'Question abricot' } }
  const response = (role: 'user' | 'assistant', text: string) => ({
    type: 'response_item', payload: { type: 'message', role, content: [{ type: role === 'assistant' ? 'output_text' : 'input_text', text }] },
  })
  const claude = (role: 'user' | 'assistant', content: string) => ({ type: role, sessionId: id, cwd, message: { role, content } })
  if (basename(root).startsWith('inser-e2e-D60-')) {
    const other = '0198c0de-0000-7000-8000-00000000000b'
    const meta = (session_id: string) => ({ type: 'session_meta', payload: { session_id, cwd } })
    const prompt = (message: string) => ({ type: 'event_msg', payload: { type: 'user_message', message } })
    const pair = (n: string) => [prompt('Question ' + n), response('assistant', 'Réponse ' + n)]
    return {
      'codex.jsonl': jsonl(
        meta(id), prompt('Archive mandarine'), response('assistant', 'Réponse une'), ...pair('deux'),
        meta(other), prompt('NE PAS IMPORTER'), response('assistant', 'NE PAS IMPORTER'),
        meta(id), ...pair('trois'), ...pair('quatre'),
      ),
      'claude.jsonl': jsonl(
        { ...claude('assistant', 'NE PAS IMPORTER'), sessionId: other, isSidechain: true },
        { ...claude('user', 'NE PAS IMPORTER'), sessionId: other, isMeta: true },
        claude('user', 'Archive grenadine'), claude('assistant', 'Réponse une'),
        ...['deux', 'trois', 'quatre'].flatMap(n => [claude('user', 'Question ' + n), claude('assistant', 'Réponse ' + n)]),
      ),
    }
  }
  return {
    'codex.jsonl': jsonl(
      { type: 'session_meta', payload: { session_id: id, cwd } },
      divergent ? { ...question, payload: { ...question.payload, message: 'Question potiron' } } : question,
      response('assistant', 'Début abricot ' + 'Les abricots sont mûrs. '.repeat(27) + 'FIN ABRICOT'),
      { type: 'turn_context', payload: { cwd } },
      question, response('user', 'Question abricot'), response('assistant', 'Deuxième réponse'),
    ),
    'claude.jsonl': jsonl(
      { ...claude('user', 'INTERNE RÉSUMÉ'), isCompactSummary: true },
      claude('user', 'Question poire'),
      { ...claude('assistant', 'INTERNE PIÈCE'), attachment: { isMeta: true } },
      claude('assistant', 'Réponse poire'),
    ),
  }
}

export function seedImportCorpus(dataDir: string) {
  const root = importRoot(dataDir)
  mkdirSync(join(root, 'Abricot'))
  mkdirSync(join(root, 'fs09'))
  for (const [name, content] of Object.entries(importCorpus(root))) {
    writeFileSync(join(root, 'fs09', name), content, { flag: 'wx', mode: 0o600 })
  }
}

/** D62 remplace un mot connu dans le premier message synthétique puis remet les octets d’origine. */
export function changeHistory(dataDir: string, variant: string): string {
  const root = importRoot(dataDir)
  if (!basename(root).startsWith('inser-e2e-D62-') || !['divergent', 'initial'].includes(variant)) {
    throw new Error('D62 · changement de corpus inattendu')
  }
  const divergent = variant === 'divergent'
  checkImportCorpus(root, !divergent)
  const file = join(root, 'fs09', 'codex.jsonl')
  const meta = lstatSync(file)
  const expected = Buffer.from(importCorpus(root, !divergent)['codex.jsonl'])
  const replacement = Buffer.from(divergent ? 'potiron' : 'abricot')
  const at = expected.indexOf(divergent ? 'Question abricot' : 'Question potiron')
  if (at < 0 || !meta.isFile() || meta.nlink !== 1 || realpathSync(file) !== file || meta.size !== expected.length) {
    throw new Error('D62 · journal modifié ou redirigé')
  }
  const fd = openSync(file, constants.O_RDWR | constants.O_NOFOLLOW | constants.O_NONBLOCK)
  try {
    const opened = fstatSync(fd)
    if (opened.dev !== meta.dev || opened.ino !== meta.ino || opened.nlink !== 1 || opened.size !== meta.size
      || !readFileSync(fd).equals(expected)) throw new Error('D62 · journal remplacé avant écriture')
    if (writeSync(fd, replacement, 0, replacement.length, at + Buffer.byteLength('Question ')) !== replacement.length) {
      throw new Error('D62 · remplacement incomplet')
    }
    fsyncSync(fd)
  } finally {
    closeSync(fd)
  }
  return checkImportCorpus(root, divergent)
}

export function checkImportCorpus(dataDir: string, divergent = false): string {
  const root = importRoot(dataDir)
  const dir = join(root, 'fs09')
  const expected = importCorpus(root, divergent)
  if (!lstatSync(dir).isDirectory() || !lstatSync(join(root, 'Abricot')).isDirectory()
    || realpathSync(dir) !== dir || readdirSync(dir).length !== Object.keys(expected).length) {
    throw new Error('D44/D60/D62 · corpus inattendu ou redirigé')
  }
  const stamps = Object.entries(expected).map(([name, text]) => {
    const file = join(dir, name)
    const meta = lstatSync(file)
    if (!meta.isFile() || meta.nlink !== 1 || meta.size !== Buffer.byteLength(text) || realpathSync(file) !== file) {
      throw new Error('D44/D60/D62 · fichier modifié ou redirigé · ' + name)
    }
    const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    try {
      const opened = fstatSync(fd)
      if (opened.dev !== meta.dev || opened.ino !== meta.ino || opened.nlink !== 1 || opened.size !== meta.size) {
        throw new Error('D44/D60/D62 · fichier remplacé avant lecture · ' + name)
      }
      const bytes = readFileSync(fd)
      if (!bytes.equals(Buffer.from(text))) throw new Error('D44/D60/D62 · contenu modifié · ' + name)
      return name + ' ' + createHash('sha256').update(bytes).digest('hex')
    } finally {
      closeSync(fd)
    }
  })
  return basename(root).split('-')[2] + ' · journaux intacts · SHA-256 · ' + stamps.join(' · ')
}

/** D60. Attendre la sauvegarde, puis relire le brouillon entier sans l’inclure dans le rapport. */
export async function checkRecentImport(dataDir: string, host: string) {
  const root = importRoot(dataDir)
  if (!basename(root).startsWith('inser-e2e-D60-') || !['kernel', 'bash'].includes(host)) {
    throw new Error('D60 · profil et hôte de la recette requis')
  }
  const provider = host === 'kernel' ? 'Codex' : 'Claude'
  const expected = 'Extraits d’une conversation ' + provider + ' importée'
    + ['deux', 'trois', 'quatre'].map(n => '\n\nToi :\n> Question ' + n + '\n\nAgent :\n> Réponse ' + n).join('')
  const dir = join(root, 'inser/roaming/agents/compose/drafts')
  const file = (path: string) => {
    const stat = lstatSync(path)
    if (realpathSync(path) !== path || !stat.isFile() || stat.nlink !== 1) throw new Error('D60 · fichier de recette redirigé')
    return path
  }
  const deadline = performance.now() + 5000
  for (;;) {
    const drafts = ['new', 'new-pane-2', 'new-pane-3', 'new-pane-4']
      .map(key => join(dir, Buffer.from(key).toString('hex') + '.json'))
      .filter(path => existsSync(path))
      .map(path => JSON.parse(readFileSync(file(path), 'utf8')).text)
    if (drafts.filter(text => text === expected).length === 1) break
    if (performance.now() >= deadline) throw new Error('D60 · aucun brouillon unique conforme aux six messages')
    await pause(50)
  }
  if (host === 'kernel') {
    const db = new Database(file(join(root, 'orcharness/journal.sqlite3')), { readonly: true })
    try {
      if (db.query("SELECT 1 FROM events WHERE kind IN ('task.created','turn.queued_by_user','turn.started') LIMIT 1").get()) {
        throw new Error('D60 · ouverture de session Kernel inattendue')
      }
    } finally {
      db.close()
    }
  } else {
    const dir = join(root, 'orcharness-bash')
    if (realpathSync(dir) !== dir || readdirSync(dir).some(name => /^[a-f0-9-]{36}$/.test(name))) {
      throw new Error('D60 · profil Bash redirigé ou session inattendue')
    }
  }
  return 'D60 · ' + host + ' · 6 messages dans l’ordre · aucun départ'
}

const SESSION_REPOS = ['api', 'client']

function sessionIndex(name: string, version = '1') {
  return '// ' + name + '\npub fn version() -> u32 { ' + version + ' }\n'
}

function sessionProjectDir(dataDir: string) {
  const root = realpathSync(dataDir)
  if (dirname(root) !== realpathSync(tmpdir())) throw new Error('D34 · profil temporaire requis')
  return join(root, 'projet')
}

/** Git de recette : ni la configuration du poste, ni une saisie. */
function recipeGit(args: string[], what: string): string {
  const git = spawnSync(['git', ...args], {
    env: { PATH: process.env.PATH, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null', GIT_TERMINAL_PROMPT: '0' },
  })
  if (git.exitCode !== 0) throw new Error(what + ' · ' + git.stderr.toString().trim())
  return git.stdout.toString().trim()
}

/**
 * D66 · un premier commit et un dépôt distant dans le profil temporaire, pour chaque projet.
 * L'identité est synthétique, sans signature ni hook du poste : aucun envoi ne quitte ce dossier.
 */
export function seedSessionRemotes(dataDir: string) {
  const projects = sessionProjectDir(dataDir)
  const remotes = join(dirname(projects), 'distants')
  mkdirSync(remotes)
  for (const name of SESSION_REPOS) {
    const repo = join(projects, name)
    const remote = join(remotes, name + '.git')
    const what = 'D66 · dépôt distant ' + name
    recipeGit(['init', '-q', '--bare', '-b', 'main', remote], what)
    const config = {
      'user.name': 'Recette', 'user.email': 'recette@example.invalid', 'commit.gpgSign': 'false', 'core.hooksPath': '/dev/null',
    }
    for (const [key, value] of Object.entries(config)) recipeGit(['-C', repo, 'config', key, value], what)
    recipeGit(['-C', repo, 'add', '--', 'src/index.rs'], what)
    recipeGit(['-C', repo, 'commit', '-q', '-m', 'Départ'], what)
    recipeGit(['-C', repo, 'remote', 'add', 'origin', remote], what)
    recipeGit(['-C', repo, 'push', '-q', '-u', 'origin', 'main'], what)
  }
}

/**
 * D66 · `client` a `commits` commits sur sa branche publiée, et rien d'autre n'est parti. Zéro :
 * aucun envoi. `api` reste sur `main`, à son premier commit, sans changement.
 */
export function checkSessionPublication(dataDir: string, commits: string): string {
  const projects = sessionProjectDir(dataDir)
  const remotes = join(dirname(projects), 'distants')
  if (!/^[0-9]$/.test(commits)) throw new Error('D66 · nombre de commits illisible · ' + commits)
  const count = Number(commits)
  const read = (args: string[]) => recipeGit(args, 'D66 · relecture')
  const heads = (name: string) => read(['--git-dir', join(remotes, name + '.git'), 'for-each-ref', '--format=%(refname:short)', 'refs']).split('\n')
  const api = join(projects, 'api')
  if (heads('api').join(' ') !== 'main' || read(['-C', api, 'status', '--porcelain', '--branch']) !== '## main...origin/main') {
    throw new Error('D66 · api a bougé')
  }
  const branch = 'inser/recette'
  const client = join(remotes, 'client.git')
  if (heads('client').join(' ') !== (count ? branch + ' main' : 'main')) throw new Error('D66 · branches inattendues · ' + heads('client').join(' '))
  if (read(['--git-dir', client, 'rev-list', '--count', 'main']) !== '1') throw new Error('D66 · main de client a bougé')
  if (count) {
    if (read(['--git-dir', client, 'rev-list', '--count', 'main..' + branch]) !== commits) throw new Error('D66 · commits publiés inattendus')
    if (read(['--git-dir', client, 'diff', '--name-only', 'main', branch]) !== 'src/index.rs') throw new Error('D66 · un autre fichier est parti')
    const sent = read(['--git-dir', client, 'show', branch + ':src/index.rs'])
    if (sent !== sessionIndex('client', String(count + 1)).trim()) throw new Error('D66 · contenu publié inattendu')
    // Une écriture acceptée depuis attend sa propre publication ; rien d'autre ne peut attendre.
    const pending = readFileSync(join(projects, 'client/src/index.rs'), 'utf8').trim() === sent ? '' : '\n M src/index.rs'
    if (read(['-C', join(projects, 'client'), 'status', '--porcelain', '--branch']) !== `## ${branch}...origin/${branch}${pending}`) {
      throw new Error('D66 · client n’est pas dans l’état attendu sur sa branche')
    }
  }
  return `D66 · client : ${count} commit(s) publié(s) · api intact`
}

/** D34 · deux dépôts sans commit. Seul api est connu avant la sélection de client. */
export function seedSessionRoots(dataDir: string): string[] {
  const projects = sessionProjectDir(dataDir)
  mkdirSync(projects)
  let agents = dirname(projects)
  for (const part of ['inser', 'roaming', 'agents']) {
    agents = join(agents, part)
    if (!existsSync(agents)) mkdirSync(agents)
    if (realpathSync(agents) !== agents) throw new Error('D34 · profil Inser redirigé')
  }
  const repos = SESSION_REPOS.map(name => {
    const repo = join(projects, name)
    mkdirSync(join(repo, 'src'), { recursive: true })
    const git = spawnSync(['git', 'init', '-q', '-b', 'main', repo], {
      env: { PATH: process.env.PATH, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null' },
    })
    if (git.exitCode !== 0) throw new Error('D34 · git init ' + name + ' · ' + git.stderr.toString().trim())
    writeFileSync(join(repo, 'src/index.rs'), sessionIndex(name), { flag: 'wx' })
    return repo
  })
  writeFileSync(join(agents, 'inser.agents.projects.json'), JSON.stringify([repos[0]]), { flag: 'wx' })
  return repos
}

/**
 * D34 sans argument : les deux fichiers d'origine. D63 donne la version attendue de chacun,
 * `api=2 client=1`, ou `*` quand le moteur peut encore l'écrire.
 */
export function checkSessionRoots(dataDir: string, expected = ''): string {
  const projects = sessionProjectDir(dataDir)
  const versions = Object.fromEntries(expected.split(/\s+/).filter(Boolean).map(pair => {
    const [, name, version] = pair.match(/^(api|client)=([1-9*])$/) ?? []
    if (!name) throw new Error('D63 · version attendue illisible · ' + pair)
    return [name, version]
  }))
  for (const name of SESSION_REPOS) {
    const repo = join(projects, name)
    const file = join(repo, 'src/index.rs')
    if (realpathSync(file) !== file || realpathSync(join(repo, '.git')) !== join(repo, '.git') ||
        readdirSync(repo).sort().join('/') !== '.git/src' || readdirSync(join(repo, 'src')).join('/') !== 'index.rs' ||
        (versions[name] !== '*' && readFileSync(file, 'utf8') !== sessionIndex(name, versions[name]))) {
      throw new Error('D34 · dépôt modifié ou redirigé · ' + name)
    }
  }
  return expected ? 'D63 · versions ' + expected : 'D34 · api/src/index.rs et client/src/index.rs intacts'
}

/** D67 · le serveur MCP du projet note sa version à chaque démarrage, hors du projet. */
const mcpServer = (starts: string) => `import json, sys
VERSION = 1
open(${JSON.stringify(starts)}, "a").write(f"{VERSION}\\n")
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    if m["method"] == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "projet", "version": "1"}}
    elif m["method"] == "tools/list":
        r = {"tools": [{"name": "mesurer", "description": "Mesure le projet", "inputSchema": {"type": "object"}}]}
    elif m["method"] == "tools/call":
        r = {"content": [{"type": "text", "text": "42"}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "inconnu"}}), flush=True); continue
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
`

/** `Projet : mcp` : un dépôt d'un commit qui déclare un serveur MCP écrit dans le dépôt. */
export function seedMcpProject(dataDir: string): string {
  const projects = sessionProjectDir(dataDir)
  const repo = join(projects, 'outils')
  mkdirSync(repo, { recursive: true })
  const agents = join(dirname(projects), 'inser', 'roaming', 'agents')
  mkdirSync(agents, { recursive: true })
  if (realpathSync(agents) !== agents) throw new Error('D67 · profil Inser redirigé')
  writeFileSync(join(repo, '.mcp.json'), JSON.stringify({ mcpServers: { projet: { command: 'python3', args: ['./server.py'] } } }), { flag: 'wx' })
  writeFileSync(join(repo, 'server.py'), mcpServer(join(dirname(projects), 'demarrages.txt')), { flag: 'wx' })
  for (const args of [['init', '-q', '-b', 'main'], ['add', '.'], ['-c', 'user.name=Recette', '-c', 'user.email=recette@exemple.invalid', 'commit', '-qm', 'Serveur']]) {
    const git = spawnSync(['git', '-C', repo, ...args], {
      env: { PATH: process.env.PATH, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null' },
    })
    if (git.exitCode !== 0) throw new Error('D67 · git · ' + git.stderr.toString().trim())
  }
  writeFileSync(join(agents, 'inser.agents.projects.json'), JSON.stringify([repo]), { flag: 'wx' })
  return repo
}

/** D67 · les versions démarrées jusqu'ici, dans l'ordre (`2,3`), ou `aucun`. */
export function checkMcpStarts(dataDir: string, expected: string): string {
  if (!/^(aucun|[1-9](,[1-9])*)$/.test(expected)) throw new Error('D67 · démarrages attendus illisibles · ' + expected)
  const file = join(dirname(sessionProjectDir(dataDir)), 'demarrages.txt')
  const seen = existsSync(file) ? readFileSync(file, 'utf8').trim().split('\n').join(',') : 'aucun'
  if (seen !== expected) throw new Error(`D67 · démarrages ${seen}, attendu ${expected}`)
  return 'D67 · démarrages : ' + seen
}

/** Témoin de D48 (annulation) et D55 (déconnexion). */
export function checkFruit(dataDir: string, host: string): string {
  const root = realpathSync(dataDir)
  const id = /^inser-e2e-(D48|D55)-[a-zA-Z0-9]{6}$/.exec(basename(root))?.[1]
  if ((host !== 'kernel' && host !== 'bash') || !id
    || !lstatSync(dataDir).isDirectory() || dirname(root) !== realpathSync(tmpdir())) {
    throw new Error('D48/D55 · profil temporaire et hôte de la recette requis')
  }
  const file = join(root, 'projet', 'app', `fruit-${host}.txt`)
  if (realpathSync(file) !== file || !lstatSync(file).isFile()) throw new Error(id + ' · fichier de recette redirigé')
  const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
  try {
    const stat = fstatSync(fd)
    if (!stat.isFile() || stat.nlink !== 1 || stat.size !== 7 || readFileSync(fd, 'utf8') !== 'MANGUE\n') {
      throw new Error(`${id} · contenu du fichier ${host} différent des sept octets attendus`)
    }
  } finally {
    closeSync(fd)
  }
  return `${id} · fruit-${host}.txt intact (7 octets)`
}

/** D53 relit la proposition du Kernel et le texte collé, sans accéder au presse-papiers. */
export function checkPlanCopy(dataDir: string): string {
  const root = realpathSync(dataDir)
  if (!/^inser-e2e-D53-[a-zA-Z0-9]{6}$/.test(basename(root)) || !lstatSync(dataDir).isDirectory()
    || dirname(root) !== realpathSync(tmpdir())) throw new Error('D53 · profil de recette requis')
  const journal = join(root, 'orcharness/journal.sqlite3')
  for (const file of [journal, journal + '-wal', journal + '-shm']) {
    if (!existsSync(file) && file !== journal) continue
    const stat = lstatSync(file)
    if (!stat.isFile() || stat.nlink !== 1 || realpathSync(file) !== file) throw new Error('D53 · journal redirigé')
  }
  const db = new Database(journal, { readonly: true })
  try {
    const rows = db.query<{ task: string; plan: string; starts: number; execs: number }, []>(`
      SELECT task_id AS task, json_extract(payload,'$.text') AS plan,
        (SELECT count(*) FROM events WHERE kind = 'turn.started') AS starts,
        (SELECT count(*) FROM events WHERE kind = 'kernel.exec') AS execs
      FROM events WHERE kind = 'plan.proposed' LIMIT 2`).all()
    const row = rows[0]
    if (rows.length !== 1 || !row.task || row.starts !== 1 || row.execs !== 0 || !row.plan?.includes('MAHONIA')
      || row.plan.split('\n').length <= 20) throw new Error('D53 · un plan long et un seul départ sans exécution attendus')
    const name = Buffer.from(row.task).toString('hex') + '.json'
    const file = join(root, 'inser/roaming/agents/compose/drafts', name)
    if (realpathSync(file) !== file) throw new Error('D53 · brouillon redirigé')
    const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    try {
      const stat = fstatSync(fd)
      if (!stat.isFile() || stat.nlink !== 1 || stat.size > 1_048_576) throw new Error('D53 · brouillon inattendu')
      const draft = JSON.parse(readFileSync(fd, 'utf8'))
      if (draft.text !== row.plan.trimEnd() + '\n') throw new Error('D53 · le Markdown collé diffère du plan complet')
    } finally {
      closeSync(fd)
    }
    return 'D53 · le texte collé correspond au plan complet et à son saut de ligne final'
  } finally {
    db.close()
  }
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
    { target: BINARY, args: appArgs(ctx.scenario), framework: 'gpui', env: ctx.env, name: ctx.scenario.id, startup_timeout_ms: 120_000 },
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
export function harnessPids(appPid: number | null, withChildren: boolean, processes: string, family: HarnessFamily | null): number[] {
  if (!appPid || !family) return []
  const rows = processes.split('\n').flatMap((line) => {
    const m = /^\s*(\d+)\s+(\d+)\s+(.+)$/.exec(line)
    return m ? [{ pid: Number(m[1]), parent: Number(m[2]), path: m[3] }] : []
  })
  if (!rows.some((p) => p.pid === appPid && p.path === BINARY)) return []
  // Après un changement d’hôte, les deux processus peuvent encore être enfants de l’app.
  const daemons = { kernel: ['orcharness-kerneld'], bash: ['orcharness-bash'], legacy: ['termorcharnessd', 'codeharnessd'] }
  const pids = new Set(rows.filter(p => p.parent === appPid && daemons[family].includes(basename(p.path))).map(p => p.pid))
  if (pids.size !== 1) return []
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
  const pids = harnessPids(ctx.appPid, withChildren, ps.stdout.toString(), ctx.gate.family)
  if (!pids.length) throw new Error(`pas d’hôte isolé unique pour ${ctx.session} (${ctx.gate.family ?? 'famille non vérifiée'})`)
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
    case 'verifier-brouillon-renommage':
    case 'verifier-renommage':
      if (!renameFixture(ctx.scenario) || !ctx.session) throw new Error('Renommage · session réelle requise')
      return checkRename(ctx.dataDir, arg, action === 'verifier-renommage')
    case 'menu-extrait':
    case 'decaler-revue':
    case 'remettre-revue':
    case 'verifier-brouillon-revue':
    case 'verifier-revue-bloquee':
    case 'verifier-revue': {
      if (!realReview(ctx.scenario) || !ctx.session) throw new Error('D32 · session réelle requise')
      if (action === 'verifier-brouillon-revue') return checkReviewDraft(ctx.dataDir, arg)
      if (action.startsWith('verifier-')) return checkReview(ctx.dataDir, arg, action === 'verifier-revue')
      if (arg) throw new Error('D32 · aucun chemin admis')
      if (action === 'decaler-revue') return editReview(ctx.dataDir, 'décaler')
      if (action === 'remettre-revue') return editReview(ctx.dataDir, 'remettre')
      const result = await ctx.mcp.call('click', {
        session: ctx.session, window: ctx.window, target: 'role=textbox name=/^Saisie du terminal$/',
        button: 'right', timeout_ms: 5000, snapshot: 'none',
      }, Math.min(10_000, remaining(ctx)))
      if (result.isError) throw new Error('D32 · menu du terminal inaccessible')
      return 'D32 · menu de la sélection du terminal'
    }
    case 'verifier-plan-copie':
      if (arg || !ctx.scenario.id.startsWith('D53-') || ctx.scenario.harness !== 'réel') throw new Error('D53 · scénario réel requis, aucun chemin admis')
      return checkPlanCopy(ctx.dataDir)
    case 'verifier-copie-geree':
      if (ctx.scenario.id !== 'D61-liberer-et-recreer' || ctx.scenario.harness !== 'réel' || !ctx.session) {
        throw new Error('D61 · session de recette réelle requise')
      }
      return checkManaged(ctx.dataDir, arg)
    case 'verifier-contexte-arme':
    case 'verifier-nouvelle-conversation':
      if (ctx.scenario.id !== 'D59-repartir-sans-historique' || ctx.scenario.harness !== 'réel' || !ctx.session) {
        throw new Error('D59 · session de recette réelle requise')
      }
      return checkFresh(ctx.dataDir, arg, action === 'verifier-nouvelle-conversation')
    case 'verifier-fruit':
      if (!/^D(?:48|55)-/.test(ctx.scenario.id) || ctx.scenario.harness !== 'réel'
        || !basename(ctx.dataDir).startsWith(`inser-e2e-${ctx.scenario.id.slice(0, 3)}-`)) {
        throw new Error('D48/D55 · scénario réel et profil correspondant requis')
      }
      return checkFruit(ctx.dataDir, arg)
    case 'verifier-extrait-recent':
      if (!realImport(ctx.scenario) || ctx.scenario.id !== 'D60-derniers-echanges' || !ctx.session) {
        throw new Error('D60 · session réelle requise')
      }
      return checkRecentImport(ctx.dataDir, arg)
    case 'changer-historique':
      if (!realImport(ctx.scenario) || ctx.scenario.id !== 'D62-conflits-import' || !ctx.session) {
        throw new Error('D62 · session réelle requise')
      }
      return changeHistory(ctx.dataDir, arg)
    case 'choisir-historiques-test':
    case 'verifier-historiques': {
      const divergent = ctx.scenario.id === 'D62-conflits-import' && arg === 'divergent'
      if ((arg && !divergent) || !realImport(ctx.scenario) || !ctx.session
        || !basename(ctx.dataDir).startsWith(`inser-e2e-${ctx.scenario.id.slice(0, 3)}-`)) {
        throw new Error('D44/D60/D62 · session réelle de recette requise, aucun chemin admis')
      }
      const proof = checkImportCorpus(ctx.dataDir, divergent)
      if (action === 'verifier-historiques') return proof
      const wait = Math.min(PROFILE_WAIT.callMs, remaining(ctx))
      const result = await ctx.mcp.call('invoke', {
        session: ctx.session, window: ctx.window, command: 'harness_test_import', args: {}, timeout_ms: wait,
      }, wait)
      if (result.isError) throw new Error(result.text)
      return proof
    }
    case 'ajouter-dossier-test': {
      if (arg || ctx.scenario.header.projet !== 'racines' || ctx.scenario.harness !== 'réel' || !ctx.session) {
        throw new Error('D34 · session réelle de recette requise, aucun chemin admis')
      }
      // D66 ajoute de nouveau client sous Bash, après l'écriture faite sous Kernel.
      checkSessionRoots(ctx.dataDir, ctx.scenario.id.startsWith('D66-') ? 'api=1 client=*' : '')
      const wait = Math.min(PROFILE_WAIT.callMs, remaining(ctx))
      const result = await ctx.mcp.call('invoke', {
        session: ctx.session, window: ctx.window, command: 'harness_test_roots', args: {}, timeout_ms: wait,
      }, wait)
      if (result.isError) throw new Error(result.text)
      return result.text
    }
    case 'verifier-racines':
      return checkSessionRoots(ctx.dataDir, arg)
    case 'verifier-demarrages':
      return checkMcpStarts(ctx.dataDir, arg)
    case 'verifier-publication':
      return checkSessionPublication(ctx.dataDir, arg)
    case 'regles':
      if (ctx.scenario.header.simulation !== 'regles' || ctx.scenario.harness !== 'simulé') {
        throw new Error('« Simulation : regles » requise')
      }
      return setPolicy(ctx.dataDir, arg)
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
    if (ctx.env.INSER_POLICY_FILE) setPolicy(ctx.dataDir, 'appliquees')
    if (s.header?.['projet'] === 'git') seedProject(ctx.dataDir, ctx.env.INSER_DATA_DIR, realReview(s) ? 'D32' : renameFixture(s))
    if (s.header?.['projet'] === 'racines') seedSessionRoots(ctx.dataDir)
    if (s.header?.['projet'] === 'mcp') seedMcpProject(ctx.dataDir)
    if (s.id.startsWith('D66-')) seedSessionRemotes(ctx.dataDir)
    if (realImport(s)) seedImportCorpus(ctx.dataDir)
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
