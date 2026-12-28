#!/usr/bin/env bun
// Branche les builds de debug d'inser sur le dépôt voisin ../orcharness.
//
//   bun tools/dev-harness.ts                    compile une fois et choisit « dev » (make dev-harness)
//   bun tools/dev-harness.ts --off              retire le lien et choisit « latest »
//   bun tools/dev-harness.ts --source dev|latest  change le choix, rien d'autre
//   bun tools/dev-harness.ts --watch [--parent <pid>]  recompile à chaque changement des sources
//   … --checkout <dossier>                      un autre dépôt que ../orcharness
//
// L'app lit trois fichiers à côté de son binaire (`target/debug`), tous remplacés d'un bloc :
// `orcharness-dev` (lien vers le dernier paquet réussi), `orcharness-source` (`dev` ou `latest`)
// et `orcharness-dev.json` ([`Status`]). Une compilation en cours ou ratée ne touche pas au lien.
// `orcharness-dev.log` garde la sortie complète de la dernière compilation.
//
// Les paquets restent dans `target`, indépendants des nettoyages du dépôt voisin. Un paquet pèse
// environ 130 Mo : le ménage ([`prune`]) garde celui du lien, le précédent, ceux qu'un processus
// exécute et ceux que le lien a désignés dans les dix dernières minutes, car l'app peut encore être
// en train de les vérifier avant de les lancer.
import { Database } from 'bun:sqlite'
import { createHash, randomBytes } from 'node:crypto'
import {
  closeSync, cpSync, existsSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readlinkSync,
  realpathSync, renameSync, rmSync, statSync, symlinkSync, unlinkSync, utimesSync, writeFileSync, writeSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'

const root = resolve(import.meta.dir, '..')

export type Choice = 'dev' | 'latest'

export interface Status {
  state: 'building' | 'ready' | 'failed'
  /** Le produit de cette compilation : `null` tant qu'elle n'a pas réussi. */
  build: string | null
  /** Sept chiffres, ou vide quand le dépôt manque. */
  revision: string
  dirty: boolean
  startedAt: number
  endedAt: number | null
  package: string | null
  error: string | null
}

export function places(checkout: string, target: string) {
  const debug = join(target, 'debug')
  return {
    checkout, target, debug,
    link: join(debug, 'orcharness-dev'),
    choice: join(debug, 'orcharness-source'),
    status: join(debug, 'orcharness-dev.json'),
    log: join(debug, 'orcharness-dev.log'),
  }
}
export type Places = ReturnType<typeof places>

function say(text: string) {
  // Terminal fermé : l'arrêt doit quand même aller au bout.
  try { console.error(`[harness] ${text}`) } catch {}
}

// --- Fichiers lus par l'app ------------------------------------------------------------------

/** Un nom libre à côté de `path`, que seul ce processus emploiera (remplaçable par les tests). */
export const scratch = { name: (path: string) => `${path}.${process.pid}.${randomBytes(6).toString('hex')}.tmp` }

/**
 * Écrit `text` à côté de `path` ; `commit` le met en place d'un seul renommage. Le fichier
 * temporaire est créé en exclusivité : en cas d'échec, seul ce que cet appel a créé est retiré.
 */
function stage(path: string, text: string) {
  mkdirSync(dirname(path), { recursive: true })
  const tmp = scratch.name(path)
  writeFileSync(tmp, '', { flag: 'wx' })
  const drop = () => rmSync(tmp, { force: true })
  const orDrop = (step: () => void) => {
    try { step() } catch (error) { drop(); throw error }
  }
  orDrop(() => writeFileSync(tmp, text))
  return { commit: () => orDrop(() => renameSync(tmp, path)), drop }
}

const replaceFile = (path: string, text: string) => stage(path, text).commit()

export function linked(p: Places): string | null {
  const found = lstatSync(p.link, { throwIfNoEntry: false })
  if (!found) return null
  if (!found.isSymbolicLink()) throw new Error(`Chemin déjà occupé : ${p.link}`)
  return readlinkSync(p.link)
}

/** Posé dans chaque dossier que cet outil crée. Sa date : la dernière fois que le lien l'a désigné. */
const MARK = '.inser-dev-harness'

function stamp(dir: string) {
  const mark = join(dirname(dir), MARK)
  const now = new Date()
  if (existsSync(mark)) utimesSync(mark, now, now)
}

export function select(p: Places, dir: string) {
  const former = linked(p)
  if (former) stamp(former)
  stamp(dir)
  const tmp = scratch.name(p.link)
  // Échoue si le nom est pris : rien à retirer alors.
  symlinkSync(dir, tmp)
  try {
    renameSync(tmp, p.link)
  } catch (error) {
    rmSync(tmp, { force: true })
    throw error
  }
}

/** Sans choix lisible : `dev` quand un paquet local est lié, sinon `latest`. */
export function readChoice(p: Places): Choice {
  let word = ''
  try { word = readFileSync(p.choice, 'utf8').trim() } catch {}
  if (word === 'dev' || word === 'latest') return word
  return linked(p) ? 'dev' : 'latest'
}

export function writeChoice(p: Places, choice: Choice) {
  replaceFile(p.choice, choice)
}

export function readStatus(p: Places): Status | null {
  try { return JSON.parse(readFileSync(p.status, 'utf8')) as Status } catch { return null }
}

const statusText = (status: Status) => `${JSON.stringify(status)}\n`

function writeStatus(p: Places, status: Status) {
  replaceFile(p.status, statusText(status))
}

// --- Sources ---------------------------------------------------------------------------------

/** Ce qui entre dans le paquet ou décide de sa construction. */
const SOURCES = [
  '.cargo', 'Cargo.lock', 'Cargo.toml', 'LICENSE', 'NOTICE', 'bash', 'clients/orcli/Cargo.toml', 'kernel',
  'packages/harness-client', 'rpc', 'rust-toolchain.toml', 'scripts', 'scripts-package-paths.ts', 'scripts-package.ts',
  // Compilé dans le Kernel et dans Bash par `#[path]`, sans manifeste.
  'shared',
]
const SKIPPED = new Set(['target', 'node_modules', 'dist', 'docs', '__pycache__', 'README.md', 'AGENTS.md'])
/** À côté d'un manifeste, ces dossiers ne sont pas compilés dans les programmes du paquet. */
const UNSHIPPED = new Set(['tests', 'benches', 'bench', 'examples'])
/** Fichiers cachés et brouillons des éditeurs. */
const DRAFT = /^[.#]|~$/

function sourceFiles(checkout: string): { path: string; full: string; mark: string }[] {
  const files: { path: string; full: string; mark: string }[] = []
  const visit = (path: string) => {
    const full = join(checkout, path)
    // Un fichier peut disparaître pendant la lecture (enregistrement, changement de branche).
    const found = statSync(full, { throwIfNoEntry: false })
    if (found?.isFile()) files.push({ path, full, mark: `${path}\0${found.size}\0${found.mtimeMs}\0${found.mode}` })
    if (!found?.isDirectory()) return
    let entries
    try { entries = readdirSync(full, { withFileTypes: true }) } catch { return }
    const manifest = entries.some(e => e.name === 'Cargo.toml' || e.name === 'package.json')
    for (const entry of entries) {
      const { name } = entry
      if (SKIPPED.has(name) || DRAFT.test(name) || (manifest && UNSHIPPED.has(name))) continue
      // Un lien vers un dossier pourrait boucler.
      if (entry.isSymbolicLink() && statSync(join(full, name), { throwIfNoEntry: false })?.isDirectory()) continue
      visit(`${path}/${name}`)
    }
  }
  SOURCES.forEach(visit)
  return files.sort((a, b) => (a.path < b.path ? -1 : 1))
}

const present = (checkout: string) => existsSync(join(checkout, 'scripts-package.ts'))

/** Relevé rapide (tailles et dates), relu à chaque tour ; `null` quand le dépôt manque. */
export function signature(checkout: string): string | null {
  return present(checkout) ? Bun.hash(sourceFiles(checkout).map(f => f.mark).join('\n')).toString(16) : null
}

/** Empreinte du contenu : la même après un aller-retour de branche ou un enregistrement à vide. */
export function fingerprint(checkout: string): string {
  const hash = createHash('sha256')
  for (const { path, full } of sourceFiles(checkout)) {
    let bytes
    try { bytes = readFileSync(full) } catch { continue }
    hash.update(`${path}\0${bytes.length}\0`).update(bytes)
  }
  return hash.digest('hex')
}

/**
 * Décide quand regarder les sources : dès le premier relevé, puis quand elles ont changé et se
 * sont tues pendant `quiet` ms. Des enregistrements sans pause n'attendent pas plus de `max` ms.
 */
export class Settle {
  private done: string | null | undefined
  private seen: string | null | undefined
  private first: number | null = null
  private last = 0

  constructor(private quiet: number, private max: number) {}

  due(mark: string | null, now: number): boolean {
    if (this.done !== undefined) {
      if (mark === this.done) {
        this.first = null
        return false
      }
      if (this.first === null || mark !== this.seen) this.last = now
      this.first ??= now
      this.seen = mark
      if (now - this.last < this.quiet && now - this.first < this.max) return false
    }
    this.done = mark
    this.first = null
    return true
  }

  reset() {
    this.done = undefined
    this.first = null
  }
}

// --- Une compilation à la fois ---------------------------------------------------------------

/**
 * Le verrou de `path`, ou `null` s'il est pris. C'est celui de SQLite sur un fichier vide : le
 * système le rend même si le processus est tué, il n'y a donc jamais de verrou périmé.
 */
function take(path: string): Database | null {
  const real = existsSync(path) ? realpathSync(path) : path
  const key = createHash('sha256').update(real).digest('hex').slice(0, 16)
  const db = new Database(join(tmpdir(), `inser-dev-harness-${process.getuid?.() ?? 0}-${key}.lock`))
  try {
    db.run('BEGIN EXCLUSIVE')
    return db
  } catch (error) {
    db.close()
    if ((error as { code?: string }).code !== 'SQLITE_BUSY') throw error
    return null
  }
}

/**
 * Exécute `task` seul sur `path`. Sur le dépôt : deux `make dev`, même depuis deux worktrees
 * d'inser, partagent le cache cargo d'Orcharness. Sur `target/debug`, un instant : la publication
 * d'un paquet et `--off`.
 */
export async function exclusive<T>(path: string, task: () => T | Promise<T>, busy?: string): Promise<T> {
  let lock = take(path)
  if (!lock && busy) say(busy)
  while (!lock) {
    await Bun.sleep(100)
    lock = take(path)
  }
  try {
    return await task()
  } finally {
    lock.close()
  }
}
const BUSY = 'une autre compilation de ce dépôt est en cours, la suite attend sa fin'

let stopping = false
let child: Bun.Subprocess | null = null
let active: Promise<unknown> | null = null

/**
 * Arrête le groupe de `pid` et attend qu'il n'en reste rien : tuer bun seul laisserait cargo et
 * rustc derrière lui. Sans effet sur un groupe déjà terminé.
 */
async function endGroup(pid: number) {
  const send = (signal: NodeJS.Signals | 0) => {
    try { return process.kill(-pid, signal) } catch (error) { return (error as { code?: string }).code !== 'ESRCH' }
  }
  for (const [signal, limit] of [['SIGTERM', 3000], ['SIGKILL', 5000]] as const) {
    const end = Date.now() + limit
    if (!send(signal)) return
    while (Date.now() < end) {
      if (!send(0)) return
      await Bun.sleep(20)
    }
  }
}

async function stop(code: number) {
  if (stopping) return
  stopping = true
  if (child) await endGroup(child.pid)
  if (active) await Promise.race([active, Bun.sleep(3000)])
  process.exit(code)
}

function stopWith(parent: number | null) {
  for (const [signal, code] of [['SIGINT', 130], ['SIGTERM', 143], ['SIGHUP', 129]] as const) {
    process.on(signal, () => void stop(code))
  }
  // Un parent tué sans préavis ne transmet aucun signal : seule son absence le dit.
  if (parent !== null) setInterval(() => { if (process.ppid !== parent) void stop(0) }, 500)
}

// --- Compilation -----------------------------------------------------------------------------

/** La première erreur et ce qui la suit, sans la trace de bun ; à défaut, les dernières lignes. */
export function reason(output: string): string {
  const lines = Bun.stripANSI(output).split('\n').map(line => line.trimEnd())
    .filter(line => line && !/^\s+at .+[:)]|^Bun v\d/.test(line))
  const first = lines.findIndex(line => /^error(\[|:)/.test(line))
  // Après la conclusion de cargo, bun cite le script de paquet qui l'a lancé.
  const last = lines.findLastIndex(line => line.startsWith('error: could not compile'))
  const kept = first < 0 ? lines.slice(-30) : lines.slice(first, last < 0 ? undefined : last + 1)
  const text = kept.length > 30 ? [...kept.slice(0, 28), '…', kept[kept.length - 1]] : kept
  return text.join('\n').slice(0, 4000)
}

const versionParts = (build: string) => {
  const found = /\+([0-9a-f]+)(\.dirty\.)?/.exec(build)
  return { revision: found?.[1] ?? '', dirty: found?.[2] !== undefined }
}

function gitState(checkout: string): { revision: string; dirty: boolean } {
  const git = (...args: string[]) => {
    const result = Bun.spawnSync(['git', '--no-optional-locks', ...args], { cwd: checkout, stderr: 'ignore' })
    return result.exitCode === 0 ? result.stdout.toString().trim() : ''
  }
  const revision = git('rev-parse', 'HEAD').slice(0, 7)
  return { revision, dirty: revision !== '' && git('status', '--porcelain', '--untracked-files=normal') !== '' }
}

const buildOf = (dir: string) => (JSON.parse(readFileSync(join(dir, 'harness.json'), 'utf8')) as { version: string }).version

/**
 * Qui demande un paquet. Le suivi obéit au choix ; `make dev-harness` impose « dev », sauf si le
 * choix a été changé depuis son lancement. `wanted` est relu sous verrou, au dernier moment.
 */
export interface Asker { wanted: () => boolean; choose: boolean }

export const follower = (p: Places): Asker => ({ wanted: () => readChoice(p) === 'dev', choose: false })

export function once(p: Places): Asker {
  const written = () => {
    const found = statSync(p.choice, { throwIfNoEntry: false })
    return found && `${found.ino} ${found.mtimeMs}`
  }
  const before = written()
  return { wanted: () => written() === before || readChoice(p) === 'dev', choose: true }
}

/**
 * Met `dir` au bout du lien, ou rend `null` si le choix a changé. Le verrou est partagé avec `--off` :
 * un lien retiré n'est jamais reposé derrière lui. Le remplacement du lien vaut publication : tout ce
 * qui peut échouer (disque plein) vient avant, et une erreur après lui n'est plus un échec.
 */
function publish(p: Places, dir: string, startedAt: number, asker: Asker): Promise<string | null> {
  mkdirSync(p.debug, { recursive: true })
  return exclusive(p.debug, () => {
    if (!asker.wanted()) return null
    const build = buildOf(dir)
    const staged: ReturnType<typeof stage>[] = []
    try {
      staged.push(stage(p.status, statusText({
        state: 'ready', build, ...versionParts(build), startedAt, endedAt: Date.now(), package: dir, error: null,
      })))
      if (asker.choose) staged.push(stage(p.choice, 'dev'))
      if (linked(p) !== dir) select(p, dir)
    } catch (error) {
      for (const file of staged) file.drop()
      throw error
    }
    for (const file of staged) {
      try {
        file.commit()
      } catch (error) {
        say(`le paquet ${build} est lié, mais son état ou le choix n’a pas pu être écrit : ${error}`)
      }
    }
    return build
  })
}

/**
 * Copie le pont Claude dans `dir` et rend son dossier. Le compiler sur place laisserait une copie de
 * bun (90 Mo) par build dans le dépôt voisin, et croiserait un build lancé là-bas à la main.
 */
function copyBridge(checkout: string, dir: string): string {
  const bridge = 'kernel/claude-sdk'
  cpSync(join(checkout, bridge), join(dir, bridge), {
    recursive: true, filter: path => !/^(node_modules|dist)$|\.bun-build$/.test(basename(path)),
  })
  cpSync(join(checkout, 'Cargo.toml'), join(dir, 'Cargo.toml'))
  return join(dir, bridge)
}

/** À appeler sous [`exclusive`]. `echo` recopie la sortie au terminal ; rend le paquet, ou `null`. */
export function build(p: Places, echo: boolean, asker = once(p)): Promise<string | null> {
  const work = compile(p, echo, asker)
  active = work
  return work.finally(() => { active = null })
}

async function compile(p: Places, echo: boolean, asker: Asker): Promise<string | null> {
  const startedAt = Date.now()
  const seconds = () => `${Math.round((Date.now() - startedAt) / 1000)} s`
  const unwanted = () => {
    say('la source est passée à « latest » entre-temps : aucun paquet n’est publié')
    return null
  }
  // Le verrou a pu se faire attendre.
  if (!asker.wanted()) return unwanted()
  if (!present(p.checkout)) {
    const error = `Dépôt Orcharness introuvable : ${p.checkout}`
    writeStatus(p, { state: 'failed', build: null, revision: '', dirty: false, startedAt, endedAt: startedAt, package: null, error })
    say(error)
    return null
  }

  linked(p)
  const former = readStatus(p)
  const git = gitState(p.checkout)
  const before = signature(p.checkout)
  const sources = fingerprint(p.checkout)
  mkdirSync(p.debug, { recursive: true })
  const log = openSync(p.log, 'w')
  // Même un second build du même commit doit laisser le paquet actif intact.
  const out = mkdtempSync(join(p.target, 'orcharness-'))
  const draft = join(out, 'pont')
  let output = ''
  const run = async (cmd: string[]): Promise<string> => {
    if (stopping) throw new Error('arrêt demandé')
    output = ''
    // GIT_OPTIONAL_LOCKS : lire l'état du dépôt ne doit pas gêner un commit fait au même moment.
    const env: Record<string, string | undefined> = { ...process.env, GIT_OPTIONAL_LOCKS: '0' }
    delete env.CARGO_TARGET_DIR
    if (echo && process.stderr.isTTY) env.CARGO_TERM_COLOR ??= 'always'
    const started = child = Bun.spawn(cmd, {
      cwd: p.checkout, env, stdin: 'ignore', stdout: 'pipe', stderr: 'pipe', detached: true,
    })
    const errors = (async () => {
      const decoder = new TextDecoder()
      for await (const bytes of started.stderr) {
        writeSync(log, bytes)
        if (echo) process.stderr.write(bytes)
        output += decoder.decode(bytes, { stream: true })
      }
    })()
    try {
      const [stdout, code] = await Promise.all([new Response(started.stdout).text(), started.exited, errors])
      writeSync(log, stdout)
      if (code !== 0) {
        output += stdout
        throw new Error(`Échec de ${cmd.join(' ')} (code ${code})`)
      }
      return stdout.trim()
    } finally {
      // Un journal qui ne s'écrit plus arrête la lecture, pas cargo : le verrou attend sa fin.
      await endGroup(started.pid)
      child = null
    }
  }
  try {
    writeFileSync(join(out, MARK), '')
    writeStatus(p, { state: 'building', build: null, ...git, startedAt, endedAt: null, package: null, error: null })
    say(`compilation d'Orcharness ${git.revision}${git.dirty ? ' avec modifications locales' : ''}…`)
    const bridge = copyBridge(p.checkout, draft)
    await run(['bun', 'run', '--cwd', bridge, 'build'])
    const dir = await run(['bun', 'scripts-package.ts', '--out', out, '--sdk', join(bridge, 'dist')])
    output = ''
    if (!dir.startsWith(out + '/') || !lstatSync(join(dir, 'harness.json')).isFile()) {
      throw new Error(`Paquet Orcharness introuvable dans ${out}`)
    }
    // Une source modifiée en route, même remise en l'état : ce paquet ne correspond à aucune empreinte.
    if (signature(p.checkout) === before) writeFileSync(join(out, 'sources'), sources)
    rmSync(draft, { recursive: true, force: true })
    const name = await publish(p, dir, startedAt, asker)
    if (name === null) {
      // Le paquet reste : revenir à « dev » le reprendra. L'état redevient celui du lien.
      if (former && former.state !== 'building') writeStatus(p, former)
      else rmSync(p.status, { force: true })
      return unwanted()
    }
    say(`prêt : ${name} (${seconds()})`)
    return dir
  } catch (error) {
    // Rien n'échoue après la publication : ce dossier n'est pas celui du lien.
    rmSync(out, { recursive: true, force: true })
    const message = error instanceof Error ? error.message : String(error)
    const why = stopping ? 'Compilation interrompue' : reason(output) || message
    writeStatus(p, { state: 'failed', build: null, ...git, startedAt, endedAt: Date.now(), package: null, error: why })
    const kept = existsSync(p.link) ? ', le paquet précédent reste en service' : ''
    say(`échec après ${seconds()}${kept} :\n${why}\nSortie complète : ${p.log}`)
    return null
  } finally {
    closeSync(log)
  }
}

// --- Paquets gardés --------------------------------------------------------------------------

/** `mine` : créé par cet outil, seul cas où il peut l'effacer. */
interface Package { out: string; dir: string | null; sources: string | null; time: number; mine: boolean }

/** Du dernier désigné au plus ancien. `dir` est `null` pour le reste d'une compilation tuée. */
export function packages(target: string): Package[] {
  const names = existsSync(target) ? readdirSync(target, { withFileTypes: true })
    .filter(entry => entry.isDirectory() && /^orcharness-[A-Za-z0-9]{6}$/.test(entry.name)).map(entry => entry.name) : []
  return names.map(name => {
    const out = join(target, name)
    const inner = readdirSync(out).find(n => n.startsWith('orcharness-') && existsSync(join(out, n, 'harness.json')))
    let sources = null
    try { sources = readFileSync(join(out, 'sources'), 'utf8') } catch {}
    const mark = statSync(join(out, MARK), { throwIfNoEntry: false })
    return { out, dir: inner ? join(out, inner) : null, sources, time: (mark ?? statSync(out)).mtimeMs, mine: mark !== undefined }
  }).sort((a, b) => b.time - a.time)
}

/** Les programmes en cours d'exécution, ou `null` si la liste manque ou peut être incomplète. */
export function executables(): string[] | null {
  try {
    if (process.platform === 'linux') {
      return readdirSync('/proc').filter(name => /^\d+$/.test(name)).flatMap(pid => {
        try { return [readlinkSync(`/proc/${pid}/exe`)] } catch {}
        // Programme protégé ou d'un autre compte : sa ligne de commande reste lisible.
        try {
          return readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0')
        } catch (error) {
          if (['ENOENT', 'ESRCH'].includes((error as { code?: string }).code ?? '')) return []
          throw error
        }
      })
    }
    const listed = Bun.spawnSync(['lsof', '-nP', '-w', '-d', 'txt', '-Fn'], { env: process.env, stderr: 'ignore' })
    const programs = listed.stdout.toString().split('\n').filter(line => line.startsWith('n')).map(line => line.slice(1))
    return listed.exitCode === 0 && programs.includes(realpathSync(process.execPath)) ? programs : null
  } catch {
    return null
  }
}

const RECENT = 10 * 60_000

/**
 * Efface les paquets devenus inutiles, et seulement ceux que cet outil a créés. À appeler sous le
 * verrou du dépôt : un dossier marqué sans paquet est alors le reste d'une compilation tuée.
 */
export function prune(p: Places, running = executables) {
  const real = (path: string) => (existsSync(path) ? realpathSync(path) : path)
  const link = linked(p)
  const all = packages(p.target)
  const current = all.find(item => item.dir !== null && link !== null && real(item.dir) === real(link))
  const previous = all.find(item => item.dir !== null && item !== current)
  const old = all.filter(item => item.mine && item !== current && item !== previous && Date.now() - item.time > RECENT)
  const used = old.length > 0 && running()
  if (!used) return
  for (const { out } of old) {
    if (!used.some(path => path.startsWith(real(out) + '/'))) rmSync(out, { recursive: true, force: true })
  }
}

// --- Surveillance ----------------------------------------------------------------------------

/** Aligne le lien sur les sources : un paquet gardé si l'une de ses empreintes convient, sinon un build. */
export async function follow(p: Places) {
  const asker = follower(p)
  const sources = present(p.checkout) ? fingerprint(p.checkout) : null
  const kept = sources && packages(p.target).find(item => item.dir !== null && item.sources === sources)
  if (!kept || !kept.dir) {
    await build(p, false, asker)
    return
  }
  const status = readStatus(p)
  if (linked(p) === kept.dir && status?.state === 'ready' && status.package === kept.dir) return
  const name = await publish(p, kept.dir, Date.now(), asker)
  if (name) say(`prêt : ${name} (déjà compilé)`)
}

export async function watch(p: Places, { poll = 500, quiet = 1500, max = 10_000 } = {}): Promise<never> {
  await exclusive(p.checkout, () => {
    // Sous le verrou, personne ne compile : cet état vient d'une compilation tuée.
    const status = readStatus(p)
    if (status?.state === 'building') {
      writeStatus(p, { ...status, state: 'failed', endedAt: Date.now(), error: 'Compilation interrompue' })
    }
  }, BUSY)
  const settle = new Settle(quiet, max)
  let choice: Choice | null = null
  let seen = ''
  let trouble = ''
  let swept = 0
  for (;;) {
    try {
      const now = readChoice(p)
      if (now !== choice) say(now === 'dev' ? `source « dev » : suit ${p.checkout}` : 'source « latest » : le dépôt voisin n’est pas compilé')
      choice = now
      // `--off` puis « dev » entre deux relevés laissent le même mot : le lien et chaque écriture
      // du choix (un nouveau fichier à chaque fois) comptent aussi.
      const written = statSync(p.choice, { throwIfNoEntry: false })
      const state = `${now} ${now === 'dev' && linked(p) !== null} ${written?.ino}:${written?.mtimeMs}`
      if (state !== seen) settle.reset()
      seen = state
      if (choice === 'dev' && settle.due(signature(p.checkout), Date.now())) {
        await exclusive(p.checkout, () => follow(p), BUSY)
      }
      // Chaque minute, et pas après un build : un paquet récent ne devient inutile que plus tard.
      if (Date.now() - swept > 60_000) {
        swept = Date.now()
        const lock = take(p.checkout)
        try { if (lock) prune(p) } finally { lock?.close() }
      }
      trouble = ''
    } catch (error) {
      // Disque plein, dossier illisible : l'app continue, le prochain changement réessaie.
      const message = error instanceof Error ? error.message : String(error)
      if (message !== trouble) say(message)
      trouble = message
    }
    await Bun.sleep(poll)
  }
}

// --- Commande --------------------------------------------------------------------------------

async function main(args: string[]) {
  const usage = (): never => {
    console.error('Usage : bun tools/dev-harness.ts [--off | --source dev|latest | --watch [--parent <pid>]] [--checkout <dossier>]')
    process.exit(2)
  }
  let mode = 'once'
  let choice: Choice | null = null
  let parent: number | null = null
  let checkout = resolve(root, '../orcharness')
  for (let i = 0; i < args.length; i++) {
    const value = () => args[++i] ?? usage()
    if (args[i] === '--off' || args[i] === '--watch') mode = args[i]!
    else if (args[i] === '--source') {
      mode = '--source'
      const word = value()
      choice = word === 'dev' || word === 'latest' ? word : usage()
    } else if (args[i] === '--parent') parent = Number(value()) || usage()
    else if (args[i] === '--checkout') checkout = resolve(value())
    else usage()
  }
  const p = places(checkout, resolve(root, process.env.CARGO_TARGET_DIR || 'target'))
  // Un vrai dossier à la place du lien empêche de publier, pas de choisir « latest ».
  if (choice === 'dev' || mode === 'once') linked(p)
  if (choice) return writeChoice(p, choice)
  if (mode === '--off') {
    mkdirSync(p.debug, { recursive: true })
    return exclusive(p.debug, () => {
      writeChoice(p, 'latest')
      const current = linked(p)
      if (!current) return
      stamp(current)
      unlinkSync(p.link)
    })
  }
  stopWith(parent)
  if (mode === '--watch') {
    if (process.env.INSER_HARNESS_PACKAGE) {
      say('INSER_HARNESS_PACKAGE choisit déjà le paquet : le dépôt voisin n’est pas compilé')
      process.exit(0)
    }
    return watch(p)
  }
  // Avant d'attendre le verrou : `--off` lancé entre-temps l'emporte.
  const asker = once(p)
  const dir = await exclusive(p.checkout, async () => {
    const built = await build(p, true, asker)
    if (built) prune(p)
    return built
  }, BUSY)
  if (!dir) process.exit(stopping ? 130 : 1)
  console.log(dir)
  process.exit(0)
}

if (import.meta.main) await main(process.argv.slice(2))
