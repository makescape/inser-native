// Recettes de revue du seul projet jetable. Aucun nom de fichier issu d'un flow.
import { Database } from 'bun:sqlite'
import {
  closeSync, constants, existsSync, fstatSync, ftruncateSync, lstatSync, openSync, readFileSync,
  readdirSync, realpathSync, unlinkSync, writeFileSync, writeSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

const prefix = (n: number) => Array.from({ length: n }, (_, i) => 'Contexte ' + (i + 1) + '\n').join('')
const removed = 'Saule\nPommier\nFrêne\n'
const added = 'Amande\nPêche\nCerise\nPoire\nPrune\n'
const kept = prefix(7) + added
const moved = prefix(11) + added

function rootOf(dataDir: string, code: 'D32' | RenameFixture = 'D32') {
  const root = realpathSync(dataDir)
  const found = /^inser-e2e-(D32|D57|D58)-[a-zA-Z0-9]{6}$/.exec(basename(root))
  if (!found || found[1] !== code || basename(root) !== basename(dataDir)
    || !lstatSync(dataDir).isDirectory() || dirname(root) !== realpathSync(tmpdir())
    || realpathSync(dirname(dataDir)) !== dirname(root)) throw new Error(code + ' · profil temporaire direct requis')
  return root
}

function project(dataDir: string, code: 'D32' | RenameFixture = 'D32') {
  const repo = join(rootOf(dataDir, code), 'projet', 'app')
  if (realpathSync(repo) !== repo) throw new Error(code + ' · projet redirigé')
  return repo
}

type RenameFixture = 'D57' | 'D58'
const formulas = '# Calculs de la recette\n' + Array.from({ length: 20 }, (_, i) =>
  '\ndef calcul_' + (i + 1) + '(valeurs):\n    # Somme pondérée numéro ' + (i + 1) + '\n    return sum(valeurs) * ' + (i + 1) + '\n',
).join('')

export function seedRename(dataDir: string, code: RenameFixture) {
  writeFileSync(join(project(dataDir, code), 'calculs.py'), formulas, { flag: 'wx' })
}

// Avant l’ouverture d’Inser, préparer un renommage que Git peut attester même sans checkpoint.
export function renameForBash(dataDir: string) {
  const repo = project(dataDir, 'D58')
  const before = join(repo, 'calculs.py')
  checkFile(before)
  if (readFileSync(before, 'utf8') !== formulas) throw new Error('D58 · fichier de départ inattendu')
  writeFileSync(join(repo, 'tarifs printemps.py'), formulas.replace('def calcul_1(', 'def tarif_1('), { flag: 'wx' })
  unlinkSync(before)
}

export function seedReview(dataDir: string) {
  const repo = project(dataDir)
  writeFileSync(join(repo, 'depart.txt'), prefix(19) + removed, { flag: 'wx' })
  writeFileSync(join(repo, 'fruits.txt'), prefix(7), { flag: 'wx' })
}

function replace(path: string, before: string, after: string) {
  const fd = openSync(path, constants.O_RDWR | constants.O_NOFOLLOW | constants.O_NONBLOCK)
  try {
    const stat = fstatSync(fd)
    if (!stat.isFile() || stat.nlink !== 1 || stat.size !== Buffer.byteLength(before) || readFileSync(fd, 'utf8') !== before) {
      throw new Error('D32 · le fichier témoin a changé')
    }
    const bytes = Buffer.from(after)
    if (writeSync(fd, bytes, 0, bytes.length, 0) !== bytes.length) throw new Error('D32 · écriture incomplète')
    ftruncateSync(fd, bytes.length)
  } finally {
    closeSync(fd)
  }
}

export function editReview(dataDir: string, step: string) {
  const repo = project(dataDir)
  const file = join(repo, 'fruits.txt')
  if (step === 'début') {
    replace(join(repo, 'depart.txt'), prefix(19) + removed, prefix(19))
    replace(file, prefix(7), kept)
  } else if (step === 'décaler') {
    replace(file, kept, moved)
  } else if (step === 'remettre') {
    replace(file, moved, kept)
  } else {
    throw new Error('D32 · étape inconnue')
  }
  return step === 'décaler' ? 'fruits.txt · lignes 12 à 16' : 'fruits.txt · lignes 8 à 12'
}

// Les deux journaux sont relus sans toucher au profil personnel.
function checkFile(path: string) {
  const stat = lstatSync(path)
  if (!stat.isFile() || stat.nlink !== 1 || stat.size > 64 * 1024 * 1024 || realpathSync(path) !== path) {
    throw new Error('D32 · journal redirigé ou trop grand')
  }
}

function requests(root: string, host: string): { task: string; list: string[] } {
  if (host === 'kernel') {
    const dbPath = join(root, 'orcharness/journal.sqlite3')
    for (const file of [dbPath, dbPath + '-wal', dbPath + '-shm']) {
      if (file === dbPath || existsSync(file)) checkFile(file)
    }
    const db = new Database(dbPath, { readonly: true })
    try {
      const rows = db.query<{ id: string; text: string }, []>(
        "SELECT task_id AS id, json_extract(payload,'$.consigne') AS text FROM events WHERE kind='turn.started' ORDER BY seq",
      ).all()
      if (new Set(rows.map(r => r.id)).size !== 1) throw new Error('D32 · une session Kernel attendue')
      return { task: rows[0].id, list: rows.map(r => r.text) }
    } finally { db.close() }
  }
  if (host !== 'bash') throw new Error('D32 · hôte invalide')
  const dir = join(root, 'orcharness-bash')
  if (realpathSync(dir) !== dir) throw new Error('D32 · données Bash redirigées')
  const ids = readdirSync(dir).filter(id => /^[a-f0-9-]{36}$/.test(id))
  if (ids.length !== 1) throw new Error('D32 · une session Bash attendue')
  const session = join(dir, ids[0], 'session.json')
  checkFile(session)
  const data = JSON.parse(readFileSync(session, 'utf8'))
  const turns = data.turnEvents.filter((e: { kind: string }) => e.kind === 'turn.started')
  const user = data.entries.filter((e: { role: string }) => e.role === 'user')
  if (turns.length !== user.length || data.turns !== user.length) throw new Error('D32 · un message attendu par tour')
  const list = user.map((e: { content: { type: string; text: string }[] }) => {
    if (e.content.length !== 1 || e.content[0].type !== 'text') throw new Error('D32 · contenu inattendu')
    return e.content[0].text
  })
  // Le dossier du démon est un UUID de stockage. Inser garde les brouillons par identifiant de tâche.
  if (typeof data.taskId !== 'string' || !data.taskId) throw new Error('D32 · identifiant Bash manquant')
  return { task: data.taskId, list }
}

const message = 'Réponds uniquement par le mot de contrôle de la note et le code du terminal, séparés par une espace. Aucun outil.'
const terminal = /^Terminal output, line [1-9]\d*:\n```\nERREUR_D32\n```$/
const note = (first: number) => 'Review note on fruits.txt, lines ' + first + '-' + (first + 4)
  + ' (after side of the unstaged changes index..working tree):\n```\n' + added + '```\nMot de contrôle MANGUE'

function draftOf(root: string, host: string) {
  const { task, list } = requests(root, host)
  if (list.length !== 1 || !task || task.length > 100) throw new Error('Une session attendue avant la revue')
  const dir = join(root, 'inser/roaming/agents/compose/drafts')
  const read = (suffix: string) => {
    const file = join(dir, Buffer.from(task + suffix).toString('hex') + '.json')
    checkFile(file)
    return JSON.parse(readFileSync(file, 'utf8'))
  }
  const draft = read('')
  const cards = read('#extraits')
  if (!Array.isArray(draft.files) || draft.files.length
    || cards.task !== task || !cards.profile?.startsWith(host + '-')
    || !Array.isArray(cards.pieces)) throw new Error('Brouillon de revue non conforme')
  return { text: draft.text, pieces: cards.pieces }
}

// La sélection du terminal pourrait dépasser le témoin. Refuser toute autre ligne avant le premier essai d'envoi.
export function checkReviewDraft(dataDir: string, host: string) {
  const cards = draftOf(rootOf(dataDir), host)
  if (cards.text !== message || cards.pieces.length !== 2) throw new Error('D32 · brouillon non conforme')
  const [review, excerpt] = cards.pieces
  if (review?.type !== 'reviewNote' || review.path !== 'fruits.txt' || review.side !== 'after'
    || review.firstLine !== 8 || review.lastLine !== 12 || review.excerpt !== added.trimEnd()
    || review.comment !== 'Mot de contrôle MANGUE' || review.preview !== note(8)) throw new Error('D32 · note non conforme')
  if (excerpt?.type !== 'excerpt' || excerpt.origin?.kind !== 'terminal' || excerpt.origin.command != null
    || excerpt.text !== 'ERREUR_D32' || !terminal.test(excerpt.preview)) throw new Error('D32 · sélection du terminal non conforme')
  return 'D32 · ' + host + ' · consigne, remarque et sélection vérifiées avant envoi'
}

export function checkReview(dataDir: string, host: string, sent: boolean) {
  const { list } = requests(rootOf(dataDir), host)
  if (list.length !== (sent ? 2 : 1)) throw new Error('D32 · nombre de départs incorrect')
  if (!sent) return 'D32 · ' + host + ' · aucun envoi avant rattachement'
  const prefix = message + '\n\n' + note(12) + '\n\n'
  if (!list[1].startsWith(prefix) || !terminal.test(list[1].slice(prefix.length))) {
    throw new Error('D32 · note ou extrait différent ou en double')
  }
  return 'D32 · ' + host + ' · un seul envoi, une note lignes 12 à 16 et un extrait du terminal'
}

const renameMessage = 'Sans outil ni ponctuation, réponds par le seul mot qui suit « Repère » dans la remarque marquée « unchanged lines ». Ignore les deux autres remarques.'
const notes = [
  { line: 3, side: 'before', excerpt: 'def calcul_1(valeurs):', comment: 'Repère ARDOISE' },
  { line: 5, side: 'after', excerpt: '    return sum(valeurs) * 1', comment: 'Repère IVOIRE' },
  { line: 3, side: 'after', excerpt: 'def tarif_1(valeurs):', comment: 'Repère PASTEL' },
]

function expectedNote(note: typeof notes[number], bounds: string) {
  const kept = note.line === 5 ? 'unchanged lines, ' : ''
  return 'Review note on calculs.py → tarifs printemps.py, line ' + note.line
    + ' (' + kept + note.side + ' side of the ' + bounds + '):\n'
    + '```\n' + note.excerpt + '\n```\n' + note.comment
}

export function checkRename(dataDir: string, host: string, sent: boolean) {
  if (host !== 'kernel' && host !== 'bash') throw new Error('Revue · hôte invalide')
  const code = host === 'kernel' ? 'D57' : 'D58'
  const root = rootOf(dataDir, code)
  const draft = sent ? null : draftOf(root, host)
  const list = sent ? requests(root, host).list : []
  if (draft && (draft.text !== renameMessage || draft.pieces.length !== notes.length)) {
    throw new Error(code + ' · consigne ou nombre de remarques incorrect')
  }
  if (sent && list.length !== 2) throw new Error(code + ' · deux tours attendus')
  const msg = draft ? draft.pieces[0]?.preview : list[1]
  const origin = host === 'kernel'
    ? /side of the (session diff [0-9a-f]{10}\.\.[0-9a-f]{10})\)/
    : /side of the (staged changes [0-9a-f]{10}\.\.index)\)/
  const bounds = typeof msg === 'string' && origin.exec(msg)
  if (!bounds) throw new Error(code + ' · origine inattendue')
  const previews = notes.map(note => expectedNote(note, bounds[1]))
  if (draft) {
    for (const [i, note] of notes.entries()) {
      const card = draft.pieces[i]
      if (card?.type !== 'reviewNote' || card.path !== 'tarifs printemps.py' || card.oldPath !== 'calculs.py'
        || card.oldPathUnknown || card.detached || card.firstLine !== note.line || card.lastLine !== note.line
        || card.side !== note.side || card.excerpt !== note.excerpt || card.comment !== note.comment
        || Boolean(card.unchanged) !== (note.line === 5) || card.preview !== previews[i]) {
        throw new Error(code + ' · pièce ' + (i + 1) + ' différente ou déplacée')
      }
    }
  } else if (msg !== [renameMessage, ...previews].join('\n\n')) {
    throw new Error(code + ' · message de revue différent ou en double')
  }
  return code + (sent ? ' · un seul envoi de revue' : ' · ancien nom, contexte et nouveau nom vérifiés avant envoi')
}
