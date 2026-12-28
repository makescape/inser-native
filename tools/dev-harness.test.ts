// Tests du branchement sur ../orcharness, avec un faux dépôt et un faux script de paquet : rien
// n'est compilé et le vrai dépôt voisin n'est jamais lu.
//   bun test ./tools/dev-harness.test.ts
import { afterAll, afterEach, beforeAll, describe, expect, spyOn, test } from 'bun:test'
import {
  closeSync, copyFileSync, constants, existsSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, realpathSync,
  rmSync, symlinkSync, unlinkSync, utimesSync, writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import {
  build, exclusive, executables, fingerprint, follow, linked, packages, places, prune, readChoice, readStatus, reason, select,
  scratch, Settle, signature, writeChoice, type Places,
} from './dev-harness'

const TOOL = resolve(import.meta.dir, 'dev-harness.ts')

/** Un faux `scripts-package.ts` : un processus enfant qui dure (comme cargo), un paquet ou une erreur. */
const FAKE_PACKAGE = `
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
const out = process.argv[process.argv.indexOf('--out') + 1]
if (!existsSync(process.argv[process.argv.indexOf('--sdk') + 1] + '/pont')) throw new Error('pont absent')
const source = readFileSync('bash/main.rs', 'utf8').trim()
const git = (...args) => Bun.spawnSync(['git', ...args]).stdout.toString().trim()
const build = '0.0.1+' + git('rev-parse', 'HEAD').slice(0, 7) + (git('status', '--porcelain') ? '.dirty.' + Date.now() : '')
appendFileSync('journal', 'début ' + source + '\\n')
const delay = existsSync('delai') ? readFileSync('delai', 'utf8') : '0'
// Tant que « bavard » existe : écrit sans arrêt, et prend son temps pour s'arrêter.
Bun.spawnSync(['sh', '-c', 'trap "sleep 0.4; exit 1" TERM; echo $$ > pid; while [ -e bavard ]; do echo bruit >&2; sleep 0.05; done; exec sleep ' + delay], { stderr: 'inherit' })
if (source.startsWith('casse')) {
  console.error('   Compiling orcharness-bash\\nerror[E0308]: mismatched types\\n --> bash/main.rs:1:1\\nerror: could not compile')
  throw new Error('cargo build failed (code 101)')
}
const dir = out + '/orcharness-' + build
mkdirSync(dir + '/bin', { recursive: true })
writeFileSync(dir + '/harness.json', JSON.stringify({ version: build }))
writeFileSync(dir + '/bin/source', source)
appendFileSync('journal', 'fin ' + source + '\\n')
console.log(dir)
`

// Les verrous vont dans le dossier temporaire : le nôtre, retiré à la fin.
const temporary = process.env.TMPDIR
beforeAll(() => { process.env.TMPDIR = realpathSync(mkdtempSync(join(tmpdir(), 'dev-harness-test-'))) })
afterAll(() => {
  rmSync(process.env.TMPDIR!, { recursive: true, force: true })
  if (temporary === undefined) delete process.env.TMPDIR
  else process.env.TMPDIR = temporary
})

const running: Bun.Subprocess[] = []
afterEach(async () => {
  for (const child of running.splice(0)) {
    child.kill('SIGTERM')
    await child.exited
  }
})

function fake(): Places & { edit(text: string): void; journal(): string[]; delay(seconds: number): void } {
  const base = realpathSync(mkdtempSync(join(tmpdir(), 'dépôt-')))
  const checkout = join(base, 'orcharness')
  const files = {
    'Cargo.toml': '[workspace]\n', 'bash/Cargo.toml': '', 'bash/main.rs': 'un', 'scripts-package.ts': FAKE_PACKAGE,
    'kernel/claude-sdk/package.json': '{"scripts":{"build":"sleep 0.1; mkdir -p dist && touch dist/pont .neuf.bun-build"}}',
    '.gitignore': 'journal\ndelai\npid\nbavard\ndist\n*.bun-build\n',
  }
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(join(checkout, path, '..'), { recursive: true })
    writeFileSync(join(checkout, path), text)
  }
  const git = ['git', '-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false']
  for (const args of [['init', '-q'], ['add', '.'], ['commit', '-qm', 'un']]) {
    expect(Bun.spawnSync([...git, ...args], { cwd: checkout }).exitCode).toBe(0)
  }
  return {
    ...places(checkout, join(base, 'target')),
    edit: text => writeFileSync(join(checkout, 'bash/main.rs'), text),
    delay: seconds => writeFileSync(join(checkout, 'delai'), String(seconds)),
    journal: () => {
      try { return readFileSync(join(checkout, 'journal'), 'utf8').trim().split('\n') } catch { return [] }
    },
  }
}

/** Le contenu des sources du paquet lié. */
const active = (p: Places) => {
  const dir = linked(p)
  return dir && readFileSync(join(dir, 'bin/source'), 'utf8')
}

async function until(what: string, check: () => unknown, limit = 10_000) {
  const end = Date.now() + limit
  while (!check()) {
    if (Date.now() > end) throw new Error(`Toujours pas : ${what}`)
    await Bun.sleep(25)
  }
}

const alive = (pid: number) => {
  try { return process.kill(pid, 0) } catch { return false }
}

function tool(p: Places, ...args: string[]) {
  const env: Record<string, string | undefined> = { ...process.env, CARGO_TARGET_DIR: p.target }
  delete env.INSER_HARNESS_PACKAGE
  const child = Bun.spawn(['bun', TOOL, ...args, '--checkout', p.checkout], { env, stdout: 'pipe', stderr: 'pipe' })
  running.push(child)
  return child
}

const quiet = () => spyOn(console, 'error').mockImplementation(() => {})

describe('quand compiler', () => {
  test('regarde tout de suite, puis attend que les sources se taisent', () => {
    const settle = new Settle(1500, 10_000)
    expect(settle.due('a', 0)).toBe(true)
    expect(settle.due('a', 500)).toBe(false)
    expect(settle.due('b', 1000)).toBe(false)
    expect(settle.due('c', 2000)).toBe(false)
    expect(settle.due('c', 3400)).toBe(false)
    expect(settle.due('c', 3500)).toBe(true)
    expect(settle.due('c', 9000)).toBe(false)
  })
  test('un enregistrement par seconde ne repousse pas sans fin', () => {
    const settle = new Settle(1500, 10_000)
    settle.due('départ', 0)
    const due = []
    for (let now = 1000; now <= 30_000; now += 500) if (settle.due(`v${Math.floor(now / 1000)}`, now)) due.push(now)
    expect(due.length).toBe(2)
    expect(due[0]).toBe(11_000)
  })
  test('un changement annulé avant la fin de l’attente ne compte pas', () => {
    const settle = new Settle(1500, 10_000)
    settle.due('a', 0)
    expect(settle.due('b', 500)).toBe(false)
    expect(settle.due('a', 1000)).toBe(false)
    expect(settle.due('b', 9000)).toBe(false)
    expect(settle.due('b', 10_400)).toBe(false)
    expect(settle.due('b', 10_500)).toBe(true)
  })
  test('un dépôt qui disparaît est un changement', () => {
    const settle = new Settle(0, 0)
    settle.due('a', 0)
    expect(settle.due(null, 1)).toBe(true)
    expect(settle.due(null, 2)).toBe(false)
  })
})

describe('sources', () => {
  test('ignore ce qui n’entre pas dans le paquet', () => {
    const p = fake()
    const before = [signature(p.checkout), fingerprint(p.checkout)]
    for (const path of ['target/x.rs', 'docs/a.md', 'bash/docs/a.md', 'bash/tests/t.rs', 'bash/target/x', 'bash/.main.rs.swp',
      'bash/main.rs~', 'kernel/claude-sdk/node_modules/m/index.js', 'kernel/claude-sdk/dist/pont', 'journal']) {
      mkdirSync(join(p.checkout, path, '..'), { recursive: true })
      writeFileSync(join(p.checkout, path), 'bruit')
    }
    expect([signature(p.checkout), fingerprint(p.checkout)]).toEqual(before)
    // Un dossier `tests` sans manifeste à côté est un module compilé.
    mkdirSync(join(p.checkout, 'bash/src/tests'), { recursive: true })
    writeFileSync(join(p.checkout, 'bash/src/tests/mod.rs'), '')
    expect(fingerprint(p.checkout)).not.toBe(before[1]!)
  })
  test('un fichier partagé par les deux hôtes compte', () => {
    const p = fake()
    const before = [signature(p.checkout), fingerprint(p.checkout)]
    mkdirSync(join(p.checkout, 'shared'), { recursive: true })
    writeFileSync(join(p.checkout, 'shared/folder_file.rs'), '// partagé')
    expect(signature(p.checkout)).not.toBe(before[0]!)
    expect(fingerprint(p.checkout)).not.toBe(before[1]!)
  })
  test('un enregistrement à vide change le relevé, pas l’empreinte', () => {
    const p = fake()
    const before = [signature(p.checkout), fingerprint(p.checkout)]
    utimesSync(join(p.checkout, 'bash/main.rs'), 1, 1)
    expect(signature(p.checkout)).not.toBe(before[0]!)
    expect(fingerprint(p.checkout)).toBe(before[1]!)
  })
  test('un lien en boucle ne bloque pas, un dépôt absent se reconnaît', () => {
    const p = fake()
    symlinkSync('..', join(p.checkout, 'bash/boucle'))
    expect(signature(p.checkout)).toBeString()
    rmSync(p.checkout, { recursive: true })
    expect(signature(p.checkout)).toBeNull()
  })
})

describe('choix', () => {
  test('sans choix lisible, dev seulement quand un paquet est lié', () => {
    const p = fake()
    expect(readChoice(p)).toBe('latest')
    mkdirSync(p.debug, { recursive: true })
    writeFileSync(p.choice, 'nimporte')
    expect(readChoice(p)).toBe('latest')
    select(p, p.target)
    expect(readChoice(p)).toBe('dev')
    writeFileSync(p.choice, 'latest\n')
    expect(readChoice(p)).toBe('latest')
  })
  test('s’écrit en un mot, sans fichier temporaire oublié', () => {
    const p = fake()
    writeChoice(p, 'latest')
    writeChoice(p, 'dev')
    expect(readFileSync(p.choice, 'utf8')).toBe('dev')
    expect(readdirSync(p.debug)).toEqual(['orcharness-source'])
  })
  test('les commandes de make posent le choix', async () => {
    const p = fake()
    expect(await tool(p, '--source', 'autre').exited).toBe(2)
    expect(existsSync(p.choice)).toBe(false)
    expect(await tool(p, '--source', 'latest').exited).toBe(0)
    expect(readChoice(p)).toBe('latest')
    const once = tool(p)
    expect(await once.exited).toBe(0)
    expect((await new Response(once.stdout).text()).trim()).toBe(linked(p)!)
    expect(readChoice(p)).toBe('dev')
    p.edit('casse')
    writeChoice(p, 'latest')
    expect(await tool(p).exited).toBe(1)
    expect(readChoice(p)).toBe('latest')
    expect(await tool(p, '--off').exited).toBe(0)
    expect([linked(p), readChoice(p)]).toEqual([null, 'latest'])
  })
  test('un vrai dossier à la place du lien n’est jamais remplacé', () => {
    const p = fake()
    mkdirSync(p.link, { recursive: true })
    expect(() => select(p, p.target)).toThrow('Chemin déjà occupé')
    expect(lstatSync(p.link).isDirectory()).toBe(true)
  })
  test('le lien temporaire ne prend ni n’efface un nom déjà pris', () => {
    const p = fake()
    const unique = scratch.name
    const taken = `${p.link}.pris.tmp`
    mkdirSync(taken, { recursive: true })
    writeFileSync(join(taken, 'contenu'), 'à garder')
    try {
      scratch.name = () => taken
      expect(() => select(p, p.target)).toThrow()
    } finally {
      scratch.name = unique
    }
    expect([linked(p), readFileSync(join(taken, 'contenu'), 'utf8')]).toEqual([null, 'à garder'])
    select(p, p.target)
    expect(linked(p)).toBe(p.target)
  })
  test('un vrai dossier à la place du lien laisse choisir latest, pas publier', async () => {
    const p = fake()
    mkdirSync(p.link, { recursive: true })
    expect(await tool(p, '--source', 'dev').exited).toBe(1)
    expect(await tool(p).exited).toBe(1)
    expect(existsSync(p.choice)).toBe(false)
    expect(await tool(p, '--source', 'latest').exited).toBe(0)
    expect(readChoice(p)).toBe('latest')
    const watcher = tool(p, '--watch')
    await Bun.sleep(700)
    expect(watcher.exitCode).toBeNull()
    expect([lstatSync(p.link).isDirectory(), p.journal()]).toEqual([true, []])
  })
})

describe('compilation', () => {
  test('building puis ready, et le lien change', async () => {
    const mute = quiet()
    const p = fake()
    p.delay(0.3)
    const work = build(p, false)
    const during = readStatus(p)!
    expect(during).toMatchObject({ state: 'building', build: null, dirty: false, endedAt: null, package: null, error: null })
    expect(during.revision).toMatch(/^[0-9a-f]{7}$/)
    expect(linked(p)).toBeNull()
    const dir = await work
    expect(linked(p)).toBe(dir)
    expect(readStatus(p)).toMatchObject({
      state: 'ready', build: `0.0.1+${during.revision}`, revision: during.revision, dirty: false, package: dir, startedAt: during.startedAt,
    })
    p.edit('deux')
    await build(p, false)
    expect(readStatus(p)).toMatchObject({ state: 'ready', dirty: true })
    expect(active(p)).toBe('deux')
    mute.mockRestore()
  })
  test('un échec garde le paquet, donne la raison et ne laisse rien sur le disque', async () => {
    const mute = quiet()
    const p = fake()
    const good = await build(p, false)
    p.edit('casse')
    expect(await build(p, false)).toBeNull()
    expect(linked(p)).toBe(good)
    const status = readStatus(p)!
    expect(status).toMatchObject({ state: 'failed', build: null, package: null, dirty: true })
    expect(status.endedAt).toBeNumber()
    // Sans la progression de cargo ni l'extrait du script que bun ajoute.
    expect(status.error).toBe('error[E0308]: mismatched types\n --> bash/main.rs:1:1\nerror: could not compile')
    expect(readFileSync(p.log, 'utf8')).toContain('Compiling orcharness-bash')
    expect(packages(p.target).length).toBe(1)
    mute.mockRestore()
  })
  test('ne laisse rien dans le dépôt voisin et n’y efface rien', async () => {
    const mute = quiet()
    const p = fake()
    const bridge = join(p.checkout, 'kernel/claude-sdk')
    const work = build(p, false)
    // Un build du pont lancé à la main au même moment.
    mkdirSync(join(bridge, 'dist/.build-voisin'), { recursive: true })
    writeFileSync(join(bridge, '.voisin.bun-build'), '')
    const dir = await work
    expect(readdirSync(bridge).sort()).toEqual(['.voisin.bun-build', 'dist', 'package.json'])
    expect(readdirSync(join(bridge, 'dist'))).toEqual(['.build-voisin'])
    // Ni dans le paquet : la copie du pont et ses dépendances ne servent qu'au build.
    expect(readdirSync(dirname(dir!)).length).toBe(3)
    mute.mockRestore()
  })
  test('un journal qui ne s’écrit plus arrête la compilation avant de rendre le verrou', async () => {
    const mute = quiet()
    const p = fake()
    mkdirSync(p.debug, { recursive: true })
    // Un tube dont le lecteur s'en va : l'écriture échoue, comme sur un disque plein.
    expect(Bun.spawnSync(['mkfifo', p.log]).exitCode).toBe(0)
    const reader = openSync(p.log, constants.O_RDWR | constants.O_NONBLOCK)
    writeFileSync(join(p.checkout, 'bavard'), '')
    const work = exclusive(p.checkout, () => build(p, false))
    const pid = join(p.checkout, 'pid')
    await until('compilation', () => existsSync(pid) && readFileSync(pid, 'utf8').trim())
    const compiler = Number(readFileSync(pid, 'utf8'))
    closeSync(reader)
    expect(await work).toBeNull()
    expect(alive(compiler)).toBe(false)
    expect(readStatus(p)!.state).toBe('failed')
    expect(packages(p.target)).toEqual([])
    mute.mockRestore()
  })
  test('une publication qui échoue ne change pas le lien', async () => {
    const mute = quiet()
    const p = fake()
    const good = await build(p, false)
    p.delay(0.3)
    const unique = scratch.name
    try {
      for (const [text, blocked] of [['deux', p.status], ['trois', p.choice]] as const) {
        writeChoice(p, 'latest')
        p.edit(text)
        const work = build(p, false)
        // La prochaine écriture de ce fichier tombe sur un dossier qui n'est pas à l'outil.
        const taken = `${blocked}.pris.tmp`
        mkdirSync(taken)
        writeFileSync(join(taken, 'contenu'), 'à garder')
        let armed = true
        scratch.name = path => (path === blocked && armed ? ((armed = false), taken) : unique(path))
        expect(await work).toBeNull()
        expect([linked(p), readChoice(p), readStatus(p)!.state]).toEqual([good, 'latest', 'failed'])
        expect(packages(p.target).length).toBe(1)
        expect(readFileSync(join(taken, 'contenu'), 'utf8')).toBe('à garder')
        expect(readdirSync(p.debug).filter(name => name.endsWith('.tmp'))).toEqual([`${blocked.split('/').at(-1)}.pris.tmp`])
        rmSync(taken, { recursive: true })
        scratch.name = unique
      }
    } finally {
      scratch.name = unique
    }
    // Une fois le lien remplacé, la publication est faite : le reste se signale sans la démentir.
    p.edit('quatre')
    const work = build(p, false)
    rmSync(p.status)
    mkdirSync(p.status)
    const dir = await work
    expect(dir).toBeString()
    expect([linked(p), active(p)]).toEqual([dir, 'quatre'])
    mute.mockRestore()
  })
  test('un dépôt absent est un échec expliqué', async () => {
    const mute = quiet()
    const p = fake()
    const good = await build(p, false)
    rmSync(p.checkout, { recursive: true })
    await follow(p)
    expect(readStatus(p)).toMatchObject({ state: 'failed', revision: '', error: `Dépôt Orcharness introuvable : ${p.checkout}` })
    expect(linked(p)).toBe(good)
    mute.mockRestore()
  })
  test('revenir à des sources déjà compilées reprend leur paquet', async () => {
    const mute = quiet()
    const p = fake()
    writeChoice(p, 'dev')
    await follow(p)
    const first = linked(p)
    p.edit('deux')
    await follow(p)
    p.edit('casse')
    await follow(p)
    expect(readStatus(p)!.state).toBe('failed')
    p.edit('un')
    await follow(p)
    expect(linked(p)).toBe(first)
    expect(readStatus(p)).toMatchObject({ state: 'ready', package: first, error: null })
    expect(p.journal().filter(line => line.startsWith('début'))).toEqual(['début un', 'début deux', 'début casse'])
    mute.mockRestore()
  })
  test('une source remise en l’état pendant la compilation ne valide pas le paquet', async () => {
    const mute = quiet()
    const p = fake()
    p.delay(0.3)
    const work = build(p, false)
    p.edit('passage')
    await Bun.sleep(20)
    p.edit('un')
    await work
    expect(packages(p.target)[0]!.sources).toBeNull()
    mute.mockRestore()
  })
  test('la raison reste bornée', () => {
    const many = Array.from({ length: 500 }, (_, i) => `error[E0${i}]: ${'x'.repeat(300)}`).join('\n')
    expect(reason(many).length).toBeLessThanOrEqual(4000)
    expect(reason('\u001b[31merror\u001b[0m: réseau\n      at run (/x.ts:1:2)\nBun v1.4.5 (macOS)')).toBe('error: réseau')
    expect(reason('sans\nerreur nommée')).toBe('sans\nerreur nommée')
  })
})

const MARK = '.inser-dev-harness'
/** Recule la dernière désignation d'un paquet de `minutes`. */
function age(dir: string, minutes: number) {
  const then = new Date(Date.now() - minutes * 60_000)
  utimesSync(join(dirname(dir), MARK), then, then)
}

describe('ménage', () => {
  /** Quatre paquets, désignés il y a plus de dix minutes, du plus ancien au plus récent. */
  async function four() {
    const p = fake()
    const dirs: string[] = []
    for (const text of ['un', 'deux', 'trois', 'quatre']) {
      p.edit(text)
      dirs.push((await build(p, false))!)
    }
    dirs.forEach((dir, i) => age(dir, 20 - i))
    return { p, dirs }
  }
  test('garde le paquet lié, le précédent et ceux qui servent', async () => {
    const mute = quiet()
    const { p, dirs } = await four()
    prune(p, () => null)
    expect(dirs.map(existsSync)).toEqual([true, true, true, true])
    prune(p, () => [`${dirs[0]}/bin/orcharness-bash`])
    expect(dirs.map(existsSync)).toEqual([true, false, true, true])
    mute.mockRestore()
  })
  test('garde dix minutes un paquet que le lien vient de quitter', async () => {
    const mute = quiet()
    const { p, dirs } = await four()
    // Une app a pu lire le lien juste avant chacun de ces changements.
    select(p, dirs[0]!)
    age(dirs[0]!, 20)
    select(p, dirs[1]!)
    select(p, dirs[3]!)
    prune(p, () => [])
    expect(dirs.map(existsSync)).toEqual([true, true, false, true])
    age(dirs[3]!, 20)
    expect(await tool(p, '--off').exited).toBe(0)
    age(dirs[0]!, 11)
    age(dirs[1]!, 9)
    prune(p, () => [])
    expect(dirs.map(existsSync)).toEqual([false, true, false, true])
    mute.mockRestore()
  })
  test('n’efface que les dossiers marqués par cet outil', async () => {
    const mute = quiet()
    const { p, dirs } = await four()
    const old = new Date(0)
    const folder = (name: string) => {
      const out = join(p.target, name)
      mkdirSync(out)
      return out
    }
    const backup = folder('orcharness-backup')
    writeFileSync(join(backup, 'notes'), 'à moi')
    const killed = folder('orcharness-killed')
    writeFileSync(join(killed, MARK), '')
    utimesSync(join(killed, MARK), old, old)
    // Un paquet d'avant le marqueur.
    rmSync(join(dirname(dirs[0]!), MARK))
    for (const out of [backup, dirname(dirs[0]!)]) utimesSync(out, old, old)
    prune(p, () => [])
    expect([backup, killed, ...dirs].map(existsSync)).toEqual([true, false, true, false, true, true])
    mute.mockRestore()
  })
  test('voit un vrai processus lancé depuis un ancien paquet', async () => {
    const mute = quiet()
    const { p, dirs } = await four()
    const program = join(dirs[0]!, 'bin/orcharness-bash')
    copyFileSync(process.execPath, program, constants.COPYFILE_FICLONE)
    const daemon = Bun.spawn([program, '-e', 'console.log(1); setTimeout(() => {}, 60_000)'], { stdout: 'pipe' })
    running.push(daemon)
    await daemon.stdout.getReader().read()
    expect(executables()).toContain(program)
    prune(p)
    expect(dirs.map(existsSync)).toEqual([true, false, true, true])
    daemon.kill()
    await daemon.exited
    // Le suivi fait le ménage à son lancement, même en « latest ».
    writeChoice(p, 'latest')
    tool(p, '--watch')
    await until('ménage', () => !existsSync(dirs[0]!))
    expect(dirs.map(existsSync)).toEqual([false, false, true, true])
    mute.mockRestore()
  })
  test.if(process.platform === 'darwin')('une liste de processus incomplète ne vaut rien', () => {
    const p = fake()
    const lsof = join(p.checkout, 'lsof')
    const path = process.env.PATH
    try {
      process.env.PATH = `${p.checkout}:${path}`
      for (const [end, full] of [['exit 1', true], ['exit 0', false], ['kill -9 $$', true]] as const) {
        const programs = ['/bin/sh', ...(full ? [realpathSync(process.execPath)] : [])]
        writeFileSync(lsof, `#!/bin/sh\n${programs.map(name => `echo 'n${name}'`).join('\n')}\n${end}\n`, { mode: 0o755 })
        expect(executables()).toBeNull()
      }
    } finally {
      process.env.PATH = path
    }
    expect(executables()).toContain(realpathSync(process.execPath))
  })
})

describe('surveillance', () => {
  test('recompile une fois après un changement en cours de route, jamais deux à la fois', async () => {
    const p = fake()
    p.delay(1)
    writeChoice(p, 'dev')
    tool(p, '--watch')
    await until('première compilation', () => p.journal().includes('début un'))
    for (const text of ['deux', 'trois', 'quatre']) {
      p.edit(text)
      await Bun.sleep(100)
    }
    expect(readStatus(p)!.state).toBe('building')
    await until('paquet à jour', () => active(p) === 'quatre' && readStatus(p)!.state === 'ready')
    await Bun.sleep(2500)
    const journal = p.journal()
    expect(journal.filter(line => line.startsWith('début')).length).toBe(2)
    expect(journal.map(line => line.split(' ')[0])).toEqual(['début', 'fin', 'début', 'fin'])
  }, 20_000)
  test('dort en latest, se réveille quand l’app écrit dev, et survit à un échec', async () => {
    const p = fake()
    writeChoice(p, 'latest')
    tool(p, '--watch')
    await Bun.sleep(1200)
    expect(p.journal()).toEqual([])
    writeChoice(p, 'dev')
    await until('réveil', () => active(p) === 'un')
    p.edit('casse')
    await until('échec', () => readStatus(p)!.state === 'failed')
    expect(active(p)).toBe('un')
    p.edit('réparé')
    await until('réparation', () => active(p) === 'réparé')
  }, 20_000)
  test('un lien retiré puis « dev » choisi entre deux relevés est reposé', async () => {
    const p = fake()
    writeChoice(p, 'dev')
    tool(p, '--watch')
    // Comme `--off` puis les Réglages, sans relevé entre les deux : juste après la publication,
    // puis une fois le suivi au repos.
    for (const pause of [0, 600]) {
      await until('paquet lié', () => active(p) === 'un' && readStatus(p)!.state === 'ready', 10_000)
      await Bun.sleep(pause)
      await exclusive(p.debug, () => {
        writeChoice(p, 'latest')
        unlinkSync(p.link)
      })
      writeChoice(p, 'dev')
      await until('lien reposé', () => active(p) === 'un', 3000)
    }
    expect(p.journal()).toEqual(['début un', 'fin un'])
  })
  test('le choix passé à latest pendant l’attente du verrou annule la compilation', async () => {
    const p = fake()
    writeChoice(p, 'dev')
    tool(p, '--watch')
    await until('premier paquet', () => active(p) === 'un')
    await exclusive(p.checkout, async () => {
      p.edit('deux')
      // Le suivi a vu le changement et attend le verrou.
      await Bun.sleep(2800)
      writeChoice(p, 'latest')
    })
    await Bun.sleep(800)
    expect(p.journal()).toEqual(['début un', 'fin un'])
    writeChoice(p, 'dev')
    await until('reprise', () => active(p) === 'deux')
  }, 20_000)
  test('--off pendant une compilation l’emporte, et son paquet resservira', async () => {
    const mute = quiet()
    const p = fake()
    await build(p, false)
    const before = readStatus(p)
    for (const text of ['deux', 'trois']) {
      p.edit(text)
      p.delay(1)
      // Par `make dev-harness`, puis par le suivi.
      const work = text === 'deux' ? tool(p).exited : follow(p).then(() => 1)
      await until('compilation', () => p.journal().includes(`début ${text}`))
      expect(await tool(p, '--off').exited).toBe(0)
      expect(await work).toBe(1)
      expect(p.journal()).toContain(`fin ${text}`)
      expect([linked(p), readChoice(p), readStatus(p)]).toEqual([null, 'latest', before])
      writeChoice(p, 'dev')
    }
    await follow(p)
    expect(active(p)).toBe('trois')
    expect(p.journal().filter(line => line === 'début trois').length).toBe(1)
    mute.mockRestore()
  }, 20_000)
  test('un arrêt en pleine compilation tue tout le groupe et le dit', async () => {
    const p = fake()
    p.delay(60)
    writeChoice(p, 'dev')
    const watcher = tool(p, '--watch')
    await until('compilation', () => existsSync(join(p.checkout, 'pid')))
    await Bun.sleep(50)
    const compiler = Number(readFileSync(join(p.checkout, 'pid'), 'utf8'))
    expect(alive(compiler)).toBe(true)
    watcher.kill('SIGINT')
    expect(await watcher.exited).toBe(130)
    await until('fin du compilateur', () => !alive(compiler), 1000)
    expect(readStatus(p)).toMatchObject({ state: 'failed', error: 'Compilation interrompue' })
    expect(packages(p.target)).toEqual([])
  })
  test('s’arrête quand son parent disparaît, même sans signal', async () => {
    const p = fake()
    p.delay(60)
    writeChoice(p, 'dev')
    // Comme la recette de make : le shell lance le suivi, puis devient watchexec.
    const parent = Bun.spawn(['sh', '-c', `bun '${TOOL}' --watch --parent $$ --checkout '${p.checkout}' & echo $!; exec sleep 60`], {
      env: { ...process.env, INSER_HARNESS_PACKAGE: '', CARGO_TARGET_DIR: p.target }, stdout: 'pipe', stderr: 'ignore',
    })
    running.push(parent)
    const { value } = await parent.stdout.getReader().read()
    const watcher = Number(new TextDecoder().decode(value))
    await until('compilation', () => existsSync(join(p.checkout, 'pid')))
    await Bun.sleep(50)
    const compiler = Number(readFileSync(join(p.checkout, 'pid'), 'utf8'))
    expect([alive(watcher), alive(compiler)]).toEqual([true, true])
    parent.kill('SIGKILL')
    await until('fin du suivi', () => !alive(watcher) && !alive(compiler), 3000)
    expect(readStatus(p)!.state).toBe('failed')
  })
  test('deux suivis du même dépôt se relaient, et un état figé est repris', async () => {
    const p = fake()
    const other = { ...p, ...places(p.checkout, `${p.target}-2`) }
    p.delay(0.7)
    writeChoice(p, 'dev')
    writeChoice(other, 'dev')
    tool(p, '--watch')
    tool(other, '--watch')
    await until('les deux paquets', () => active(p) === 'un' && active(other) === 'un')
    expect(p.journal()).toEqual(['début un', 'fin un', 'début un', 'fin un'])

    const stale = fake()
    writeChoice(stale, 'latest')
    writeFileSync(stale.status, JSON.stringify({ state: 'building', startedAt: 1 }))
    tool(stale, '--watch')
    await until('reprise', () => readStatus(stale)!.state === 'failed')
  }, 20_000)
  test('le verrou se rend après une erreur', async () => {
    const p = fake()
    await expect(exclusive(p.checkout, () => { throw new Error('non') })).rejects.toThrow('non')
    expect(await exclusive(p.checkout, () => 'oui')).toBe('oui')
  })
})
