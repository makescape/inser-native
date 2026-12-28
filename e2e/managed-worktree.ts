// D61. Toutes les adresses viennent du profil de recette, jamais du journal.
import { closeSync, constants, fstatSync, lstatSync, openSync, readFileSync, readdirSync, realpathSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/
const states = ['créée', 'libérée', 'recréée']

function file(path: string) {
  const stat = lstatSync(path)
  if (realpathSync(path) !== path || !stat.isFile() || stat.nlink !== 1 || stat.size > 4_000_000) {
    throw new Error('D61 · fichier de recette redirigé ou invalide')
  }
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW)
  try {
    const actual = fstatSync(fd)
    if (stat.ino !== actual.ino || stat.dev !== actual.dev || actual.nlink !== 1) {
      throw new Error('D61 · fichier remplacé pendant le contrôle')
    }
    return readFileSync(fd, 'utf8')
  } finally { closeSync(fd) }
}

function children(dir: string): string[] {
  if (realpathSync(dir) !== dir || !lstatSync(dir).isDirectory()) throw new Error('D61 · dossier redirigé')
  return readdirSync(dir).sort()
}

type Item = { taskId: string; kind: string; seq: number; turn?: number; payload: Record<string, unknown> }
type Entry = { role: string; turn: number; content: { type: string; text?: string }[] }

/** Entre la confirmation et la réouverture, relire la même session sans lancer Git
 * ni envoyer de message. Le dossier d'origine reste distinct à toutes les étapes. */
export function checkManaged(dataDir: string, state: string) {
  const root = realpathSync(dataDir)
  if (!states.includes(state) || !/^inser-e2e-D61-[a-zA-Z0-9]{6}$/.test(basename(root))
    || !lstatSync(dataDir).isDirectory() || basename(root) !== basename(dataDir) || dirname(root) !== realpathSync(tmpdir())) {
    throw new Error('D61 · étape et profil temporaire dédiés requis')
  }
  const parent = join(root, 'orcharness-bash')
  const ids = children(parent).filter(id => UUID.test(id))
  if (ids.length !== 1) throw new Error('D61 · une seule session Bash attendue')
  const record = join(parent, ids[0], 'session.json')
  const session = JSON.parse(file(record))
  const origin = join(root, 'projet', 'app')
  const branch = file(join(origin, '.git/refs/heads/main')).trim()
  const siblings = origin + '.worktrees'
  const name = 'bash-' + ids[0]
  const copy = join(siblings, name)
  const released = state === 'libérée'
  const count = state === 'recréée' ? 2 : 1
  const proof = session.managedWorktree
  const phase = 'task.worktree_released'
  if (session.origin !== origin || session.folder !== (released ? record : copy)
    || session.engine !== 'codex' || session.mode !== 'plan' || session.running !== false
    || proof?.version !== 1 || session.start?.commit !== branch || session.base !== branch
    || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(branch) || !/^desk-[a-zA-Z0-9_-]+$/.test(session.taskId)
    || file(join(origin, 'LISEZMOI.md')) !== 'Projet de recette.\n') {
    throw new Error('D61 · session, projet ou commit de la copie non confirmé')
  }
  const turns: Item[] = session.turnEvents
  const entries: Entry[] = session.entries
  const replies = ['NOISETIER', 'OLIVIER'].slice(0, count)
  const started = turns.filter(e => e.kind === 'turn.started')
  if (session.turns !== count || started.length !== count || entries.length !== 2 * count
    || turns.some((e, i) => e.taskId !== session.taskId || !Number.isSafeInteger(e.seq) || e.seq <= (i === 0 ? session.created : turns[i - 1].seq))
    || replies.some((word, i) => {
      const [input, answer] = entries.slice(i * 2, i * 2 + 2)
      const ask = 'Sans outil et sans modifier de fichier, réponds seulement ' + word + '.'
      return input.role !== 'user' || answer.role !== 'assistant' || input.turn !== i + 1 || answer.turn !== i + 1
        || input.content.length !== 1 || input.content[0].text !== ask || answer.content.length !== 1
        || answer.content[0].type !== 'text' || answer.content[0].text?.trim() !== word
        || started[i].turn !== i + 1 || started[i].payload.consigne !== ask || started[i].payload.repo !== copy
    })) throw new Error('D61 · tour manquant, supplémentaire ou sans réponse du moteur')
  const steps = turns.filter(e => e.kind.startsWith('task.worktree_'))
  const expected = ['task.worktree_release_started', phase, 'task.worktree_recreated']
    .slice(0, released ? 2 : count === 2 ? 3 : 0)
  if (steps.length !== expected.length || steps.some((s, i) => s.kind !== expected[i]
      || s.payload.path !== copy || s.payload.checkpoint !== branch || s.seq <= started[0].seq)
    || (released ? proof.release?.phase !== phase || proof.release.started !== steps[0].seq || proof.release.path !== copy
      : proof.release !== undefined)
    || (count === 2 && (steps[2].seq >= started[1].seq
      || started[1].payload.releaseReceipt !== 'release-' + steps[0].seq
      || !/^[a-f0-9]{32}$/.test(String(started[1].payload.idempotencyKeyDigest))))) {
    throw new Error('D61 · transitions ou preuve de reprise incohérentes')
  }
  const present = children(siblings).includes(name)
  if (present === released || (present && (children(copy).join('/') !== '.git/LISEZMOI.md'
      || file(join(copy, 'LISEZMOI.md')) !== 'Projet de recette.\n'))) {
    throw new Error('D61 · contenu ou présence de la copie inattendus')
  }
  return `D61 · copie ${state} · ${count} tour(s) · ${steps.length} transition(s) · projet intact`
}
