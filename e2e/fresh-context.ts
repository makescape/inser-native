// D59. Observer les conversations réelles sans exposer de clé, de session ni de texte dans le rapport.
import { Database } from 'bun:sqlite'
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

function file(path: string) {
  const stat = lstatSync(path)
  if (realpathSync(path) !== path || !stat.isFile() || stat.nlink !== 1) throw new Error('D59 · journal redirigé')
  return path
}

function checkMessages(messages: string[], sent: boolean) {
  const count = sent ? 4 : 2
  if (messages.length !== count || messages.some(m => typeof m !== 'string' || m.includes('/clear'))
    || !messages[0].includes('CERISE') || !messages[1].startsWith('Quel mot')
    || (sent && (!messages[2].includes('MYRTILLE') || !messages[3].startsWith('Quel mot')))) {
    throw new Error('D59 · seuls les messages explicites de la recette doivent parvenir au moteur')
  }
}

function checkKernel(root: string, sent: boolean) {
  const path = file(join(root, 'orcharness/journal.sqlite3'))
  for (const extra of [path + '-wal', path + '-shm']) if (existsSync(extra)) file(extra)
  const db = new Database(path, { readonly: true })
  try {
    type Row = { task: string; turn: number; kind: string; fresh: number; text: string; sid: string; admission: string; recap: string }
    const rows = db.query<Row, []>(`
      SELECT task_id AS task, turn, kind, json_extract(payload,'$.freshContext') IS 1 AS fresh,
        json_extract(payload,'$.consigne') AS text, json_extract(payload,'$.sessionId') AS sid,
        json_extract(payload,'$.admissionId') AS admission, json_extract(payload,'$.recap') AS recap
      FROM events WHERE kind IN ('task.created','turn.started','turn.queued_by_user','turn.finished','task.reopened','engine.claude.init','tool.requested')
      ORDER BY seq`).all()
    const of = (kind: string) => rows.filter(r => r.kind === kind)
    const turns = of('turn.started')
    const engines = of('engine.claude.init')
    const pending = of('turn.queued_by_user').filter(e => e.fresh)
    checkMessages(turns.map(r => r.text), sent)
    if (new Set(rows.map(r => r.task)).size !== 1 || of('task.created').length !== 1 || of('tool.requested').length
      || of('turn.finished').length !== turns.length || engines.length !== turns.length || !engines[0].sid
      || engines[0].sid !== engines[1].sid || turns.some((t, i) => t.turn !== i + 1 || !!t.fresh !== (i === 2))
      || pending.length !== Number(sent)) throw new Error('D59 · enchaînement Kernel inattendu')
    if (sent) {
      const reopened = of('task.reopened')
      if (!turns[2].admission || turns[2].admission !== pending[0].admission
        || !engines[2].sid || engines[2].sid === engines[1].sid || !engines[3].sid || engines[3].sid === engines[1].sid
        || !reopened.length || reopened[0].recap !== '' || reopened.some(e => /CERISE|DEBUT/.test(e.recap ?? ''))) {
        throw new Error('D59 · ancienne conversation, récapitulatif ou admission Kernel non conforme')
      }
    }
  } finally { db.close() }
}

function checkBash(root: string, sent: boolean) {
  const parent = join(root, 'orcharness-bash')
  if (realpathSync(parent) !== parent) throw new Error('D59 · profil Bash redirigé')
  const ids = readdirSync(parent).filter(id => /^[a-f0-9-]{36}$/.test(id))
  if (ids.length !== 1) throw new Error('D59 · une seule session Bash attendue')
  const dir = join(parent, ids[0])
  const session = JSON.parse(readFileSync(file(join(dir, 'session.json')), 'utf8'))
  type Event = { kind: string; turn: number; payload: { freshContext?: boolean; consigne: string; nativeId?: string; conversationHistoryRevision: number } }
  const turns: Event[] = session.turnEvents.filter((e: Event) => e.kind === 'turn.started')
  checkMessages(turns.map(t => t.payload.consigne), sent)
  if (session.turns !== turns.length || turns.some((t, i) => t.turn !== i + 1
    || (t.payload.freshContext === true) !== (i === 2) || t.payload.conversationHistoryRevision !== Number(i >= 2))) {
    throw new Error('D59 · enchaînement Bash inattendu')
  }
  const sessions = turns.map(t => {
    const raw = readFileSync(file(join(dir, t.turn + '.jsonl')), 'utf8')
    const rows = raw.trim().split('\n').map(line => JSON.parse(line))
    const starts = rows.filter(r => r.role === 'start')
    if (starts.length !== 1 || typeof starts[0].session_id !== 'string' || !starts[0].session_id
      || starts[0].new_session !== (t.turn === 1 || t.turn === 3)
      || (t.turn === 3 && starts[0].session_id !== t.payload.nativeId)
      || (t.turn >= 3 && (starts[0].history_policy !== 'explicit-rules-v1'
        || rows.some(r => ['input', 'sent'].includes(r.role) && /CERISE|DEBUT/.test(JSON.stringify(r)))))) {
      throw new Error('D59 · conversation du moteur Bash non conforme')
    }
    return starts[0].session_id
  })
  if (sessions[0] !== sessions[1] || (sent && (sessions[1] === sessions[2] || sessions[2] !== sessions[3]))) {
    throw new Error('D59 · Bash doit changer de conversation une seule fois')
  }
}

/** La fermeture forcée du lanceur peut interrompre les 400 ms de sauvegarde
 * différée. Exiger les deux écritures, pas seulement la présence de la bande. */
async function waitForDraft(root: string) {
  const dir = join(root, 'inser/roaming/agents/compose')
  const intents = join(dir, 'fresh')
  if (realpathSync(intents) !== intents) throw new Error('D59 · choix de contexte redirigé')
  const names = readdirSync(intents).filter(n => /^[0-9a-f]+\.json$/.test(n))
  if (names.length !== 1) throw new Error('D59 · une seule commande locale attendue')
  const draft = join(dir, 'drafts', names[0])
  const deadline = performance.now() + 5000
  do {
    const saved = JSON.parse(readFileSync(file(join(intents, names[0])), 'utf8'))
    if (saved.turn !== 2 || saved.sent !== null) throw new Error('D59 · choix local déjà utilisé ou périmé')
    if (saved.guard?.expectedTurn === 2 && existsSync(draft)) {
      const { text } = JSON.parse(readFileSync(file(draft), 'utf8'))
      if (typeof text === 'string' && text.startsWith('Si je t’ai') && text.includes('MYRTILLE')) return
    }
    await Bun.sleep(50)
  } while (performance.now() < deadline)
  throw new Error('D59 · brouillon et choix de contexte non enregistrés ensemble avant la relance')
}

export async function checkFresh(dataDir: string, host: string, sent: boolean) {
  const root = realpathSync(dataDir)
  if (!/^inser-e2e-D59-[a-zA-Z0-9]{6}$/.test(basename(root)) || !lstatSync(dataDir).isDirectory()
    || basename(root) !== basename(dataDir) || dirname(root) !== realpathSync(tmpdir())
    || (host !== 'kernel' && host !== 'bash')) throw new Error('D59 · hôte et profil temporaire dédiés requis')
  if (!sent) await waitForDraft(root)
  if (host === 'kernel') checkKernel(root, sent)
  else checkBash(root, sent)
  return sent ? `D59 · ${host} · quatre tours, nouvelle conversation au troisième uniquement`
    : `D59 · ${host} · deux tours, aucun départ à l’armement`
}
