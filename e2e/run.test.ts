// Tests du lanceur e2e (sans app) : en-têtes, découpage aux actions d'hôte, filtres, verdicts.
//   bun test e2e/run.test.ts
import { afterEach, describe, expect, spyOn, test } from 'bun:test'
import { Database } from 'bun:sqlite'
import { checkReview, editReview, renameForBash, seedRename, seedReview } from './review'
import { checkFresh } from './fresh-context'
import { checkManaged } from './managed-worktree'
import { createHash } from 'node:crypto'
import { existsSync, linkSync, mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync, realpathSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import {
  appArgs, BINARY, checkProfilePath, checkProjectFile, checkFruit, checkPlanCopy, observesDisruption, discover, envFor, filterScenarios, harnessPids, parseArgs, parseHeader, parseScenario, parseTestProfile, PROFILE_WAIT, ProfileGate,
  runScenario, seedLanguage, setPolicy, seedProject, seedMcpProject, checkMcpStarts, seedSessionRoots, seedSessionRemotes, checkSessionPublication, checkSessionRoots, seedImportCorpus, checkImportCorpus, checkRecentImport, changeHistory, splitSegments, verdict, type Scenario,
} from './run'

test('D62 · la divergence de même taille touche seulement le corpus synthétique attendu', () => {
  const scenario = discover().find(s => s.id === 'D62-conflits-import')!
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D62-'))
  const previous = mkdtempSync(join(tmpdir(), 'inser-e2e-D44-'))
  try {
    expect(envFor(scenario, root).INSER_E2E_FS09).toBe('1')
    expect(envFor({ ...scenario, id: 'D62-autre' }, root).INSER_E2E_FS09).toBeUndefined()
    expect(envFor({ ...scenario, harness: 'simulé' }, root).INSER_E2E_FS09).toBeUndefined()
    const source = readFileSync(scenario.file, 'utf8')
    expect(source).not.toMatch(/pressKey: Enter|inputText:|optional:|simulation/i)
    expect(source.match(/changer-historique divergent/g)).toHaveLength(2)
    expect(source.match(/changer-historique initial/g)).toHaveLength(2)
    expect(source.match(/Historique divergent, archive protégée/g)).toHaveLength(2)
    seedImportCorpus(root)
    seedImportCorpus(previous)
    const before = checkImportCorpus(root)
    const file = join(root, 'fs09', 'codex.jsonl')
    const original = readFileSync(file, 'utf8')
    expect(() => changeHistory(previous, 'divergent')).toThrow('D62')
    expect(() => changeHistory(root, '../')).toThrow('D62')
    expect(changeHistory(root, 'divergent')).toContain('D62')
    expect(readFileSync(file, 'utf8')).toBe(original.replace('Question abricot', 'Question potiron'))
    expect(() => changeHistory(root, 'divergent')).toThrow('modifié')
    expect(() => checkImportCorpus(root)).toThrow('modifié')
    expect(checkImportCorpus(root, true)).not.toBe(before)
    changeHistory(root, 'initial')
    expect(checkImportCorpus(root)).toBe(before)
    linkSync(file, join(root, 'copie'))
    expect(() => changeHistory(root, 'divergent')).toThrow('redirigé')
    expect(readFileSync(file, 'utf8')).toBe(original)
  } finally {
    rmSync(root, { force: true, recursive: true })
    rmSync(previous, { force: true, recursive: true })
  }
})

test('D61 · les quatre contrôles entourent la relance sans produire de troisième message', () => {
  const s = discover().find(s => s.id === 'D61-liberer-et-recreer')!
  expect(s.harness).toBe('réel')
  const source = readFileSync(s.file, 'utf8')
  const parts = splitSegments(source, dirname(s.file))
  const actions = parts.flatMap(p => p.kind === 'host' ? [p.action + ' ' + p.arg]
    : p.expectedHost ? ['verifier-profil ' + p.expectedHost] : [])
  expect(actions).toEqual([
    'verifier-profil kernel', 'verifier-profil bash', 'verifier-copie-geree créée',
    'verifier-copie-geree libérée', 'relancer-app ', 'verifier-profil bash',
    'verifier-copie-geree libérée', 'verifier-copie-geree recréée',
  ])
  expect(source.match(/^- inputText:/gm)).toHaveLength(2)
})

test('D61 · la preuve refuse le mauvais profil, un chemin fourni et la redirection du dossier de sessions', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D61-'))
  try {
    expect(() => checkManaged(root, '../')).toThrow('profil temporaire')
    const sub = mkdtempSync(join(root, 'inser-e2e-D61-'))
    expect(() => checkManaged(sub, 'libérée')).toThrow('profil temporaire')
    symlinkSync(sub, join(root, 'orcharness-bash'))
    expect(() => checkManaged(root, 'libérée')).toThrow('dossier redirigé')
  } finally { rmSync(root, { force: true, recursive: true }) }
})

test('D32 · deux hôtes, preuves avant et après le seul message de revue', () => {
  const scenario = discover().find(s => s.id === 'D32-revue-multi-fichiers')!
  expect(scenario.harness).toBe('réel')
  const parts = splitSegments(readFileSync(scenario.file, 'utf8'), dirname(scenario.file))
  const actions = parts.flatMap(p => p.kind === 'host' ? [p.action + ' ' + p.arg] : [])
  expect(actions.filter(a => a.startsWith('verifier-revue'))).toEqual([
    'verifier-revue-bloquee kernel', 'verifier-revue kernel',
    'verifier-revue-bloquee bash', 'verifier-revue bash',
  ])
  expect(actions.filter(a => a === 'relancer-app ')).toHaveLength(2)
  expect(actions.filter(a => a === 'menu-extrait ')).toHaveLength(2)
  expect(actions.filter(a => a === 'decaler-revue ')).toHaveLength(2)
  expect(actions.filter(a => a.startsWith('verifier-brouillon-revue'))).toEqual([
    'verifier-brouillon-revue kernel', 'verifier-brouillon-revue bash',
  ])
  for (const host of ['kernel', 'bash']) {
    const check = parts.findIndex(p => p.kind === 'host' && p.action === 'verifier-brouillon-revue' && p.arg === host)
    const send = parts.findIndex(p => p.kind === 'flow' && p.expectedHost === host && p.yaml.includes('revue-rattachement'))
    expect(check).toBeGreaterThan(-1)
    expect(send).toBeGreaterThan(check)
  }
  for (const part of parts) {
    if (part.kind === 'flow' && part.yaml.includes('revue-')) expect(part.expectedHost).toBeDefined()
  }
})

test('D32 · contrôler le fichier exact, refuser une redirection et les écritures hors scénario', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D32-'))
  try {
    const dir = join(root, 'projet', 'app')
    mkdirSync(dir, { recursive: true })
    seedReview(root)
    const file = join(dir, 'fruits.txt')
    editReview(root, 'début')
    const row = () => readFileSync(file, 'utf8').split('\n').indexOf('Amande') + 1
    expect(row()).toBe(8)
    expect(() => editReview(root, 'début')).toThrow('témoin')
    expect(() => editReview(root, '../fruits.txt')).toThrow('étape')
    editReview(root, 'décaler')
    expect(row()).toBe(12)
    editReview(root, 'remettre')
    expect(row()).toBe(8)
    linkSync(file, join(dir, 'lien'))
    expect(() => editReview(root, 'décaler')).toThrow('témoin')
    expect(row()).toBe(8)
    expect(() => editReview(dir, 'remettre')).toThrow('profil')
    expect(() => checkReview(root, 'externe', true)).toThrow('hôte')
  } finally { rmSync(root, { recursive: true, force: true }) }
})

test('D48 · le contenu du fichier compte et la recette refuse les liens et autres chemins', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D48-'))
  try {
    const app = join(root, 'projet', 'app')
    mkdirSync(app, { recursive: true })
    const file = join(app, 'fruit-kernel.txt')
    writeFileSync(file, 'MANGUE\n')
    expect(checkFruit(root, 'kernel')).toContain('7 octets')
    expect(() => checkFruit(root, 'autre')).toThrow()
    writeFileSync(file, 'CERISE\n')
    expect(() => checkFruit(root, 'kernel')).toThrow()
    writeFileSync(file, 'MANGUE\n')
    symlinkSync(file, join(app, 'fruit-bash.txt'))
    expect(() => checkFruit(root, 'bash')).toThrow()
    linkSync(file, join(app, 'autre.txt'))
    expect(() => checkFruit(root, 'kernel')).toThrow()
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('D48 · deux vrais hôtes, un rétablissement après relance et un contrôle du contexte par hôte', () => {
  const s = discover().find(s => s.id.startsWith('D48-'))!
  expect(s.harness).toBe('réel')
  const parts = splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file))
  const replay = parts.flatMap(part => part.kind === 'flow' && part.yaml.includes('retablir-et-oublier.yaml')
    ? [part.expectedHost] : [])
  expect(replay).toEqual(['kernel', 'bash'])
  expect(parts.filter(part => part.kind === 'host' && part.action === 'relancer-app')).toHaveLength(2)
  const keep = parts.flatMap(part => part.kind === 'host' && part.action === 'verifier-fruit' ? [part.arg] : [])
  expect(keep).toEqual(['kernel', 'kernel', 'bash', 'bash', 'kernel'])
})

test('D49 · la révision survit à la veille et seule la nouvelle version passe en Auto', () => {
  const s = discover().find(s => s.id.startsWith('D49-'))!
  expect(s.harness).toBe('réel')
  const body = readFileSync(s.file, 'utf8')
  const [before, after] = body.split('# @hôte: relancer-app')
  for (const stage of [before, after]) {
    expect(stage).toContain('# @hôte: verifier-profil kernel')
    expect(stage).toContain('assertVisible: "Garde les deux étapes"')
    expect(stage).toContain('tapOn: { role: button, text: "Fermer la session" }')
  }
  expect(body.match(/pressKey: Enter/g)).toHaveLength(1)
  expect(before).toMatch(/verifier-profil bash[\s\S]+assertNotVisible: "Garde les deux étapes"[\s\S]+verifier-profil kernel/)
  expect(after.match(/tapOn: .*Continuer à planifier/g)).toHaveLength(1)
  expect(after.match(/tapOn: .*\^Approuver et passer en Auto\$/g)).toHaveLength(1)
  expect(after).toMatch(/Framboise V2[\s\S]+assertNotVisible: "Ta note n’est pas envoyée avec un accord\."[\s\S]+PLAN_OK/)
  expect(after).toContain("Message de l'utilisateur : Plan approuvé")
})

test('D50 · la réponse interrompue est retrouvée puis confirmée une seule fois', () => {
  const s = discover().find(s => s.id.startsWith('D50-'))!
  expect(s.harness).toBe('réel')
  const body = readFileSync(s.file, 'utf8')
  const [before, after] = body.split('# @hôte: relancer-app')
  for (const stage of [before, after]) {
    expect(stage).toContain('# @hôte: verifier-profil kernel')
    expect(stage).toContain('assertVisible: "JADE"')
  }
  expect(before).toContain('inputText: "JADE"')
  expect(after).not.toContain('inputText:')
  expect(body.match(/tapOn: .*\^Répondre\$/g)).toHaveLength(1)
  expect(after).toMatch(/assertNotVisible: .*JADE[\s\S]+tapOn: .*Répondre[\s\S]+visible: .*JADE/)
  expect(after).toContain('Réponse · JADE')
})

test('D51 · Bash garde les pièces de la session et respecte le retrait explicite', () => {
  const s = discover().find(s => s.id.startsWith('D51-'))!
  const body = readFileSync(s.file, 'utf8')
  expect(s.harness).toBe('réel')
  const parts = splitSegments(body, dirname(s.file))
  const sent = parts.flatMap(part => part.kind === 'flow' && part.yaml.includes('pressKey: Enter') ? [part.expectedHost] : [])
  expect(sent).toEqual(['bash'])
  expect(body.match(/@hôte: presse-papiers-fichier/g)).toHaveLength(3)
  const [before, after] = body.split('# @hôte: relancer-app')
  expect(before).toContain('tapOn: { role: button, text: "Retirer note-annexe.txt" }')
  expect(after).toContain('# @hôte: verifier-profil bash')
  expect(after).toContain('assertNotVisible: { role: button, text: "Retirer note-annexe.txt" }')
  const [resumed, restored] = after.split('^Rétablir le message 1$')
  expect(resumed).toContain('assertVisible: { role: button, text: "Retirer note-e2e.txt" }')
  expect(restored).toContain('assertNotVisible: { role: button, text: "Retirer note-e2e.txt" }')
  expect(restored).toContain('assertVisible: { role: button, text: "Retirer note-brouillon.txt" }')
})

test('D52 · attendre la commande Bash puis son interruption avant le tour de contrôle', () => {
  const s = discover().find(s => s.id.startsWith('D52-'))!
  const body = readFileSync(s.file, 'utf8')
  expect(s.harness).toBe('réel')
  const parts = splitSegments(body, dirname(s.file))
  const sent = parts.flatMap(part => part.kind === 'flow' && part.yaml.includes('pressKey: Enter') ? [part.expectedHost] : [])
  expect(sent).toEqual(['bash'])
  expect(body.match(/pressKey: Enter/g)).toHaveLength(2)
  const [running, stopped] = body.split('pressKey: Escape')
  expect(running).toContain('Bash en cours')
  expect(stopped).toMatch(/visible: "Tour interrompu", timeout: 3000,[\s\S]+pressKey: Enter[\s\S]+GNOP/)
})

test('D53 · le presse-papiers est préservé et le plan déplié, puis replié, avant la copie', () => {
  const s = discover().find(s => s.id.startsWith('D53-'))!
  expect(s.harness).toBe('réel')
  const body = readFileSync(s.file, 'utf8')
  const parts = splitSegments(body, dirname(s.file))
  expect(parts.filter(p => p.kind === 'flow').map(p => p.expectedHost)).toEqual(['kernel'])
  expect(parts.filter(p => p.kind === 'host').map(p => p.action)).toEqual(['presse-papiers', 'pause', 'verifier-plan-copie'])
  expect(body.match(/pressKey: Enter/g)).toHaveLength(1)
  expect(body).toMatch(/tapOn: .*Déplier le plan[\s\S]+tapOn: .*Replier le plan[\s\S]+tapOn: .*Copier le plan[\s\S]+pressKey: cmd\+v/)
  expect(body).not.toMatch(/tapOn: .*Approuver|tapOn: .*Continuer à planifier/)
})

test('D53 · contrôler toute la proposition et refuser le mauvais fil, une note ajoutée ou un second tour', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D53-'))
  try {
    const drafts = join(root, 'inser/roaming/agents/compose/drafts')
    mkdirSync(drafts, { recursive: true })
    mkdirSync(join(root, 'orcharness'))
    const text = '# Verger\n' + Array.from({ length: 21 }, (_, i) => '- Arbre ' + (i + 1)).join('\n') + '\n- MAHONIA'
    const journal = join(root, 'orcharness/journal.sqlite3')
    const db = new Database(journal, { create: true })
    try {
      db.run('CREATE TABLE events (task_id TEXT, kind TEXT, payload TEXT)')
      db.run("INSERT INTO events VALUES ('a','turn.started','{}'), ('a','plan.proposed',?)", [JSON.stringify({ text })])
      const file = join(drafts, '61.json')
      const other = join(drafts, '62.json')
      writeFileSync(other, JSON.stringify({ text: text + '\n' }))
      expect(() => checkPlanCopy(root)).toThrow()
      symlinkSync(other, file)
      expect(() => checkPlanCopy(root)).toThrow('redirigé')
      rmSync(file)
      for (const invalid of [text.slice(0, 60), text + '\nMa note\n', text.slice(8) + '\n']) {
        writeFileSync(file, JSON.stringify({ text: invalid }))
        expect(() => checkPlanCopy(root)).toThrow('diffère')
      }
      writeFileSync(file, JSON.stringify({ text: text + '\n' }))
      expect(checkPlanCopy(root)).toContain('plan complet')
      db.run("INSERT INTO events VALUES ('a','turn.started','{}')")
      expect(() => checkPlanCopy(root)).toThrow('un seul départ')
    } finally {
      db.close()
    }
  } finally {
    rmSync(root, { recursive: true })
  }
})

test('D54 · aucune approbation au passage de la fenêtre principale à la détachée et retour', () => {
  const s = discover().find(s => s.id.startsWith('D54-'))!
  expect(s.harness).toBe('réel')
  const body = readFileSync(s.file, 'utf8')
  const parts = splitSegments(body, dirname(s.file))
  const windows = parts.filter(p => p.kind === 'host').map(p => [p.action, p.arg])
  expect(windows).toEqual([['fenêtre', '1'], ['fenêtre', '0']])
  expect(parts.filter(p => p.kind === 'flow').map(p => p.expectedHost)).toEqual(['kernel', 'kernel', 'kernel'])
  expect(body.match(/tapOn: .*Continuer à planifier/g)).toHaveLength(1)
  expect(body.match(/tapOn: .*Approuver et passer en Auto…/g)).toHaveLength(2)
  expect(body).not.toMatch(/tapOn: .*Approuver et passer en Auto(?!…)/)
  const [main, detached, back] = body.split('# @hôte: fenêtre ')
  expect(main).toContain('cmd+shift+n')
  expect(detached).toMatch(/Garde les deux étapes[\s\S]+tapOn: .*Continuer à planifier[\s\S]+Framboise V2/)
  expect(back).toMatch(/Framboise V2[\s\S]+assertNotVisible: "Passer en Auto[\s\S]+tapOn: .*Annuler/)
})

test('D55 · observer sans envoyer pendant la coupure et valider à nouveau chaque hôte', () => {
  const s = discover().find(s => s.id.startsWith('D55-'))!
  expect(s.harness).toBe('réel')
  const parts = splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file))
  const flows = parts.filter(part => part.kind === 'flow')
  expect(flows.map(part => part.expectedHost)).toEqual(['kernel', undefined, 'kernel', 'kernel', 'bash', undefined, 'bash'])
  for (const index of [1, 5]) {
    expect(observesDisruption(flows[index].yaml)).toBe(true)
    expect(flows[index].yaml).toContain('Hors connexion · dernière lecture réussie')
    expect(flows[index + 1].yaml).toContain('assertNotVisible: "Hors connexion"')
  }
  const files = parts.flatMap(part => part.kind === 'host' && part.action === 'verifier-fruit' ? [part.arg] : [])
  expect(files).toEqual(['kernel', 'kernel', 'bash', 'bash'])
  expect(parts.filter(part => part.kind === 'host' && part.action === 'arreter-harness')).toHaveLength(2)
})

test('D56 · interrompre dès le départ sur chaque hôte vérifié et attendre la fin effective', () => {
  const s = discover().find(s => s.id.startsWith('D56-'))!
  expect(s.harness).toBe('réel')
  const flows = splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file)).filter(part => part.kind === 'flow')
  expect(flows.map(part => part.expectedHost)).toEqual(['kernel', 'bash'])
  for (const [i, flow] of flows.entries()) {
    const [before, after] = flow.yaml.split('pressKey: Escape')
    expect(before).toMatch(/pressKey: Enter\s+- extendedWaitUntil: \{ visible: \{ role: button, text: "Arrêter le tour" \}/)
    expect(before).not.toContain('En cours ·')
    expect(after).toContain(`visible: "Tour ${i ? 'interrompu' : 'arrêté'}", timeout: 2000`)
    expect(after).toContain('assertNotVisible: { role: button, text: "Arrêt en cours…" }')
    expect(after).toContain("Message de l'agent : GNOP")
  }
})

test('D59 · deux relances et deux vérifications par hôte, aucun envoi de la commande', async () => {
  const run = discover().find(s => s.id === 'D59-repartir-sans-historique')!
  expect(run.harness).toBe('réel')
  const parts = splitSegments(readFileSync(run.file, 'utf8'), dirname(run.file))
  const actions = parts.flatMap(p => p.kind === 'host' ? [p.action + ' ' + p.arg] : [])
  expect(actions.filter(a => !a.startsWith('verifier-profil'))).toEqual(['kernel', 'bash'].flatMap(h => [
    'verifier-contexte-arme ' + h, 'relancer-app ', 'relancer-app ', 'verifier-nouvelle-conversation ' + h,
  ]))
  const flows = parts.filter(p => p.kind === 'flow' && p.yaml.includes('reprise-apres-coupure'))
  expect(flows.map(p => p.expectedHost)).toEqual(['kernel', 'bash'])
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D59-'))
  try {
    await expect(checkFresh(root, 'autre', false)).rejects.toThrow('profil temporaire')
    await expect(checkFresh(tmpdir(), 'kernel', true)).rejects.toThrow('profil temporaire')
    symlinkSync(tmpdir(), join(root, 'orcharness-bash'))
    await expect(checkFresh(root, 'bash', true)).rejects.toThrow('redirigé')
  } finally { rmSync(root, { recursive: true }) }
})

test('D57 et D58 · trois remarques ordonnées au clavier, reprise avant le seul envoi', () => {
  for (const [prefix, host] of [['D57', 'kernel'], ['D58', 'bash']]) {
    const s = discover().find(s => s.id.startsWith(prefix + '-'))!
    expect(s.harness).toBe('réel')
    const parts = splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file))
    const actions = parts.flatMap(part => part.kind === 'host' ? [part.action + ' ' + part.arg] : [])
    expect(actions.filter(a => a.includes('renommage') || a.startsWith('relancer-app'))).toEqual([
      'relancer-app ', 'verifier-brouillon-renommage ' + host, 'verifier-renommage ' + host,
    ])
    const check = parts.findIndex(p => p.kind === 'host' && p.action === 'verifier-brouillon-renommage')
    const send = parts.findIndex(p => p.kind === 'flow' && p.expectedHost === host && p.yaml.includes('renommage-envoi'))
    expect(check).toBeGreaterThan(-1)
    expect(send).toBeGreaterThan(check)
    expect(parts.slice(send + 1).some(p => p.kind === 'host' && p.action === 'verifier-renommage')).toBe(true)
  }
})

test('D57 et D58 · les fichiers du renommage appartiennent au seul profil attendu', () => {
  for (const code of ['D57', 'D58'] as const) {
    const root = mkdtempSync(join(tmpdir(), 'inser-e2e-' + code + '-'))
    try {
      const dir = join(root, 'projet', 'app')
      mkdirSync(dir, { recursive: true })
      const before = join(dir, 'calculs.py')
      const after = join(dir, 'tarifs printemps.py')
      expect(() => seedRename(root, code === 'D57' ? 'D58' : 'D57')).toThrow('profil')
      seedRename(root, code)
      expect(readFileSync(before, 'utf8').split('\n')[2]).toBe('def calcul_1(valeurs):')
      expect(() => seedRename(root, code)).toThrow()
      if (code === 'D58') {
        linkSync(before, after)
        expect(() => renameForBash(root)).toThrow()
        expect(readFileSync(before, 'utf8')).toBe(readFileSync(after, 'utf8'))
      } else {
        expect(() => renameForBash(root)).toThrow('profil')
      }
    } finally { rmSync(root, { recursive: true, force: true }) }
  }
})

test('D44 · deux fournisseurs, même identifiant et deux empreintes vérifiées octet par octet', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D44-'))
  try {
    seedImportCorpus(root)
    const proof = checkImportCorpus(root)
    expect(() => seedImportCorpus(root)).toThrow()
    const files = ['codex.jsonl', 'claude.jsonl'].map(name => readFileSync(join(root, 'fs09', name), 'utf8'))
    for (const file of files) expect(proof).toContain(createHash('sha256').update(file).digest('hex'))
    const [codex, claude] = files.map(file => file.trim().split('\n').map(line => JSON.parse(line)))
    expect(codex[0].payload.session_id).toBe(claude[0].sessionId)
    expect(codex[1].type).toBe('event_msg')
    expect(codex[2].type).toBe('response_item')
    expect(codex[2].payload.content[0].text.indexOf('FIN ABRICOT')).toBeGreaterThan(600)
    expect(codex[3].type).toBe('turn_context')
    expect(codex[4]).toEqual(codex[1])
    expect(codex[5].payload.content[0].text).toBe(codex[4].payload.message)
    expect(claude.some(line => line.isCompactSummary)).toBe(true)
    expect(claude.some(line => line.attachment?.isMeta)).toBe(true)
    const path = join(root, 'fs09/codex.jsonl')
    writeFileSync(path, files[0].replace('FIN ABRICOT', 'FIN ORANGES'))
    expect(() => checkImportCorpus(root)).toThrow(/codex/)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('D44 · refuse profils imbriqués ou étrangers, fichiers en supplément et liens même internes', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D44-'))
  const other = mkdtempSync(join(tmpdir(), 'inser-e2e-D34-'))
  try {
    const nested = mkdtempSync(join(root, 'inser-e2e-D44-'))
    expect(() => seedImportCorpus(nested)).toThrow(/profil/)
    expect(() => seedImportCorpus(other)).toThrow(/profil/)
    seedImportCorpus(root)
    const codex = join(root, 'fs09/codex.jsonl')
    const extra = join(root, 'fs09/autre')
    writeFileSync(extra, 'interdit')
    expect(() => checkImportCorpus(root)).toThrow(/corpus/)
    rmSync(extra)
    linkSync(codex, join(root, 'copie'))
    expect(() => checkImportCorpus(root)).toThrow(/codex/)
    rmSync(codex)
    symlinkSync(join(root, 'copie'), codex)
    expect(() => checkImportCorpus(root)).toThrow(/codex/)
    rmSync(join(root, 'fs09'), { recursive: true })
    symlinkSync(other, join(root, 'fs09'))
    expect(() => checkImportCorpus(root)).toThrow(/corpus/)
  } finally {
    rmSync(root, { recursive: true, force: true })
    rmSync(other, { recursive: true, force: true })
  }
})

test('D60 · quatre échanges et des identités étrangères sans envoi ni ouverture de chemin fourni', () => {
  const s = discover().find(s => s.id === 'D60-derniers-echanges')!
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D60-'))
  try {
    expect(envFor(s, root).INSER_E2E_FS09).toBe('1')
    expect(envFor({ ...s, id: 'D60-autre' }, root).INSER_E2E_FS09).toBeUndefined()
    expect(envFor({ ...s, harness: 'simulé' }, root).INSER_E2E_FS09).toBeUndefined()
    seedImportCorpus(root)
    expect(checkImportCorpus(root)).toContain('D60')
    for (const file of ['codex.jsonl', 'claude.jsonl']) {
      const content = readFileSync(join(root, 'fs09', file), 'utf8')
      expect(content).toContain('NE PAS IMPORTER')
      expect(content).toContain('Réponse quatre')
      expect(Buffer.byteLength(content)).toBeLessThanOrEqual(8192)
    }
    const body = readFileSync(s.file, 'utf8')
    expect(body).not.toMatch(/pressKey: Enter|inputText:|optional:|simulation/i)
    expect(body.match(/Messages 3–8 sur 8/g)).toHaveLength(2)
    const segments = splitSegments(body, dirname(s.file))
    expect(segments.filter(seg => seg.kind !== 'flow' && seg.action === 'relancer-app')).toHaveLength(4)
    expect(segments.flatMap(seg => seg.kind !== 'flow' && seg.action === 'verifier-extrait-recent' ? [seg.arg] : []))
      .toEqual(['kernel', 'kernel', 'bash', 'bash'])
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('D60 · la preuve refuse le mauvais profil, les liens, les sessions lancées et un brouillon ambigu', async () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D60-'))
  const alternate = mkdtempSync(join(tmpdir(), 'inser-e2e-D44-'))
  const dir = join(root, 'inser/roaming/agents/compose/drafts')
  const key = (name: string) => join(dir, Buffer.from(name).toString('hex') + '.json')
  const contents = (provider: string) => JSON.stringify({
    text: 'Extraits d’une conversation ' + provider + ' importée'
      + ['deux', 'trois', 'quatre'].map(n => '\n\nToi :\n> Question ' + n + '\n\nAgent :\n> Réponse ' + n).join(''),
  })
  try {
    await expect(checkRecentImport(root, 'ailleurs')).rejects.toThrow('profil et hôte')
    await expect(checkRecentImport(alternate, 'kernel')).rejects.toThrow('profil et hôte')
    mkdirSync(dir, { recursive: true })
    mkdirSync(join(root, 'orcharness-bash'))
    mkdirSync(join(root, 'orcharness'))
    const db = new Database(join(root, 'orcharness/journal.sqlite3'))
    db.exec('CREATE TABLE events (kind TEXT NOT NULL)')
    db.close()
    writeFileSync(key('new'), contents('Codex'))
    writeFileSync(key('new-pane-2'), contents('Claude'))
    await expect(checkRecentImport(root, 'kernel')).resolves.toContain('aucun départ')
    await expect(checkRecentImport(root, 'bash')).resolves.toContain('aucun départ')
    mkdirSync(join(root, 'orcharness-bash', '0198c0de-0000-7000-8000-00000000000a'))
    await expect(checkRecentImport(root, 'bash')).rejects.toThrow('session inattendue')
    const after = new Database(join(root, 'orcharness/journal.sqlite3'))
    after.exec("INSERT INTO events VALUES ('task.created')")
    after.close()
    await expect(checkRecentImport(root, 'kernel')).rejects.toThrow('ouverture de session Kernel')
    symlinkSync(key('new'), key('new-pane-3'))
    await expect(checkRecentImport(root, 'kernel')).rejects.toThrow('redirigé')
    rmSync(key('new-pane-3'))
    linkSync(key('new'), key('new-pane-3'))
    await expect(checkRecentImport(root, 'kernel')).rejects.toThrow('redirigé')
    rmSync(key('new-pane-3'))
    writeFileSync(key('new-pane-3'), contents('Claude'))
    await expect(checkRecentImport(root, 'bash')).rejects.toThrow('aucun brouillon unique')
  } finally {
    rmSync(root, { recursive: true })
    rmSync(alternate, { recursive: true })
  }
}, 12000)

test('D44 · le corpus exige la cible réelle exacte sans activer la recette simulée', () => {
  const s = discover().find(s => s.id.startsWith('D44-'))!
  const env = envFor(s, tmpdir())
  expect(env.INSER_E2E_FS09).toBe('1')
  expect(env.INSER_HARNESS).toBe('')
  expect(env.INSER_IMPORT_RECIPE).toBeUndefined()
  expect(envFor({ ...s, harness: 'simulé' }, tmpdir()).INSER_E2E_FS09).toBeUndefined()
  expect(envFor({ ...s, id: 'D34-racines-session' }, tmpdir()).INSER_E2E_FS09).toBeUndefined()
  expect(envFor({ ...s, header: {} }, tmpdir()).INSER_E2E_FS09).toBeUndefined()
})

test('D45 · le guidage et la file passent par un profil vérifié de chaque famille', () => {
  const s = discover().find(s => s.id.startsWith('D45-'))!
  expect(s.harness).toBe('réel')
  expect(s.header.projet).toBe('git')
  const chunks = splitSegments(readFileSync(s.file, 'utf8'), dirname(s.file))
  const calls = chunks.flatMap(part =>
    part.kind === 'flow' && part.yaml.includes('guider-avec-file.yaml') ? [part.expectedHost] : [])
  expect(calls).toEqual(['kernel', 'bash'])
})

test('D46 · un seul brouillon et aucun tour en cas de refus, même après relance de Bash', () => {
  const s = discover().find(s => s.id.startsWith('D46-'))!
  const body = readFileSync(s.file, 'utf8')
  expect(s.harness).toBe('réel')
  expect(body.match(/inputText:/g)).toHaveLength(1)
  expect(body).toContain('inputText: "/goal ')
  const segments = splitSegments(body, dirname(s.file))
  expect(segments.map(seg => seg.kind === 'flow' ? seg.expectedHost : seg.action)).toEqual([
    'kernel', 'bash', 'relancer-app', 'bash',
  ])
  for (const seg of segments) {
    if (seg.kind !== 'flow') continue
    expect(seg.yaml).toContain('pressKey: Enter')
    expect(seg.yaml).toContain(seg.expectedHost === 'kernel' ? 'runtime.goal' : 'indisponibles avec Bash')
    expect(seg.yaml).toContain('assertNotVisible: { role: button, text: "Arrêter le tour" }')
  }
})

test('D47 · un seul envoi, deux pièces à la reprise puis seulement celle du brouillon', () => {
  const s = discover().find(s => s.id.startsWith('D47-'))!
  const body = readFileSync(s.file, 'utf8')
  expect(s.harness).toBe('réel')
  const parts = splitSegments(body, dirname(s.file))
  const sent = parts.flatMap(part => part.kind === 'flow' && part.yaml.includes('pressKey: Enter') ? [part.expectedHost] : [])
  expect(sent).toEqual(['kernel'])
  expect(body.match(/pressKey: Enter/g)).toHaveLength(1)
  expect(body.match(/@hôte: presse-papiers-fichier/g)).toHaveLength(3)
  expect(body.match(/Haiku 5\.5 · effort Moyen/g)).toHaveLength(3)
  const [before, after] = body.split('# @hôte: relancer-app')
  expect(before).toContain('tapOn: { role: button, text: "Retirer note-annexe.txt" }')
  expect(after).toContain('assertNotVisible: { role: button, text: "Retirer note-annexe.txt" }')
  for (const stage of [before, after]) {
    expect(stage).toContain('# @hôte: verifier-profil kernel')
    for (const name of ['note-brouillon', 'note-e2e']) {
      expect(stage).toContain(`assertVisible: { role: button, text: "Retirer ${name}.txt" }`)
    }
  }
  const restored = after.split('^Rétablir le message 1$')[1]
  expect(restored).toContain('assertNotVisible: { role: button, text: "Retirer note-e2e.txt" }')
  expect(restored).toContain('assertVisible: { role: button, text: "Retirer note-brouillon.txt" }')
})

test('D43 · le projet et le moteur sont explicites avant les quatre envois', () => {
  const s = discover().find(s => s.id.startsWith('D43-'))!
  const body = readFileSync(s.file, 'utf8')
  expect(s.harness).toBe('réel')
  expect(body.match(/runFlow: \.\.\/commun\/choisir-haiku.yaml/g)).toHaveLength(4)
  const choice = readFileSync(join(dirname(s.file), '../commun/choisir-haiku.yaml'), 'utf8')
  expect(choice).toContain('runFlow: choisir-claude-code.yaml')
  expect(choice).toContain('assertVisible: { role: button, text: "Claude Code · Haiku 5.5" }')
  expect(body.match(/verifier-fichier !app\/preuve.txt/g)).toHaveLength(3)
  const attempts = body.split('tapOn: { role: switch, text: "Travailleurs" }')
  expect(attempts).toHaveLength(3)
  expect(attempts[0]).toContain("L'envoi crée le worktree noyau depuis app")
  expect(attempts[1]).toContain('assertVisible: "Ce dépôt a déjà servi sur place"')
  expect(attempts[1]).toContain('verifier-fichier !app.worktrees/noyau')
  expect(attempts[1]).toContain('verifier-fichier !app/preuve.txt')
  expect(attempts[2].split('verifier-fichier app.worktrees/noyau/preuve.txt')[0]).not.toContain('inputText:')
  expect(body.indexOf('assertNotVisible: { role: button, text: "app · noyau" }')).toBeGreaterThan(body.indexOf('verifier-profil bash'))
  expect(body.indexOf('coquille-place.txt')).toBeGreaterThan(body.indexOf('assertNotVisible: { role: button, text: "app · noyau" }'))
})

test('D44 · import, réimport et brouillon sans envoi sous Kernel puis Bash', () => {
  const s = discover().find(s => s.id.startsWith('D44-'))!
  expect(s.harness).toBe('réel')
  expect(s.header.projet).toBe('historique')
  const body = readFileSync(s.file, 'utf8')
  expect(body).not.toMatch(/pressKey: Enter|inputText:|optional:|simulation/i)
  expect(body.match(/0 fils importés · 2 déjà connus/g)).toHaveLength(2)
  expect(body.match(/Copier dans un nouveau brouillon \(1\)/g)?.length).toBeGreaterThanOrEqual(2)
  const segments = splitSegments(body, dirname(s.file))
  expect(segments.map(seg => seg.kind === 'flow' ? seg.expectedHost : seg.action)).toEqual([
    'kernel', 'choisir-historiques-test', 'kernel', 'verifier-historiques',
    'relancer-app', 'kernel', 'choisir-historiques-test', 'kernel', 'verifier-historiques',
    'kernel', 'bash', 'choisir-historiques-test', 'bash', 'verifier-historiques',
    'relancer-app', 'bash', 'choisir-historiques-test', 'bash', 'verifier-historiques',
  ])
})

test('D34 · deux dépôts isolés, refus des écritures croisées et des dossiers redirigés', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D34-'))
  try {
    const [api, client] = seedSessionRoots(root)
    expect(JSON.parse(readFileSync(join(root, 'inser/roaming/agents/inser.agents.projects.json'), 'utf8'))).toEqual([api])
    expect(checkSessionRoots(root)).toContain('intacts')
    expect(() => seedSessionRoots(root)).toThrow()
    const file = join(client, 'src/index.rs')
    expect(checkSessionRoots(root, 'api=1 client=*')).toContain('versions')
    expect(() => checkSessionRoots(root, 'client=2')).toThrow(/client/)
    writeFileSync(file, readFileSync(file, 'utf8').replace('{ 1 }', '{ 2 }'))
    expect(checkSessionRoots(root, 'client=2')).toContain('client=2')
    expect(() => checkSessionRoots(root)).toThrow(/client/)
    expect(() => checkSessionRoots(root, 'docs=2')).toThrow(/illisible/)
    writeFileSync(file, readFileSync(join(api, 'src/index.rs')))
    expect(() => checkSessionRoots(root)).toThrow(/client/)
    rmSync(file)
    symlinkSync(join(api, 'src/index.rs'), file)
    expect(() => checkSessionRoots(root)).toThrow(/client/)
    writeFileSync(join(api, 'autre'), 'inattendu')
    expect(() => checkSessionRoots(root)).toThrow(/api/)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('D34 · refuse les liens vers un autre profil avant toute création de configuration', () => {
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D34-'))
  try {
    mkdirSync(join(root, 'autre'))
    symlinkSync(join(root, 'autre'), join(root, 'inser'))
    expect(() => seedSessionRoots(root)).toThrow(/redirigé/)
    expect(existsSync(join(root, 'autre/roaming'))).toBe(false)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('D34 · les deux profils encadrent chaque ajout sans envoi', () => {
  const s = discover().find(s => s.id.startsWith('D34-'))!
  expect(s.harness).toBe('réel')
  expect(s.header.projet).toBe('racines')
  const body = readFileSync(s.file, 'utf8')
  expect(body).not.toMatch(/pressKey: Enter|inputText:/)
  expect(body.match(/Ouvrir un brouillon par dépôt/g)).toHaveLength(2)
  expect(body.match(/role: button, text: "client"/g)).toHaveLength(3)
  // Les deux hôtes demandent l’accord sur la liste, puis le perdent avec le dossier retiré.
  expect(body.match(/tapOn: \{ role: button, text: "Autoriser l’accès direct" \}/g)).toHaveLength(2)
  expect(body.match(/tapOn: \{ role: button, text: "Retirer" \}/g)).toHaveLength(2)
  const segments = splitSegments(body, dirname(s.file))
  expect(segments.map(seg => seg.kind === 'flow' ? seg.expectedHost : seg.action)).toEqual([
    'kernel', 'ajouter-dossier-test', 'kernel', 'verifier-racines',
    'kernel', 'ajouter-dossier-test', 'kernel', 'verifier-racines',
    'kernel', 'bash', 'ajouter-dossier-test', 'bash', 'verifier-racines',
    'bash', 'ajouter-dossier-test', 'bash', 'verifier-racines',
    'relancer-app', 'bash', 'verifier-racines',
  ])
})

test('D66 · seul client part, vers un dépôt du profil temporaire', () => {
  const s = discover().find(s => s.id.startsWith('D66-'))!
  expect([s.harness, s.header.projet]).toEqual(['réel', 'racines'])
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D66-'))
  try {
    const [api, client] = seedSessionRoots(root)
    seedSessionRemotes(root)
    const git = (...args: string[]) => {
      const run = Bun.spawnSync(['git', '-C', ...args], { env: { PATH: process.env.PATH, GIT_CONFIG_GLOBAL: '/dev/null' } })
      if (run.exitCode !== 0) throw new Error(run.stderr.toString())
      return run.stdout.toString().trim()
    }
    expect(git(client, 'remote', 'get-url', '--push', 'origin')).toBe(join(realpathSync(root), 'distants/client.git'))
    expect(checkSessionPublication(root, '0')).toContain('api intact')
    expect(() => checkSessionPublication(root, '1')).toThrow('branches inattendues')
    writeFileSync(join(client, 'src/index.rs'), '// client\npub fn version() -> u32 { 2 }\n')
    git(client, 'switch', '-qc', 'inser/recette')
    git(client, 'commit', '-qam', 'Client')
    git(client, 'push', '-qu', 'origin', 'inser/recette')
    expect(checkSessionPublication(root, '1')).toContain('1 commit(s)')
    writeFileSync(join(client, 'src/index.rs'), '// client\npub fn version() -> u32 { 3 }\n')
    expect(checkSessionPublication(root, '1')).toContain('1 commit(s)')
    writeFileSync(join(client, 'intrus.txt'), 'x\n')
    expect(() => checkSessionPublication(root, '1')).toThrow('état attendu')
    rmSync(join(client, 'intrus.txt'))
    expect(() => checkSessionPublication(root, '0')).toThrow('branches inattendues')
    writeFileSync(join(api, 'src/index.rs'), 'autre\n')
    expect(() => checkSessionPublication(root, '1')).toThrow('api a bougé')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

/** Réponse `ready` d'un daemon qui a créé son dossier, comme le ferait l'app de test. */
function ready(env: Record<string, string> | undefined, family: 'kernel' | 'bash' | 'legacy' = 'kernel', extra: Record<string, unknown> = {}) {
  const key = { kernel: 'ORCHARNESS_KERNEL_DATA', bash: 'ORCHARNESS_BASH_DATA', legacy: 'TERMORCHARNESS_DATA' }[family]
  const dir = env?.[key]
  if (!dir) throw new Error('profil de test manquant')
  mkdirSync(dir, { recursive: true })
  const rpcProtocol = { kernel: 4, bash: 4, legacy: 2 }[family]
  return { text: JSON.stringify({ state: 'ready', family, dataDir: dir, rpcProtocol, epoch: 1, fallback: false, ...extra }), isError: false }
}

const FLOW = `# Scénario      : X01 · Essai
# Objectif      : une ligne
#                 et sa suite
# Harness       : réel
# Statut        : échec attendu — plainte n° 9
# Délai max     : 42
name: X01
tags: [essai]
---
- runFlow: ../commun/attendre-pret.yaml
- tapOn: "A"
# @hôte: tuer-harness
# un commentaire ordinaire
- tapOn: "B"
# @hôte: pause 1500
# @hôte: presse-papiers un\\ndeux
`

function tempScenario(level: string, name: string, text: string) {
  const root = mkdtempSync(join(tmpdir(), 'e2e-test-'))
  mkdirSync(join(root, level))
  const file = join(root, level, name)
  writeFileSync(file, text)
  return { root, file }
}

describe('parseHeader', () => {
  test('lit les clés et rattache les lignes de suite', () => {
    const h = parseHeader(FLOW)
    expect(h['objectif']).toBe('une ligne\net sa suite')
    expect(h['harness']).toBe('réel')
    expect(h['délai max']).toBe('42')
  })
  test("s'arrête à la première ligne qui n'est pas un commentaire", () => {
    expect(parseHeader('name: x\n# Harness : simulé\n')).toEqual({})
  })
})

describe('parseScenario', () => {
  test('langue historique française, anglais explicite et erreur si langue inconnue', () => {
    const { file, root } = tempScenario('1-basique', 'X01.yaml', FLOW)
    try {
      expect(parseScenario(file).language).toBe('fr')
      for (const language of ['fr', 'en', 'de', '']) {
        writeFileSync(file, `# Langue : ${language}\n${FLOW}`)
        if (language === 'fr' || language === 'en') expect(parseScenario(file).language).toBe(language)
        else expect(() => parseScenario(file)).toThrow(/Langue/)
      }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
  test('taille de fenêtre logique par scénario, bornée comme le pont GPUI', () => {
    for (const size of ['720x480', '7680x4320', '720x479', '1x2x3', '720x500.1', '7681x4320', '']) {
      const { file, root } = tempScenario('1-basique', 'X01.yaml', `# Fenêtre : ${size}\n${FLOW}`)
      try {
        if (size === '720x480' || size === '7680x4320') {
          expect(envFor(parseScenario(file), root).INSER_AUTOMATION_WINDOW_SIZE).toBe(size)
        } else {
          expect(() => parseScenario(file)).toThrow(/Fenêtre/)
        }
      } finally {
        rmSync(root, { recursive: true, force: true })
      }
    }
  })
  test('niveau, harness, statut et délai', () => {
    const { file } = tempScenario('3-difficile', 'X01-essai.yaml', FLOW)
    const s = parseScenario(file)
    expect(s).toMatchObject({ id: 'X01-essai', levelNum: 3, harness: 'réel', expected: 'échec attendu', expectedNote: 'plainte n° 9', maxSeconds: 42, title: 'Essai' })
  })
  test('refuse un statut inconnu au lieu de le deviner', () => {
    const { file } = tempScenario('1-basique', 'X02.yaml', FLOW.replace('échec attendu — plainte n° 9', 'peut-être'))
    expect(() => parseScenario(file)).toThrow(/Statut/)
  })
  test('refuse un harness absent', () => {
    const { file } = tempScenario('1-basique', 'X03.yaml', FLOW.replace('# Harness       : réel\n', ''))
    expect(() => parseScenario(file)).toThrow(/Harness/)
  })
  test('refuse un dossier de niveau inconnu', () => {
    const { file } = tempScenario('9-autre', 'X04.yaml', FLOW)
    expect(() => parseScenario(file)).toThrow(/niveau inconnu/)
  })
})

describe('splitSegments', () => {
  test('coupe aux actions d\'hôte, garde l\'en-tête et rend les runFlow absolus', () => {
    const segs = splitSegments(FLOW, '/repo/e2e/1-basique')
    expect(segs.map((s) => (s.kind === 'host' ? `${s.action}:${s.arg}` : `flow${s.part}`))).toEqual([
      'flow1',
      'tuer-harness:',
      'flow2',
      'pause:1500',
      'presse-papiers:un\\ndeux',
    ])
    const first = segs[0]
    if (first.kind !== 'flow') throw new Error('flow attendu')
    expect(first.yaml).toContain('name: X01\ntags: [essai]\n---\n')
    expect(first.yaml).toContain('- runFlow: "/repo/e2e/commun/attendre-pret.yaml"')
  })
  test('un flow sans séparateur est une erreur', () => {
    expect(() => splitSegments('- tapOn: "A"\n', '/')).toThrow(/---/)
  })
  test('une famille inconnue, doublée ou sans morceau ne passe pas inaperçue', () => {
    const flow = 'name: x\n---\n# @hôte: verifier-profil '
    expect(() => splitSegments(flow + 'bashe\n- tapOn: "A"', '/')).toThrow(/inconnu/)
    expect(() => splitSegments(flow + 'bash\n# @hôte: verifier-profil kernel\n- tapOn: "A"', '/')).toThrow(/deux hôtes/)
    expect(() => splitSegments(flow + 'bash\n', '/')).toThrow(/sans morceau/)
  })
  test('un morceau sans commande (que des commentaires) est ignoré', () => {
    const segs = splitSegments('name: x\n---\n# @hôte: pause 10\n# rien\n', '/')
    expect(segs).toEqual([{ kind: 'host', action: 'pause', arg: '10' }])
  })
})

describe("langue de l'interface", () => {
  test('le français ne remplace jamais un fichier d’apparence existant', () => {
    const root = mkdtempSync(join(tmpdir(), 'e2e-test-'))
    try {
      const inser = join(root, 'inser')
      const path = join(inser, 'roaming', 'appearance.json')
      seedLanguage(inser, 'en')
      expect(existsSync(inser)).toBe(false)
      seedLanguage(inser, 'fr')
      expect(JSON.parse(readFileSync(path, 'utf8'))).toEqual({ version: 3, language: 'fr' })
      const saved = '{"language":"en","fontSize":18}'
      writeFileSync(path, saved)
      seedLanguage(inser, 'fr')
      expect(readFileSync(path, 'utf8')).toBe(saved)
      expect(() => seedLanguage(path, 'fr')).toThrow()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  async function appearanceAtLaunch(scenario: Scenario, change: (path: string) => void) {
    const root = mkdtempSync(join(tmpdir(), 'e2e-test-'))
    const profiles: string[] = []
    const snapshots: (string | null)[] = []
    let env: Record<string, string> | undefined
    const client = {
      async call(action: string, args: { env?: Record<string, string> }) {
        if (action === 'invoke') return ready(env)
        if (action === 'launch') {
          env = args.env
          const inser = args.env?.INSER_DATA_DIR
          if (!inser) throw new Error("profil d'essai manquant")
          profiles.push(inser)
          const path = join(inser, 'roaming', 'appearance.json')
          snapshots.push(existsSync(path) ? readFileSync(path, 'utf8') : null)
          if (profiles.length === 1) change(path)
          return { text: 'Launched as session s1 (gpui app, pid 44)', isError: false }
        }
        return { text: action === 'stop' ? 'session s1 closed' : `${scenario.id}: PASSED in 1.0s`, isError: false }
      },
    }
    try {
      const result = await runScenario(client, scenario, root, false, new AbortController().signal)
      expect(result.verdict).toBe('passé')
      expect(profiles[0]).toBe(profiles[1])
      expect(existsSync(profiles[0])).toBe(false)
      return snapshots
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }

  test("B09 vérifie le vrai défaut, puis retrouve le choix de l'utilisateur sur le même profil", async () => {
    const scenario = discover().find((s) => s.id === 'B09-anglais-par-defaut')
    if (!scenario) throw new Error('B09 introuvable')
    expect(scenario.language).toBe('en')
    const saved = '{"version":3,"language":"fr","fontSize":18}'
    const snapshots = await appearanceAtLaunch(scenario, (path) => {
      mkdirSync(dirname(path), { recursive: true })
      writeFileSync(path, saved)
    })
    expect(snapshots).toEqual([null, saved])
  })

  test("le profil français est initialisé une seule fois même si l'utilisateur réinitialise ses réglages", async () => {
    const flow = FLOW.split('# @hôte:')[0].replace('échec attendu', 'doit passer') + '# @hôte: relancer-app\n- tapOn: "B"\n'
    const { file, root } = tempScenario('1-basique', 'X01.yaml', flow)
    try {
      const snapshots = await appearanceAtLaunch(parseScenario(file), (path) => rmSync(path))
      expect(snapshots).toEqual(['{"version":3,"language":"fr"}', null])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
})

describe('isolation du harness', () => {
  test('D55 · une coupure ne vise que la famille vérifiée dans la session de test', () => {
    const processes = `
      42     1   ${BINARY}
      43    42   /paquet/bin/orcharness-kerneld
      44    43   /moteur
      45    42   /paquet/bin/orcharness-bash
      46    45   /agent
    `
    expect(harnessPids(42, false, processes, 'bash')).toEqual([45])
    expect(harnessPids(42, true, processes, 'bash')).toEqual([45, 46])
    expect(harnessPids(42, true, processes, 'kernel')).toEqual([43, 44])
    expect(harnessPids(42, true, processes, 'legacy')).toEqual([])
    expect(harnessPids(42, true, processes, null)).toEqual([])
    const double = processes + '\n47 42 /autre/bin/orcharness-bash'
    expect(harnessPids(42, true, double, 'bash')).toEqual([])
  })

  test('le même paquet peut tourner dans make dev, orcli et deux profils de test', () => {
    const processes = `
      42     1   ${BINARY}
      43    42   /paquet partagé/bin/orcharness-kerneld
      44    43   /moteur
      45    44   /outil
      46    42   /un-autre-enfant
      50     1   target/debug/inser
      51    50   /paquet partagé/bin/orcharness-kerneld
      61     1   /paquet partagé/bin/orcharness-kerneld
      71     1   ${BINARY}
      72    71   /autre/bin/termorcharnessd
      81     1   ${BINARY}
      82    81   /paquet partagé/bin/orcharness-bash
      83    82   /moteur
      84    81   /bin/bash
      85    50   /paquet partagé/bin/orcharness-bash
    `
    expect(harnessPids(42, false, processes, 'kernel')).toEqual([43])
    expect(harnessPids(42, true, processes, 'kernel')).toEqual([43, 44, 45])
    expect(harnessPids(71, true, processes, 'legacy')).toEqual([72])
    expect(harnessPids(81, false, processes, 'bash')).toEqual([82])
    expect(harnessPids(81, true, processes, 'bash')).toEqual([82, 83])
    expect(harnessPids(50, true, processes, 'kernel')).toEqual([])
    expect(harnessPids(61, true, processes, 'kernel')).toEqual([])
    expect(harnessPids(null, true, processes, 'kernel')).toEqual([])
    expect(harnessPids(42, true, '', 'kernel')).toEqual([])
  })

  test('le projet de recette est un vrai dépôt, connu d’Inser, et ses contrôles restent dedans', () => {
    const root = mkdtempSync(join(tmpdir(), 'inser-e2e-projet-'))
    try {
      const repo = seedProject(root, join(root, 'inser'))
      expect(existsSync(join(repo, '.git'))).toBe(true)
      expect(JSON.parse(readFileSync(join(root, 'inser/roaming/agents/inser.agents.projects.json'), 'utf8'))).toEqual([repo])
      expect(checkProjectFile(root, 'app/LISEZMOI.md')).toContain('présent')
      expect(checkProjectFile(root, '!app.worktrees')).toContain('absent')
      expect(() => checkProjectFile(root, 'app/rien')).toThrow('introuvable')
      expect(() => checkProjectFile(root, '!app/LISEZMOI.md')).toThrow('ne devrait pas exister')
      expect(() => checkProjectFile(root, '../inser')).toThrow('hors du projet')
      expect(() => checkProjectFile(root, '!')).toThrow('hors du projet')
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  test('les tickets de recette restent sur le profil simulé', () => {
    const header = { simulation: 'taches' }
    const root = join(tmpdir(), 'inser-e2e-tickets')
    expect(envFor({ harness: 'simulé', header }, root).INSER_MOCK_TICKETS).toBe('us35')
    expect(envFor({ harness: 'réel', header }, root).INSER_MOCK_TICKETS).toBeUndefined()
    expect(envFor({ harness: 'simulé' }, root).INSER_MOCK_TICKETS).toBeUndefined()
  })

  test('le scénario appareils reste sur le profil simulé', () => {
    const header = { simulation: 'appareils' }
    const root = join(tmpdir(), 'inser-e2e-appareils')
    expect(envFor({ harness: 'simulé', header }, root).INSER_PAIR_RECIPE).toBe('mob02')
    expect(envFor({ harness: 'réel', header }, root).INSER_PAIR_RECIPE).toBeUndefined()
    expect(envFor({ harness: 'simulé' }, root).INSER_PAIR_RECIPE).toBeUndefined()
  })

  test('la forge de recette est réservée au profil simulé', () => {
    const header = { simulation: 'revue-github' }
    const root = join(tmpdir(), 'inser-e2e-forge')
    expect(envFor({ harness: 'simulé', header }, root).INSER_MOCK_FORGE).toBe('review')
    expect(envFor({ harness: 'réel', header }, root).INSER_MOCK_FORGE).toBeUndefined()
    expect(envFor({ harness: 'simulé' }, root).INSER_MOCK_FORGE).toBeUndefined()
    const gitlab = { simulation: 'revue-gitlab' }
    expect(envFor({ harness: 'simulé', header: gitlab }, root).INSER_MOCK_FORGE).toBe('gitlab')
    expect(envFor({ harness: 'réel', header: gitlab }, root).INSER_MOCK_FORGE).toBeUndefined()
  })

  test('comparaison sur copies simulées uniquement dans le scénario dédié', () => {
    const header = { simulation: 'comparaison' }
    const root = join(tmpdir(), 'inser-e2e-comparaison')
    expect(envFor({ harness: 'simulé', header }, root).INSER_COMPARISON_DOUBLE).toBe('fixture')
    expect(envFor({ harness: 'réel', header }, root).INSER_COMPARISON_DOUBLE).toBeUndefined()
    expect(envFor({ harness: 'simulé' }, root).INSER_COMPARISON_DOUBLE).toBeUndefined()
  })

  test('seul le scénario de réglages simulé active cet inventaire RPC', () => {
    const header = { simulation: 'reglages' }
    const root = join(tmpdir(), 'inser-e2e-reglages')
    const env = envFor({ harness: 'simulé', header }, root)
    expect(env.INSER_MOCK_PLAN_DECISION).toBe('1')
    expect(env.INSER_MOCK_RPC_PROTOCOL).toBe('4')
    expect(envFor({ harness: 'réel', header }, root)).toEqual(envFor({ harness: 'réel' }, root))
  })

  test('la mémoire de démonstration reste hors des lancements réels', () => {
    const header = { simulation: 'memoire' }
    const root = join(tmpdir(), 'inser-e2e-memoire')
    expect(envFor({ harness: 'simulé', header }, root).INSER_MOCK_MEMORY).toBe('1')
    expect(envFor({ harness: 'réel', header }, root)).toEqual(envFor({ harness: 'réel' }, root))
    expect(envFor({ harness: 'simulé' }, root).INSER_MOCK_MEMORY).toBeUndefined()
  })

  test('les extensions simulées restent hors des lancements réels', () => {
    const header = { simulation: 'extensions' }
    const root = join(tmpdir(), 'inser-e2e-extensions')
    expect(envFor({ harness: 'simulé', header }, root).INSER_MOCK_EXTENSIONS).toBe('1')
    expect(envFor({ harness: 'réel', header }, root)).toEqual(envFor({ harness: 'réel' }, root))
    expect(envFor({ harness: 'simulé' }, root).INSER_MOCK_EXTENSIONS).toBeUndefined()
  })

  test('les règles d’essai restent dans le profil temporaire et hors des lancements réels', () => {
    const header = { simulation: 'regles' }
    const root = mkdtempSync(join(tmpdir(), 'inser-e2e-regles-'))
    try {
      const env = envFor({ harness: 'simulé', header }, root)
      const file = join(root, 'regles', 'policy.json')
      expect([env.INSER_MOCK_POLICY, env.INSER_POLICY_FILE]).toEqual(['1', file])
      expect(envFor({ harness: 'réel', header }, root)).toEqual(envFor({ harness: 'réel' }, root))
      expect(envFor({ harness: 'simulé' }, root).INSER_POLICY_FILE).toBeUndefined()
      setPolicy(root, 'appliquees')
      expect(JSON.parse(readFileSync(file, 'utf8')).organization).toBe('Exemple')
      // Le lecteur refuse un fichier ou un dossier que d'autres peuvent écrire.
      expect(statSync(file).mode & 0o022).toBe(0)
      expect(statSync(join(root, 'regles')).mode & 0o022).toBe(0)
      setPolicy(root, 'retirees')
      setPolicy(root, 'retirees')
      expect(existsSync(file)).toBe(false)
      expect(() => setPolicy(root, '../ailleurs')).toThrow('règles inconnues')
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  test('seul le double de guidage reçoit ses options', () => {
    const header = { simulation: 'guidage' }
    const root = join(tmpdir(), 'inser-e2e-guidage')
    expect(envFor({ harness: 'simulé', header }, root).INSER_MOCK_PLAN_DECISION).toBe('1')
    expect(envFor({ harness: 'réel', header }, root).INSER_MOCK_PLAN_DECISION).toBeUndefined()
    const env = envFor({ harness: 'simulé', header }, root)
    expect(env.INSER_MOCK_ACCOUNTS).toBe('single')
    expect(env.INSER_MOCK_STEER).toBe('on')
    expect(envFor({ harness: 'réel', header }, root)).toEqual(envFor({ harness: 'réel' }, root))
    expect(envFor({ harness: 'simulé', header: { simulation: 'autre' } }, root)).toEqual(envFor({ harness: 'simulé' }, root))
  })

  test('Kernel, Bash et les anciens paquets ont chacun un répertoire privé par scénario, y compris après relance', () => {
    const premier = join(tmpdir(), 'inser-e2e-premier')
    const second = join(tmpdir(), 'inser-e2e-second')
    const réel = envFor({ harness: 'réel' }, premier)
    expect(réel).toEqual({
      INSER_HARNESS: '',
      INSER_E2E_ROOT: premier,
      ORCHARNESS_MASK_HOST: '1',
      INSER_DATA_DIR: join(premier, 'inser'),
      TERMORCHARNESS_DATA: join(premier, 'harness'),
      ORCHARNESS_KERNEL_DATA: join(premier, 'orcharness'),
      ORCHARNESS_BASH_DATA: join(premier, 'orcharness-bash'),
    })
    expect(envFor({ harness: 'réel' }, premier)).toEqual(réel)
    // Le format simulé reste celui d'avant : pas de racine de garde.
    const { INSER_E2E_ROOT: _racine, ORCHARNESS_MASK_HOST: _masque, ...simulé } = réel
    expect(envFor({ harness: 'simulé' }, premier)).toEqual({ ...simulé, INSER_HARNESS: 'mock' })
    expect(envFor({ harness: 'réel' }, 'relatif').INSER_E2E_ROOT).toBe(join(process.cwd(), 'relatif'))
    expect(envFor({ harness: 'réel' }, second).ORCHARNESS_KERNEL_DATA).toBe(join(second, 'orcharness'))
    expect(envFor({ harness: 'réel' }, second).ORCHARNESS_BASH_DATA).toBe(join(second, 'orcharness-bash'))
  })
})

describe('filtres et verdicts', () => {
  test('les scénarios du dépôt se lisent tous et respectent les minimums par niveau', () => {
    const all = discover()
    const per = (n: number) => all.filter((s) => s.levelNum === n).length
    expect([per(1) >= 6, per(2) >= 5, per(3) >= 4, per(4) >= 3, per(5) >= 3]).toEqual([true, true, true, true, true])
    expect(new Set(all.map((s) => s.id)).size).toBe(all.length)
  })
  test('registre npm : aucune carte attendue, et une seule pour un autre hôte public', () => {
    const all = discover()
    const flow = (s?: Scenario) => readFileSync(s?.file ?? '', 'utf8')
    const [store, hosts] = ['D41-', 'D42-'].map((id) => all.find((s) => s.id.startsWith(id)))
    for (const scenario of [store, hosts]) {
      expect(scenario?.expected).toBe('doit passer')
      expect(flow(scenario)).not.toContain('registry.npmjs.org:443')
      expect(flow(scenario)).not.toContain('optional')
    }
    // Aucun magasin nommé : le second tour doit retrouver celui du premier.
    expect(flow(store)).not.toContain('--store-dir')
    // Un seul marqueur, après deux réponses 200.
    expect(flow(hosts)).toContain('visible: "EXAMPLE-OK-200200"')
  })
  test('filtre par niveau, motif et harness', () => {
    const all = discover()
    expect(filterScenarios(all, { levels: [1] }).every((s) => s.levelNum === 1)).toBe(true)
    expect(filterScenarios(all, { pattern: '^B02' }).map((s) => s.id)).toEqual(['B02-envoi-instantane'])
    expect(filterScenarios(all, { harness: 'réel' }).every((s) => s.harness === 'réel')).toBe(true)
  })
  test('verdict selon le statut déclaré', () => {
    expect(verdict('doit passer', true)).toBe('passé')
    expect(verdict('doit passer', false)).toBe('échoué')
    expect(verdict('échec attendu', false)).toBe('échec attendu')
    expect(verdict('échec attendu', true)).toBe('passé (retirer la marque)')
    expect(verdict('à vérifier', false)).toBe('échoué')
  })
  test('arguments', () => {
    expect(parseArgs(['prepare', '--langue', 'en']).language).toBe('en')
    expect(() => parseArgs(['prepare', '--langue', 'de'])).toThrow(/Langue/)
    expect(() => parseArgs(['lance', '--langue', 'fr'])).toThrow(/option inconnue/)
    expect(parseArgs(['lance', '--niveau', '1,moyen', '--harness', 'simule', '--sans-build'])).toMatchObject({ levels: [1, 2], harness: 'simulé', build: false })
    expect(() => parseArgs(['lance', '--niveau', '7'])).toThrow(/niveau inconnu/)
    expect(() => parseArgs(['lance', '--inconnue'])).toThrow(/option inconnue/)
  })
})

describe('sélection de la fenêtre MCP', () => {
  async function exercice(flow: string) {
    const { file, root } = tempScenario('3-difficile', 'X01.yaml', flow)
    const targets: string[] = []
    let launches = 0
    let env: Record<string, string> | undefined
    const client = {
      async call(action: string, args: { session?: string; window?: number; env?: Record<string, string> }) {
        if (action === 'invoke') {
          targets.push(`invoke ${args.session}`)
          return ready(env)
        }
        if (action === 'launch') {
          env = args.env
          return { text: `Launched as session s${++launches} (gpui app, pid 44)`, isError: false }
        }
        if (action === 'stop') return { text: `session s${launches} closed`, isError: false }
        if (action === 'run_flow' || action === 'screenshot') targets.push(`${action} ${args.session}/${args.window}`)
        return { text: 'X01: PASSED in 1.0s', isError: false }
      },
    }
    try {
      const result = await runScenario(client, parseScenario(file), join(root, 'results'), false, new AbortController().signal)
      return { result, targets, launches }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }

  test('D07 cible deux fenêtres successives dans la même application et revient chaque fois à la principale', async () => {
    const scenario = discover().find((s) => s.id.startsWith('D07-'))
    if (!scenario) throw new Error('D07 introuvable')
    const { result, targets, launches } = await exercice(readFileSync(scenario.file, 'utf8'))
    expect(result.verdict).toBe('passé')
    expect(launches).toBe(1)
    // Harness simulé : aucun appel au profil, format inchangé.
    expect(targets).toEqual([
      'run_flow s1/0', 'run_flow s1/1', 'run_flow s1/0', 'run_flow s1/2', 'run_flow s1/0', 'screenshot s1/0',
    ])
  })

  const start = FLOW.split('# @hôte:')[0].replace('échec attendu', 'doit passer')
  test('une relance réinitialise la cible et le profil est relu avant chaque morceau réel', async () => {
    const { targets } = await exercice(start + '# @hôte: fenêtre 1\n- tapOn: "B"\n# @hôte: relancer-app\n- tapOn: "C"\n')
    expect(targets).toEqual(['invoke s1', 'run_flow s1/0', 'invoke s1', 'run_flow s1/1', 'invoke s2', 'run_flow s2/0', 'screenshot s2/0'])
  })

  test('un index invalide bloque la suite et laisse la capture sur la dernière fenêtre ciblée', async () => {
    const { result, targets } = await exercice(start + '# @hôte: fenêtre 1\n- tapOn: "B"\n# @hôte: fenêtre -1\n- tapOn: "C"\n')
    expect(result.verdict).toBe('échoué')
    expect(result.cause).toContain('index de fenêtre invalide')
    expect(targets.filter((t) => !t.startsWith('invoke'))).toEqual(['run_flow s1/0', 'run_flow s1/1', 'screenshot s1/1'])
  })
})

describe('une seule instance de recette', () => {
  async function exercice(stop: string, relancer = false, interrompre = false) {
    const body = FLOW.split('# @hôte:')[0] + (relancer ? '# @hôte: relancer-app\n- tapOn: "B"\n' : '')
    const { file, root } = tempScenario('1-basique', 'X01-fermeture.yaml', body.replace('échec attendu', 'doit passer'))
    const actions: string[] = []
    let active = 0
    let max = 0
    let launches = 0
    const campaign = new AbortController()
    let env: Record<string, string> | undefined
    const client = {
      async call(action: string, args: { env?: Record<string, string> }) {
        actions.push(action)
        if (action === 'invoke') return ready(env)
        if (action === 'launch') {
          env = args.env
          max = Math.max(max, ++active)
          return { text: `Launched as session s${++launches} (gpui app, pid 44)`, isError: false }
        }
        if (action === 'stop') {
          if (stop === 'perdu') throw new Error('pont déconnecté')
          if (stop === 'ok') active--
          return { text: stop === 'autre' ? 'session s99 closed' : `session s${launches} closed`, isError: stop === 'survivant' }
        }
        if (action === 'run_flow' && interrompre) campaign.abort()
        return { text: 'X01: PASSED in 1.0s', isError: false }
      },
    }
    try {
      const result = await runScenario(client, parseScenario(file), join(root, 'results'), false, campaign.signal)
      const preserved = result.arretIncertain && existsSync(result.arretIncertain)
      if (result.arretIncertain) rmSync(result.arretIncertain, { recursive: true, force: true })
      return { result, actions, max, launches, active, preserved }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }

  test('la relance attend la confirmation du pilote', async () => {
    const { max, launches, active, result } = await exercice('ok', true)
    expect([max, launches, active]).toEqual([1, 2, 0])
    expect(result.verdict).toBe('passé')
    expect(result.arretIncertain).toBeUndefined()
  })

  for (const stop of ['survivant', 'perdu', 'autre']) {
    test(`arrêt non confirmé (${stop}) même après un flow réussi`, async () => {
      const { result, preserved } = await exercice(stop)
      expect(result.verdict).toBe('erreur du lanceur')
      expect(result.cause).toContain('fermeture non confirmée')
      expect(preserved).toBe(true)
    })
  }

  test('pas de second lancement ni de second stop après une fermeture refusée', async () => {
    const { result, actions } = await exercice('survivant', true)
    expect(actions).toEqual(['launch', 'invoke', 'run_flow', 'stop'])
    expect(result.verdict).toBe('erreur du lanceur')
  })

  test('une interruption empêche les actions hôte suivantes et ferme la seule session', async () => {
    const { actions, active, result } = await exercice('ok', true, true)
    expect(actions).toEqual(['launch', 'invoke', 'run_flow', 'stop'])
    expect(active).toBe(0)
    expect(result.verdict).toBe('erreur du lanceur')
  })

  test('si le pont se ferme en pleine interruption, conserver les données et ne pas relancer', async () => {
    const { actions, launches, preserved, result } = await exercice('perdu', true, true)
    expect(actions).toEqual(['launch', 'invoke', 'run_flow', 'stop'])
    expect(launches).toBe(1)
    expect(preserved).toBe(true)
    expect(result.cause).toContain('pont déconnecté')
  })
})

describe('profil réellement ouvert par le harness', () => {
  const READY = { state: 'ready', family: 'kernel', dataDir: '/x', rpcProtocol: 4, epoch: 3, fallback: false } as const

  test('format strict de harness_test_profile', () => {
    expect(parseTestProfile('{"state":"pending"}')).toEqual({ state: 'pending' })
    expect(parseTestProfile(' {"state":"failed","reason":"pas de daemon"}\n')).toEqual({ state: 'failed', reason: 'pas de daemon' })
    expect(parseTestProfile(JSON.stringify(READY))).toEqual(READY)
    expect(parseTestProfile(`harness_test_profile → (0s)\n${JSON.stringify(READY)}`)).toEqual(READY)
    expect(parseTestProfile('harness_test_profile → (0.25s)\n{"state":"pending"}')).toEqual({ state: 'pending' })
    for (const duration of ['1ms', '45ms', '0s', '1.005s']) {
      expect(parseTestProfile(`harness_test_profile → (${duration})\n${JSON.stringify(READY)}`)).toEqual(READY)
    }
    expect(() => parseTestProfile('harness_test_profile → (inconnu)\n{"state":"pending"}')).toThrow(/format/)
    expect(() => parseTestProfile('autre → (0s)\n{"state":"pending"}')).toThrow(/format/)
    expect(() => parseTestProfile('harness_test_profile → (0s)\n{"state":"pending"}\n{}')).toThrow(/format/)
    for (const family of ['kernel', 'bash', 'legacy']) {
      for (const rpcProtocol of [4, 2, 1, null]) {
        expect(parseTestProfile(JSON.stringify({ ...READY, family, rpcProtocol, dataDir: null, epoch: 0, fallback: true }))).toMatchObject({ family, rpcProtocol })
      }
    }
    const refusés = [
      '', 'ok', 'pending', 'null', '[]', '"ready"', `profil : ${JSON.stringify(READY)}`,
      '{"state":"pending","epoch":1}', '{"state":"failed"}', '{"state":"failed","reason":3}', '{"state":"inconnu"}', '{}',
      JSON.stringify({ ...READY, family: 'codex' }), JSON.stringify({ ...READY, rpcProtocol: 3 }), JSON.stringify({ ...READY, rpcProtocol: '4' }),
      JSON.stringify({ ...READY, epoch: -1 }), JSON.stringify({ ...READY, epoch: 1.5 }), JSON.stringify({ ...READY, epoch: '1' }),
      JSON.stringify({ ...READY, fallback: 'non' }), JSON.stringify({ ...READY, dataDir: 4 }), JSON.stringify({ ...READY, session: 'privée' }),
      JSON.stringify({ ...READY, epoch: undefined }),
    ]
    for (const text of refusés) expect(() => parseTestProfile(text)).toThrow(/format/)
  })

  function profils() {
    const root = mkdtempSync(join(tmpdir(), 'e2e-profil-'))
    const dehors = mkdtempSync(join(tmpdir(), 'e2e-temoin-'))
    const env = envFor({ harness: 'réel' }, root)
    for (const key of ['ORCHARNESS_KERNEL_DATA', 'ORCHARNESS_BASH_DATA', 'TERMORCHARNESS_DATA', 'INSER_DATA_DIR']) mkdirSync(env[key], { recursive: true })
    const nettoie = () => {
      rmSync(root, { recursive: true, force: true })
      rmSync(dehors, { recursive: true, force: true })
    }
    return { root, dehors, env, nettoie }
  }

  test('chaque famille a son seul dossier, résolu physiquement sous la racine du scénario', () => {
    const { env, dehors, root, nettoie } = profils()
    try {
      const p = (family: 'kernel' | 'bash' | 'legacy', dataDir: string | null, fallback = false) =>
        ({ state: 'ready' as const, family, dataDir, rpcProtocol: family === 'legacy' ? 2 as const : 4 as const, epoch: 1, fallback })
      expect(checkProfilePath(p('kernel', env.ORCHARNESS_KERNEL_DATA), env).family).toBe('kernel')
      expect(checkProfilePath(p('bash', env.ORCHARNESS_BASH_DATA), env).family).toBe('bash')
      expect(checkProfilePath(p('legacy', env.TERMORCHARNESS_DATA), env).family).toBe('legacy')
      // Même dossier par un autre chemin : accepté (résolution physique).
      expect(() => checkProfilePath(p('kernel', join(env.ORCHARNESS_BASH_DATA, '..', 'orcharness')), env)).not.toThrow()
      expect(checkProfilePath(p('kernel', env.ORCHARNESS_KERNEL_DATA, true), env).note).toContain('repli Bash → Kernel')

      const refus = (profile: ReturnType<typeof p>, motif: RegExp) => {
        let message = ''
        try {
          checkProfilePath(profile, env)
        } catch (e) {
          message = (e as Error).message
        }
        expect(message).toMatch(motif)
        expect(message).toContain(profile.family)
        return message
      }
      const extérieur = refus(p('kernel', dehors), /dossier extérieur/)
      expect(extérieur).toContain(`attendu ${env.ORCHARNESS_KERNEL_DATA}`)
      expect(extérieur).toContain(`reçu ${dehors}`)
      refus(p('kernel', env.ORCHARNESS_BASH_DATA), /autre profil du scénario \(bash\)/)
      refus(p('bash', env.TERMORCHARNESS_DATA), /autre profil du scénario \(legacy\)/)
      refus(p('legacy', env.INSER_DATA_DIR), /autre profil du scénario \(inser\)/)
      refus(p('kernel', root), /pas celui de la famille/)
      refus(p('kernel', null), /chemin indéterminé/)
      refus(p('kernel', 'orcharness'), /chemin relatif/)
      refus(p('kernel', join(root, 'absent')), /introuvable/)
      // Repli déclaré mais famille Bash : incohérent.
      refus(p('bash', env.ORCHARNESS_BASH_DATA, true), /repli/)
      // Lien sortant : le dossier annoncé pointe hors de la racine.
      rmSync(env.ORCHARNESS_KERNEL_DATA, { recursive: true })
      symlinkSync(dehors, env.ORCHARNESS_KERNEL_DATA)
      refus(p('kernel', env.ORCHARNESS_KERNEL_DATA), /lien sortant/)
      // Lien interne vers un autre profil.
      rmSync(env.ORCHARNESS_KERNEL_DATA)
      symlinkSync(env.ORCHARNESS_BASH_DATA, env.ORCHARNESS_KERNEL_DATA)
      refus(p('kernel', env.ORCHARNESS_KERNEL_DATA), /autre profil du scénario \(bash\)/)
    } finally {
      nettoie()
    }
  })

  test('les pannes ne dispensent jamais un envoi du contrôle de profil', () => {
    for (const prefix of ['D06-', 'T01-', 'P02-']) {
      const flow = discover().find((s) => s.id.startsWith(prefix))
      if (!flow) throw new Error(prefix)
      const segs = splitSegments(readFileSync(flow.file, 'utf8'), dirname(flow.file)).filter((s) => s.kind === 'flow')
      expect(segs).toHaveLength(3)
      if (prefix !== 'P02-') {
        expect(segs[1].yaml).toContain('role: button, text: "Relancer"')
        expect(observesDisruption(segs[1].yaml.replaceAll('Relancer', 'Envoyer'))).toBe(false)
      }
      expect(segs.map((s) => observesDisruption(s.yaml))).toEqual([false, true, false])
      expect(observesDisruption(segs[1].yaml + '\n- pressKey: Enter\n')).toBe(false)
    }
  })

  test('une époque ancienne ne peut pas autoriser un envoi après redémarrage du daemon', () => {
    const r = (epoch: number, family: 'kernel' | 'bash' = 'kernel') => ({ state: 'ready' as const, family, dataDir: '/x', rpcProtocol: 4 as const, epoch, fallback: false })
    const g = new ProfileGate()
    g.begin('s1')
    expect(g.decide('s1', { state: 'pending' }, g.takeLenient())).toBe('attendre')
    expect(() => g.decide('s1', { state: 'failed', reason: 'x' }, false)).toThrow(/x/)
    expect(g.decide('s1', r(1), g.takeLenient())).toBe('autorisé')
    expect(() => g.decide('s2', r(1), false)).toThrow(/autre session/)
    expect(() => g.decide('s1', r(0), false)).toThrow(/recul/)
    expect(() => g.decide('s1', r(1, 'bash'), false)).toThrow(/famille/)
    // tuer-harness : le morceau suivant observe la panne, sans autorisation.
    g.disrupt('redémarrage')
    let lenient = g.takeLenient()
    expect(lenient).toBe(true)
    expect(g.decide('s1', r(1), lenient)).toBe('sans autorisation')
    expect(g.takeLenient()).toBe(false)
    expect(g.decide('s1', r(1), false)).toBe('attendre')
    expect(g.decide('s1', { state: 'pending' }, false)).toBe('attendre')
    expect(g.decide('s1', r(2, 'bash'), false)).toBe('autorisé')
    expect(g.decide('s1', r(2, 'bash'), false)).toBe('autorisé')
    // Gel puis dégel : même connexion possible, mais panne tolérée une fois.
    g.disrupt('gel')
    lenient = g.takeLenient()
    expect(g.decide('s1', { state: 'failed', reason: 'gelé' }, lenient)).toBe('sans autorisation')
    expect(g.decide('s1', r(2, 'bash'), false)).toBe('autorisé')
    // Relance : nouvelle instance, l'époque repart et l'ancienne n'est plus comparée.
    g.disrupt('redémarrage')
    g.begin('s2')
    expect(g.takeLenient()).toBe(false)
    expect(g.decide('s2', r(0), false)).toBe('autorisé')
    expect(() => g.decide('s1', r(5), false)).toThrow(/autre session/)
  })
})

describe('contrôle du profil avant chaque tour réel', () => {
  const REAL = FLOW.split('# @hôte:')[0].replace('échec attendu', 'doit passer')
  const defaut = { ...PROFILE_WAIT }
  afterEach(() => Object.assign(PROFILE_WAIT, defaut))

  type Reply = { text: string; isError: boolean }
  type Answer = (n: number, session: string, env: Record<string, string>, campaign: AbortController) => Reply | Promise<Reply>

  const empreinte = (file: string) => createHash('sha256').update(readFileSync(file)).digest('hex')

  async function joue(answer: Answer, flow = REAL, prepare?: (root: string) => void) {
    const { file, root } = tempScenario('2-moyen', 'X01.yaml', flow)
    const dehors = mkdtempSync(join(tmpdir(), 'e2e-temoin-'))
    const témoin = join(dehors, 'sessions.json')
    writeFileSync(témoin, '{"session":"témoin"}')
    const avant = empreinte(témoin)
    const log: string[] = []
    const timeouts: { mcp: number; daemon: number }[] = []
    const envs: Record<string, string>[] = []
    const campaign = new AbortController()
    let launches = 0
    let invokes = 0
    const client = {
      async call(action: string, args: Record<string, any>, timeout?: number) {
        if (action === 'launch') {
          envs.push(args.env)
          prepare?.(dehors)
          log.push('launch')
          return { text: `Launched as session s${++launches} (gpui app, pid 44)`, isError: false }
        }
        if (action === 'invoke') {
          expect(Object.keys(args).sort()).toEqual(['args', 'command', 'session', 'timeout_ms'])
          expect(args).toMatchObject({ command: 'harness_test_profile', args: {} })
          timeouts.push({ mcp: timeout ?? Infinity, daemon: args.timeout_ms })
          log.push(`invoke ${args.session}`)
          return answer(++invokes, args.session, envs.at(-1)!, campaign)
        }
        if (action === 'stop') {
          log.push('stop')
          return { text: `session s${launches} closed`, isError: false }
        }
        if (action === 'run_flow') log.push(`run_flow ${args.session}`)
        return { text: 'X01: PASSED in 1.0s', isError: false }
      },
    }
    try {
      const t0 = performance.now()
      const result = await runScenario(client, parseScenario(file), join(root, 'results'), false, campaign.signal)
      const secondes = (performance.now() - t0) / 1000
      expect(existsSync(témoin)).toBe(true)
      expect(empreinte(témoin)).toBe(avant)
      const envois = log.filter((l) => l.startsWith('run_flow')).length
      return { result, log, envois, timeouts, envs, dehors, secondes }
    } finally {
      rmSync(root, { recursive: true, force: true })
      rmSync(dehors, { recursive: true, force: true })
    }
  }

  test('Kernel RPC 4 : contrôle puis tour, profil indiqué dans le déroulement', async () => {
    const { result, log, envs } = await joue((_n, _s, env) => ready(env))
    expect(result.verdict).toBe('passé')
    expect(log).toEqual(['launch', 'invoke s1', 'run_flow s1', 'stop'])
    const profil = result.segments.find((s) => s.kind === 'profil')
    expect(profil?.output).toContain(`kernel · RPC 4 · époque 1 · ${envs[0].ORCHARNESS_KERNEL_DATA}`)
    expect(envs[0].INSER_E2E_ROOT).toBe(dirname(envs[0].ORCHARNESS_KERNEL_DATA))
  })

  test('paquet historique RPC 2 avec le bon profil', async () => {
    const { result, envois } = await joue((_n, _s, env) => ready(env, 'legacy'))
    expect(result.verdict).toBe('passé')
    expect(envois).toBe(1)
  })

  test('un hôte demandé exige sa propre connexion sans repli avant le morceau suivant', async () => {
    const flow = REAL + '# @hôte: verifier-profil bash\n- tapOn: "B"\n'
    const ok = await joue((n, _s, env) => ready(env, n === 1 ? 'kernel' : 'bash', { epoch: n }), flow)
    expect(ok.result.verdict).toBe('passé')
    expect(ok.envois).toBe(2)
    for (const fallback of [false, true]) {
      const ko = await joue((n, _s, env) => ready(env, 'kernel', { epoch: n, fallback: n > 1 && fallback }), flow)
      expect(ko.result.cause).toContain('hôte attendu bash, reçu kernel')
      expect(ko.envois).toBe(1)
    }
    const repli = await joue((_n, _s, env) => ready(env, 'kernel', { fallback: true }), flow.replace('profil bash', 'profil kernel'))
    expect(repli.result.cause).toContain('reçu kernel par repli')
    const mock = await joue((_n, _s, env) => ready(env), flow.replace('réel', 'simulé'))
    expect(mock.result.cause).toContain('exige un harness réel')
  })

  test('repli Bash → Kernel : profil Kernel exigé et repli signalé', async () => {
    const ok = await joue((_n, _s, env) => ready(env, 'kernel', { fallback: true }))
    expect(ok.result.verdict).toBe('passé')
    expect(ok.result.segments.find((s) => s.kind === 'profil')?.output).toContain('repli Bash → Kernel')
    const ko = await joue((_n, _s, env) => (ready(env, 'bash'), ready(env, 'kernel', { fallback: true, dataDir: env.ORCHARNESS_BASH_DATA })))
    expect(ko.envois).toBe(0)
    expect(ko.result.cause).toMatch(/autre profil du scénario \(bash\)/)
  })

  test('une réponse tardive, même valide, ne déclenche aucun morceau', async () => {
    PROFILE_WAIT.totalMs = 20
    const { envois, result, envs } = await joue(async (_n, _s, env) => {
      await Bun.sleep(50)
      return ready(env)
    })
    expect(envois).toBe(0)
    expect(result.cause).toMatch(/délai/)
    expect(result.cause).toContain('dernier état : aucune réponse')
    expect(result.cause).toContain(`attendu sous ${envs[0].INSER_E2E_ROOT}`)
  })

  for (const moment of ['entre deux lectures', 'au retour de la seconde lecture']) {
    test(`échéance ${moment} : dernier état fiable, racine attendue et aucun envoi`, async () => {
      PROFILE_WAIT.pollMs = 1
      const horloge = spyOn(performance, 'now').mockReturnValue(0)
      try {
        const { result, envois, log, envs } = await joue((n, _s, env) => {
          if (n === 1) return {
            isError: false,
            get text() {
              // La première réponse a déjà passé le contrôle du délai.
              if (moment === 'entre deux lectures') horloge.mockReturnValue(PROFILE_WAIT.totalMs)
              return '{"state":"pending"}'
            },
          }
          horloge.mockReturnValue(PROFILE_WAIT.totalMs)
          return ready(env)
        })
        expect(envois).toBe(0)
        expect(log).toEqual(moment === 'entre deux lectures'
          ? ['launch', 'invoke s1', 'stop']
          : ['launch', 'invoke s1', 'invoke s1', 'stop'])
        expect(result.verdict).toBe('erreur du lanceur')
        expect(result.cause).toMatch(/délai.*profil du harness non confirmé.*dernier état : pending/)
        expect(result.cause).toContain(`attendu sous ${envs[0].INSER_E2E_ROOT}`)
        expect(result.segments.find((s) => s.kind === 'profil')?.output).toBe(result.cause.replace('profil du harness · ', ''))
      } finally {
        horloge.mockRestore()
      }
    })
  }

  test('refus des familles et protocoles contradictoires ou inconnus', async () => {
    for (const [family, rpcProtocol] of [['kernel', 2], ['legacy', 4], ['bash', null]] as const) {
      const { envois, result } = await joue((_n, _s, env) => ready(env, family, { rpcProtocol }))
      expect(envois).toBe(0)
      expect(result.cause).toMatch(/protocole/)
    }
  })

  test('un fichier ordinaire ne peut pas servir de profil', async () => {
    const { envois, result } = await joue((_n, _s, env) => {
      const reply = ready(env)
      rmSync(env.ORCHARNESS_KERNEL_DATA, { recursive: true })
      writeFileSync(env.ORCHARNESS_KERNEL_DATA, 'fichier')
      return reply
    })
    expect(envois).toBe(0)
    expect(result.cause).toMatch(/dossier/)
  })

  test('attend la connexion en cours, sans envoyer avant', async () => {
    const { result, log } = await joue((n, _s, env) => (n < 3 ? { text: '{"state":"pending"}', isError: false } : ready(env)))
    expect(result.verdict).toBe('passé')
    expect(log).toEqual(['launch', 'invoke s1', 'invoke s1', 'invoke s1', 'run_flow s1', 'stop'])
  })

  const refus: [string, Answer, RegExp, ((dehors: string) => void)?][] = [
    ['dossier extérieur', (_n, _s, env) => ready(env, 'kernel', { dataDir: dirname(dirname(env.ORCHARNESS_KERNEL_DATA)) }), /dossier extérieur/],
    ['dossier frère', (_n, _s, env) => (ready(env, 'bash'), ready(env, 'kernel', { dataDir: env.ORCHARNESS_BASH_DATA })), /autre profil du scénario \(bash\)/],
    ['chemin indéterminé', (_n, _s, env) => ready(env, 'kernel', { dataDir: null }), /chemin indéterminé/],
    ['réponse absente', () => ({ text: 'no command "harness_test_profile" registered by the app', isError: true }), /réponse absente/],
    ['pont muet', () => { throw new Error('invoke : pas de réponse en 10 s') }, /réponse absente.*pas de réponse/],
    ['format inconnu', () => ({ text: '{"state":"ready"}', isError: false }), /format/],
    ['harness en échec', () => ({ text: '{"state":"failed","reason":"daemon introuvable"}', isError: false }), /daemon introuvable/],
  ]
  for (const [nom, answer, motif] of refus) {
    test(`refus avant tout tour : ${nom}`, async () => {
      const { result, envois, log } = await joue(answer)
      expect(envois).toBe(0)
      expect(result.verdict).toBe('erreur du lanceur')
      expect(result.cause).toMatch(motif)
      expect(result.cause).toContain('profil du harness')
      expect(log.at(-1)).toBe('stop')
    })
  }

  test('refus avant tout tour : lien sortant, sans toucher au dossier visé', async () => {
    let lienVers = ''
    const { result, envois } = await joue((_n, _s, env, _c) => {
      symlinkSync(lienVers, env.ORCHARNESS_KERNEL_DATA)
      return ready(env)
    }, REAL, (dehors) => (lienVers = dehors))
    expect(envois).toBe(0)
    expect(result.cause).toMatch(/lien sortant/)
  })


  test('délai borné : une connexion qui ne se termine jamais échoue sans envoi', async () => {
    PROFILE_WAIT.totalMs = 300
    PROFILE_WAIT.pollMs = 20
    const { result, envois, timeouts, secondes } = await joue(() => ({ text: '{"state":"pending"}', isError: false }))
    expect(envois).toBe(0)
    expect(result.cause).toMatch(/profil du harness non confirmé.*pending/)
    expect(result.cause).toContain('attendu sous')
    expect(secondes).toBeLessThan(5)
    for (const t of timeouts) {
      expect(t.daemon).toBeGreaterThan(0)
      expect(t.mcp).toBeLessThanOrEqual(PROFILE_WAIT.totalMs)
      expect(t.daemon).toBeLessThanOrEqual(t.mcp)
    }
  })

  test("annulation pendant l'attente : aucun envoi différé", async () => {
    PROFILE_WAIT.pollMs = 20
    const { result, envois, log } = await joue((n, _s, _env, campaign) => {
      if (n === 2) campaign.abort()
      return { text: '{"state":"pending"}', isError: false }
    })
    expect(envois).toBe(0)
    expect(log.filter((l) => l.startsWith('invoke')).length).toBe(2)
    expect(result.verdict).toBe('erreur du lanceur')
  })

  test('annulation pendant la lecture : la réponse prête ne déclenche pas le morceau', async () => {
    const { envois, result } = await joue((_n, _s, env, campaign) => {
      campaign.abort()
      return ready(env)
    })
    expect(envois).toBe(0)
    expect(result.verdict).toBe('erreur du lanceur')
  })

  test('annulation à l’échéance : le signal prime sur la réponse valide et le délai', async () => {
    const horloge = spyOn(performance, 'now').mockReturnValue(0)
    try {
      const { result, envois } = await joue((_n, _s, env, campaign) => {
        horloge.mockReturnValue(PROFILE_WAIT.totalMs)
        campaign.abort(new Error('campagne annulée'))
        return ready(env)
      })
      expect(envois).toBe(0)
      expect(result.cause).toBe('profil du harness · campagne annulée')
    } finally {
      horloge.mockRestore()
    }
  })

  const RELANCE = REAL + '# @hôte: relancer-app\n- tapOn: "B"\n'

  test("relancer-app : la nouvelle instance est relue, l'ancienne réponse n'autorise rien", async () => {
    const { result, log } = await joue((n, s, env) => {
      if (s === 's2' && n === 2) return { text: '{"state":"pending"}', isError: false }
      return ready(env, 'kernel', { epoch: s === 's1' ? 7 : 0 })
    }, RELANCE)
    expect(result.verdict).toBe('passé')
    expect(log).toEqual(['launch', 'invoke s1', 'run_flow s1', 'stop', 'launch', 'invoke s2', 'invoke s2', 'run_flow s2', 'stop'])
  })

  test('relancer-app : même famille, même profil temporaire ; changement de famille signalé', async () => {
    const { result, envs } = await joue((_n, s, env) => ready(env, s === 's1' ? 'bash' : 'kernel'), RELANCE)
    expect(result.verdict).toBe('passé')
    expect(envs[0]).toEqual(envs[1])
    expect(result.segments.filter((s) => s.kind === 'profil').at(-1)?.output).toContain('famille bash → kernel')
  })

  test('relancer-app : un profil faux après relance bloque le tour suivant', async () => {
    const { result, log, envois } = await joue((_n, s, env) => (s === 's1' ? ready(env) : (ready(env, 'legacy'), ready(env, 'kernel', { dataDir: env.TERMORCHARNESS_DATA }))), RELANCE)
    expect(envois).toBe(1)
    expect(log.slice(-3)).toEqual(['launch', 'invoke s2', 'stop'])
    expect(result.cause).toMatch(/autre profil du scénario \(legacy\)/)
  })

  test('le harness simulé reste autonome : aucun appel de profil', async () => {
    const { result, log } = await joue(() => { throw new Error('pas de daemon sous mock') }, REAL.replace('Harness       : réel', 'Harness       : simulé'))
    expect(result.verdict).toBe('passé')
    expect(log).toEqual(['launch', 'run_flow s1', 'stop'])
  })

  test('deux scénarios en parallèle ne partagent aucun dossier', async () => {
    const [a, b] = await Promise.all([joue((_n, _s, env) => ready(env)), joue((_n, _s, env) => ready(env, 'bash'))])
    expect([a.result.verdict, b.result.verdict]).toEqual(['passé', 'passé'])
    const dirs = (e: Record<string, string>) => ['INSER_E2E_ROOT', 'INSER_DATA_DIR', 'TERMORCHARNESS_DATA', 'ORCHARNESS_KERNEL_DATA', 'ORCHARNESS_BASH_DATA'].map((k) => e[k])
    const tous = [...dirs(a.envs[0]), ...dirs(b.envs[0])]
    expect(new Set(tous).size).toBe(10)
    for (const d of dirs(a.envs[0]).slice(1)) expect(d.startsWith(`${a.envs[0].INSER_E2E_ROOT}/`)).toBe(true)
  })
})

test('D68 · le moteur d’aperçu vient de la machine, ou rien ne se lance', () => {
  const s = discover().find(s => s.id.startsWith('D68-'))!
  expect(appArgs(s, process.execPath)).toEqual(['--agents', `--preview-engine=${process.execPath}`])
  for (const engine of ['', 'chrome-headless-shell', '/absent/chrome-headless-shell']) {
    expect(() => appArgs(s, engine)).toThrow(/INSER_TEST_CHROME/)
  }
  expect(appArgs({ header: {} }, process.execPath)).toEqual(['--agents'])
})

test('D67 · le serveur MCP du projet note ses démarrages hors du projet', () => {
  const s = discover().find(s => s.id.startsWith('D67-'))!
  expect([s.harness, s.header.projet]).toEqual(['réel', 'mcp'])
  const root = mkdtempSync(join(tmpdir(), 'inser-e2e-D67-'))
  try {
    const repo = seedMcpProject(root)
    expect(JSON.parse(readFileSync(join(repo, '.mcp.json'), 'utf8')).mcpServers.projet.args).toEqual(['./server.py'])
    expect(checkMcpStarts(root, 'aucun')).toContain('aucun')
    expect(() => checkMcpStarts(root, '1')).toThrow('attendu 1')
    const run = Bun.spawnSync(['python3', './server.py'], { cwd: repo, stdin: Buffer.from('{"id":1,"method":"tools/list"}\n') })
    expect(run.stdout.toString()).toContain('mesurer')
    expect(checkMcpStarts(root, '1')).toContain('1')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
