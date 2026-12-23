// Tests du lanceur e2e (sans app) : en-têtes, découpage aux actions d'hôte, filtres, verdicts.
//   bun test e2e/run.test.ts
import { afterEach, describe, expect, spyOn, test } from 'bun:test'
import { createHash } from 'node:crypto'
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import {
  BINARY, checkProfilePath, checkProjectFile, observesDisruption, discover, envFor, filterScenarios, harnessPids, parseArgs, parseHeader, parseScenario, parseTestProfile, PROFILE_WAIT, ProfileGate,
  runScenario, seedLanguage, seedProject, splitSegments, verdict, type Scenario,
} from './run'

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
    `
    expect(harnessPids(42, false, processes)).toEqual([43])
    expect(harnessPids(42, true, processes)).toEqual([43, 44, 45])
    expect(harnessPids(71, true, processes)).toEqual([72])
    expect(harnessPids(50, true, processes)).toEqual([])
    expect(harnessPids(61, true, processes)).toEqual([])
    expect(harnessPids(null, true, processes)).toEqual([])
    expect(harnessPids(42, true, '')).toEqual([])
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
      INSER_DATA_DIR: join(premier, 'inser'),
      TERMORCHARNESS_DATA: join(premier, 'harness'),
      ORCHARNESS_KERNEL_DATA: join(premier, 'orcharness'),
      ORCHARNESS_BASH_DATA: join(premier, 'orcharness-bash'),
    })
    expect(envFor({ harness: 'réel' }, premier)).toEqual(réel)
    // Le format simulé reste celui d'avant : pas de racine de garde.
    const { INSER_E2E_ROOT: _racine, ...simulé } = réel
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
  // Deux attentes séparées pour le registre npm : la carte avec l'épingle 0.0.2 (D41), son
  // absence avec un Bash plus récent (D42), marqué échec attendu tant que l'épingle n'avance pas.
  test('registre npm : attente de l’épingle et attente du Bash récent séparées', () => {
    const all = discover()
    const legacy = all.find((s) => s.id.startsWith('D41-'))
    const next = all.find((s) => s.id.startsWith('D42-'))
    expect(legacy?.expected).toBe('doit passer')
    expect(next?.expected).toBe('échec attendu')
    expect(next?.expectedNote).toContain('0.0.2')
    const flow = (s?: Scenario) => readFileSync(s?.file ?? '', 'utf8')
    expect(flow(legacy)).toContain('assertVisible: "registry.npmjs.org:443"')
    expect(flow(next)).not.toContain('registry.npmjs.org:443')
    expect(flow(next)).not.toContain('optional')
    // Sur l'épingle, chaque tour a son dossier personnel : le même magasin du projet aux deux.
    const turns = flow(legacy).split('\n').filter((line) => line.startsWith('- inputText:'))
    expect(turns.map((line) => line.match(/--store-dir \.pnpm-store/g)?.length ?? 0)).toEqual([1, 2])
    // Un seul marqueur, après deux réponses 200.
    expect(flow(next)).toContain('visible: "EXAMPLE-OK-200200"')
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
