// Inventaire et contrôle des preuves. Ce programme ne lance ni l’application ni un service distant.
import { createHash } from 'node:crypto'
import { lstatSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { discover, REPO } from '../e2e/run'

type Cas = { id: string; cible: string; ticket: string; source: string; attendu: string }
type Ligne = Cas & { etat: string; observation: string; preuve: string }
const dossier = import.meta.dir
const resultats = join(dossier, 'resultats')
const postes = ['Mac', 'Windows', 'Ubuntu']
const apple = ['iPhone', 'iPad']
const android = ['Android-téléphone', 'Android-tablette']
const etats = ['a_jouer', 'reussi', 'echec', 'bloque'] as const
const lire = (f: string) => readFileSync(f, 'utf8')
const deux = (n: number) => String(n).padStart(2, '0')
const cle = (c: Cas) => c.id + '@' + c.cible

function exiger(valeur: unknown, message: string): asserts valeur {
  if (!valeur) throw new Error(message)
}

export function inventorier(racine = REPO) {
  const cas: Cas[] = []
  const empreinte = createHash('sha256')
  const sources = new Map<string, string>()
  function charger(nom: string) {
    if (!sources.has(nom)) {
      const contenu = lire(join(racine, nom))
      sources.set(nom, contenu)
      empreinte.update(JSON.stringify([nom, contenu]))
    }
    return sources.get(nom)!
  }
  const lignes = (nom: string) => charger(nom).split(/\r?\n/)
  const terrain = '.usecase/parcours.md'
  for (const texte of lignes(terrain).filter(l => /^\| [A-Z]+-\d/.test(l))) {
    const [, id, liste, action, resultat, ref] = texte.split('|').map(s => s.trim())
    exiger(/^\w+-\d+$/.test(id) && action && resultat && /^(?:—|\d+)$/.test(ref), 'Cas mal formé ' + id)
    for (const cible of liste.split(', ')) {
      exiger(postes.includes(cible), 'Cible inconnue pour ' + id)
      cas.push({ id, cible, ticket: 'DEV-INS-' + (ref === '—' ? '83' : ref), source: terrain, attendu: action + ' → ' + resultat })
    }
  }
  exiger(cas.length >= 112 && new Set(cas.map(c => c.id)).size >= 60, 'Parcours de référence incomplets')
  const mobile = '.usecase/mobile.md'
  const table = lignes(mobile)
  for (let i = 1; i <= 10; i++) {
    const code = 'MOB-' + deux(i)
    const parents = table.filter(l => l.startsWith('| ' + code + ' | [DEV-INS-'))
    const ticket = parents[0]?.match(/\[(DEV-INS-\d+)\]/)?.[1]
    exiger(parents.length === 1 && ticket, 'Lien mobile absent ou ambigu ' + code)
    const cibles = i === 3 ? apple : i === 4 ? android : [...apple, ...android]
    for (let j = 1; j <= 3; j++) {
      const id = code + '.' + j
      const refs = table.filter(l => l.startsWith('| ' + id + ' | '))
      const attendu = refs[0]?.split('|')[2]?.trim()
      exiger(refs.length === 1 && attendu, 'Critère mobile absent ou ambigu ' + id)
      for (const cible of cibles) cas.push({ id, cible, ticket, source: mobile, attendu })
    }
  }
  const sdd = 'docs/features/parite-agents/'
  const index = lignes(sdd + 'analyse.md')
  for (let i = 1; i <= 48; i++) {
    const n = deux(i)
    const us = 'US' + n
    const refs = index.filter(l => l.startsWith('| [' + us + ' · '))
    const lot = refs[0]?.match(/\]\((\d{3}-[a-z-]+)\/spec\.md#us\d+\)/)?.[1]
    const ticket = refs[0]?.match(/\[(DEV-INS-\d+)\]/)?.[1]
    exiger(refs.length === 1 && lot && ticket, 'Liaison SDD absente ou ambiguë ' + us)
    const fichier = sdd + lot + '/spec.md'
    const spec = lignes(fichier)
    const recette = sdd + lot + '/quickstart.md'
    exiger(charger(recette).includes('id="us' + n + '"'), 'Recette manquante ' + us)
    for (let j = 1; j <= 3; j++) {
      const id = 'AC-' + n + '.' + j
      const lignesAC = spec.filter(l => l.startsWith('| ' + id + ' | '))
      const valeurs = lignesAC[0]?.split('|').slice(2, -1).map(s => s.trim())
      exiger(lignesAC.length === 1 && valeurs?.length === 3 && valeurs.every(Boolean), 'Critère absent ou ambigu ' + id)
      cas.push({ id, cible: us, ticket, source: fichier + '#us' + n, attendu: valeurs.join(' → ') })
    }
    const id = 'SC-' + String(i).padStart(3, '0')
    const sc = spec.filter(l => l.startsWith('**' + id + ' · '))
    const attendu = sc[0]?.split('** — ')[1]
    exiger(sc.length === 1 && attendu, 'Résultat indépendant absent ou ambigu ' + id)
    cas.push({ id, cible: us, ticket, source: recette + '#us' + n, attendu })
  }
  const scenarios = discover(join(racine, 'e2e'))
  const codes = new Set<string>()
  for (const scenario of scenarios) {
    const code = scenario.id.split('-')[0]
    exiger(!codes.has(code), 'Scénario en double ' + code)
    codes.add(code)
    const source = relative(racine, scenario.file).replaceAll('\\', '/')
    charger(source)
    cas.push({ id: 'E2E-' + code, cible: scenario.harness, ticket: 'DEV-INS-83', source, attendu: scenario.title + ' · ' + scenario.expected })
  }
  for (const [prefixe, nombre] of Object.entries({ B: 9, M: 21, D: 7, T: 4, P: 4 })) {
    for (let i = 1; i <= nombre; i++) exiger(codes.has(prefixe + deux(i)), 'Scénario manquant ' + prefixe + deux(i))
  }
  exiger(new Set(cas.map(cle)).size === cas.length, 'Identifiant et cible en double dans le plan')
  return { cas, empreinte: empreinte.update(JSON.stringify(cas)).digest('hex') }
}

type Plan = ReturnType<typeof inventorier>
const identifiant = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}$/
function repertoire(chemin: string) {
  exiger(lstatSync(chemin).isDirectory(), 'Dossier réel attendu, sans lien ' + chemin)
}
function candidatValide(sha: string) {
  exiger(/^[a-f0-9]{64}$/.test(sha), 'Fournir le SHA-256 du manifeste de la candidate, en minuscules')
}

export function ouvrir(plan: Plan, base: string, campagne: string, candidat: string) {
  exiger(identifiant.test(campagne), 'Identifiant de campagne invalide')
  candidatValide(candidat)
  mkdirSync(base, { recursive: true, mode: 0o700 })
  repertoire(base)
  const racine = join(base, campagne)
  // Création exclusive. Une reprise ne doit jamais écraser les premières preuves.
  mkdirSync(racine, { mode: 0o700 })
  mkdirSync(join(racine, 'preuves'), { mode: 0o700 })
  const cas: Ligne[] = plan.cas.map(c => ({ ...c, etat: 'a_jouer', observation: '', preuve: '' }))
  const registre = { candidat, plan: plan.empreinte, cas }
  const fichier = join(racine, 'registre.json')
  writeFileSync(fichier, JSON.stringify(registre, null, 2) + '\n', { flag: 'wx', mode: 0o600 })
  return fichier
}

function objet(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

export function verifier(plan: Plan, base: string, campagne: string, candidat: string) {
  exiger(identifiant.test(campagne), 'Identifiant de campagne invalide')
  candidatValide(candidat)
  const racine = join(base, campagne)
  const preuves = join(racine, 'preuves')
  for (const dir of [base, racine, preuves]) repertoire(dir)
  const fichier = join(racine, 'registre.json')
  exiger(lstatSync(fichier).isFile(), 'Registre ordinaire requis')
  const registre: unknown = JSON.parse(lire(fichier))
  exiger(objet(registre) && registre.candidat === candidat, 'Candidate différente ou registre incorrect')
  exiger(registre.plan === plan.empreinte, 'Sources de recette modifiées, ouvrir une nouvelle campagne')
  exiger(Array.isArray(registre.cas) && registre.cas.length === plan.cas.length && plan.cas.length > 0, 'Nombre de cas incorrect')
  const attendus = new Map(plan.cas.map(c => [cle(c), c]))
  const total = { a_jouer: 0, reussi: 0, echec: 0, bloque: 0 }
  const parCible = new Map<string, typeof total>()
  for (const item of registre.cas) {
    exiger(objet(item) && typeof item.id === 'string' && typeof item.cible === 'string', 'Ligne incorrecte')
    const ref = item.id + '@' + item.cible
    const cas = attendus.get(ref)
    exiger(cas && Object.entries(cas).every(([k, v]) => item[k] === v), 'Cas inconnu, modifié ou en double ' + ref)
    attendus.delete(ref)
    const etat = etats.find(v => item.etat === v)
    exiger(etat && typeof item.observation === 'string' && typeof item.preuve === 'string', 'Résultat incorrect ' + ref)
    if (etat !== 'a_jouer') exiger(item.observation.trim(), 'Observation absente ' + ref)
    if (etat === 'reussi' || item.preuve) {
      exiger(/^[a-zA-Z0-9][\w.-]*\.(md|txt|json)$/.test(item.preuve), 'Nom de preuve invalide ' + ref)
      const chemin = join(preuves, item.preuve)
      const stat = lstatSync(chemin)
      exiger(stat.isFile() && stat.size > 0 && stat.size <= 2_000_000, 'Fichier de preuve incorrect ' + ref)
      const contenu = lire(chemin)
      exiger(contenu.includes(candidat) && contenu.split(/\s+/).includes(ref), 'Référence ou candidate absente de la preuve ' + ref)
    }
    const groupe = item.cible.startsWith('US') ? 'SDD' : item.cible
    const bilan = parCible.get(groupe) ?? { a_jouer: 0, reussi: 0, echec: 0, bloque: 0 }
    bilan[etat]++
    total[etat]++
    parCible.set(groupe, bilan)
  }
  exiger(!attendus.size, 'Cas manquants')
  return { total, parCible: Object.fromEntries(parCible), complet: total.reussi === plan.cas.length }
}

function commande(args: string[]) {
  const [action, campagne, candidat] = args
  const plan = inventorier()
  if (action === 'plan' && args.length === 1) {
    const synthese = new Map<string, number>()
    for (const cas of plan.cas) {
      const section = cas.id.startsWith('E2E-') ? 'E2E ' + cas.cible : cas.id.startsWith('MOB-') ? 'Mobile' :
        cas.id.startsWith('AC-') ? 'AC' : cas.id.startsWith('SC-') ? 'SC' : 'Poste et harness'
      synthese.set(section, (synthese.get(section) ?? 0) + 1)
    }
    console.log(JSON.stringify({ plan: plan.empreinte, total: plan.cas.length, controles: Object.fromEntries(synthese) }, null, 2))
    return 0
  }
  if (args.length !== 3 || !['nouveau', 'verifier'].includes(action)) {
    throw new Error('Usage : bun .usecase/registre.ts plan | nouveau <campagne> <sha256> | verifier <campagne> <sha256>')
  }
  if (action === 'nouveau') {
    console.log(ouvrir(plan, resultats, campagne, candidat))
    return 0
  }
  const bilan = verifier(plan, resultats, campagne, candidat)
  console.log(JSON.stringify(bilan, null, 2))
  return bilan.complet ? 0 : 1
}

if (import.meta.main) {
  try {
    process.exitCode = commande(process.argv.slice(2))
  } catch (e) {
    console.error(e instanceof Error ? e.message : e)
    process.exitCode = 2
  }
}
