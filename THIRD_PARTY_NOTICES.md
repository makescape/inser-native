# Avis de tiers

## T3 Code

Le fil de conversation et le compositeur du mode Agents reprennent le style et la logique de
présentation de T3 Code (https://github.com/pingdotgg/t3code), publié sous licence MIT. Le code
d'origine adapté vivait dans `../inser/src/features/agents/thread/` (React) ; Inser natif le porte
en Rust. La barre latérale du template Studio reprend sa disposition, ses mesures, ses couleurs, ses
icônes d'état pleines et ses règles de rangement (T3 Code 0.1.17). Inser n'est pas affilié à T3 Tools
Inc. ; ni le nom ni le logo de T3 Code ne sont repris.

Fichiers concernés :

- `crates/inser-agents-ui/src/theme.rs` (tokens du fil, l'ancien `thread.css`) ;
- `crates/inser-agents-ui/src/thread/` : `mod.rs`, `view.rs`, `timeline.rs`, `rows_view.rs`,
  `parts.rs`, `composer.rs`, `pending_approval.rs` ;
- `crates/inser-agents-ui/src/widgets/` : `chat_markdown.rs`, `menu.rs`, `copy.rs` ;
- `crates/inser-agents-ui/src/lib.rs` ;
- `crates/inser-agents/src/thread/rows.rs` et `approval.rs` (lignes du fil, approbations) ;
- `crates/inser-agents-shell/src/quick_start.rs` ;
- `crates/inser-agents/src/inbox.rs`, `crates/inser-agents-shell/src/session_list/inbox.rs`,
  `crates/inser-agents-shell/src/project_scope.rs` et `sidebar.rs` (barre latérale de Studio).

```
MIT License

Copyright (c) 2026 T3 Tools Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Dictée

Le programme d'écoute (`crates/inser-voice`) transcrit avec transcribe.cpp et ses liaisons Rust
`transcribe-cpp` (https://github.com/handy-computer/transcribe.cpp, licence MIT), bâties sur ggml
(https://github.com/ggml-org/ggml, licence MIT). Le parcours, les seuils du filtre de silence et les
réglages suivent ceux de T3 Code (licence MIT, ci-dessus).

La liste des modèles, leurs empreintes et leurs mesures (`crates/inser-voice/src/catalog.json`)
viennent de `@handy-computer/models` 0.5.0 (https://github.com/handy-computer/models, licence MIT).
Les règles qui conseillent un modèle (`choice.rs`), les consignes du nettoyage (`cleaning.rs`) et la
façon de dire une réponse à voix haute (`spoken.rs`) reprennent celles de T3 Code.

Les modèles ne sont pas livrés avec Inser : l'utilisateur les télécharge. Convertis par Handy
(`handy-computer/…` sur Hugging Face), ils gardent la licence de leurs auteurs. Le détecteur de
silence Silero VAD 6.2 est sous licence MIT. Selon le catalogue :

- Apache 2.0 : Cohere Transcribe 2, Cohere Transcribe 2 Nano, Cohere Transcribe, Whisper Medium,
  Voxtral Mini 4B Realtime, Qwen3-ASR 0.6B, Cohere Transcribe Arabic, Granite Speech 5.0 470M
  TurboCTC, Granite Speech 4.1 2B, Qwen3-ASR 1.7B, Voxtral Mini 3B, Whisper Small, Breeze-ASR-25,
  Whisper Large v3, Granite Speech 4.0 1B, Granite Speech 4.1 2B NAR, Granite Speech 4.1 2B Plus,
  MOSS Transcribe Diarize, Voxtral Small 24B, Whisper Base, Whisper Base English, Whisper Large v1,
  Whisper Large v2, Whisper Medium English, Whisper Small English, Whisper Tiny, Whisper Tiny
  English ;
- CC BY 4.0 : Canary 180M Flash, Parakeet Ultra, Parakeet TDT 0.6B v3, Parakeet TDT 0.6B v2, Canary
  1B v2, Canary-Qwen 2.5B, Parakeet TDT-CTC 110M, Canary 1B Flash, Parakeet CTC 0.6B, Parakeet CTC
  1.1B, Parakeet Primeline, Parakeet RNN-T 0.6B, Parakeet RNN-T 1.1B, Parakeet TDT-CTC 1.1B,
  Parakeet TDT 1.1B ;
- MIT : GigaAM v3 E2E-CTC, GigaAM v3 E2E-RNN-T, Whisper Large v3 Turbo, GigaAM Multilingual v2
  E2E-RNN-T, GigaAM v3 CTC, GigaAM v3 RNN-T, GigaAM v4 E2E-RNN-T, Moonshine Base, Moonshine
  Streaming Medium, Moonshine Streaming Small, Moonshine Streaming Tiny, Moonshine Tiny ;
- CC BY-SA 4.0 : Orukeet ;
- licence propre au modèle, à lire sur sa page Hugging Face : Parakeet Unified English 0.6B,
  Nemotron Streaming 3.5, Fun-ASR Nano Multilingual, Fun-ASR Nano, MedASR, Parakeet Multitalker
  English, SenseVoice Small, Nemotron Labs Unified ASR 0.6B, Nemotron Speech Streaming English 0.6B.

## Lecture à voix haute

La liste des voix locales, leurs empreintes et leurs options (`crates/inser-voice/src/voices.json`),
les appels aux services en ligne (`service.rs`), le découpage et le repérage des mots (`timing.rs`),
le limiteur (`loudness.rs`) et les fonctions appelées dans audio.cpp (`speech/audiocpp.rs`) reprennent
ceux de T3 Code (licence MIT, ci-dessus).

Rien de ce qui suit n'est livré avec Inser. L'utilisateur le télécharge, Inser en vérifie
l'empreinte, et un programme à part (`inser-speech`) l'ouvre :

- audio.cpp, compilé et publié par T3 Tools (https://github.com/pingdotgg/audio.cpp, version
  `t3-2026.12.19-signed`), licence Apache 2.0. Cette bibliothèque contient eSpeak NG
  (https://github.com/espeak-ng/espeak-ng), sous licence GPL 3.0. Leurs textes sont dans l'archive,
  dépliée à côté de la bibliothèque ;
- les données de prononciation d'eSpeak NG, sous GPL 3.0 ;
- les modèles de voix, convertis pour audio.cpp (surtout `audio-cpp/audio.cpp-gguf` sur Hugging
  Face). Chacun garde la licence de ses auteurs, à lire sur sa page. Sans usage commercial :
  Voxtral 4B, OmniVoice, Gradium Phonon, et pour la recherche seulement Higgs Audio v3 et Breeze
  TTS 2 ;
- le modèle qui repère les mots, tiré de MMS de Meta (`yashsingh1/mms-forced-aligner-gguf`), sous
  licence CC BY-NC 4.0 : sans usage commercial.

## lobe-icons (icônes des fournisseurs d'IA, `assets/llm/`)

Source : https://github.com/lobehub/lobe-icons, paquet `@lobehub/icons-static-svg` 1.106.0 (les
mêmes fichiers que `../inser/src/assets/llm/`). Les logos restent la propriété de leurs marques
respectives ; ils servent uniquement à identifier le fournisseur.

```
MIT License

Copyright (c) 2023 LobeHub

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Material Icon Theme (icônes de fichiers, `assets/file-icons/`)

Source : https://github.com/material-extensions/vscode-material-icon-theme. Licence MIT,
Copyright (c) 2025 Material Extensions ; texte complet dans `assets/file-icons/LICENSE`.

## Visual Studio Code (interface du mode Editor)

Source : https://github.com/microsoft/vscode, révision `002aecd` (1.152.0). Les mesures de la disposition
« Modern UI » sont reprises dans `crates/inser-ui/src/vscode/`. Aucun logo ni nom de Microsoft n'est
repris. Licence MIT, Copyright (c) Microsoft Corporation ; texte complet dans
[`assets/licenses/LICENSE-VSCODE`](assets/licenses/LICENSE-VSCODE).

## Codicons (icônes du mode Editor, `assets/codicons/`)

Source : https://github.com/microsoft/vscode-codicons, révision `43b423c`. Icônes de Microsoft sous
licence Creative Commons Attribution 4.0 International, sans modification ; texte complet dans
[`assets/licenses/LICENSE-CODICONS`](assets/licenses/LICENSE-CODICONS).

## Lucide (icônes de l'interface, via `gpui-kit-assets` 0.12.0)

Source : https://lucide.dev. Licence ISC, Copyright (c) 2026 Lucide Icons and Contributors ;
certaines icônes dérivent de Feather (MIT, Copyright (c) 2013-present Cole Bemis). La liste et
les deux licences se trouvent dans [`assets/licenses/LICENSE-LUCIDE`](assets/licenses/LICENSE-LUCIDE),
copié de `gpui-kit-assets` 0.12.0.

```
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

## Polices Geist et Geist Mono (`assets/fonts/`)

- Geist et Geist Mono, Copyright 2026 The Geist Project Authors
  (https://github.com/vercel/geist-font) : `assets/fonts/Geist-OFL.txt`.
- Provenance : release `v1.9.2` de vercel/geist-font (archive `geist-font-v1.9.2.zip`, SHA-256
  `15f066d58dcb99fb10014a49913009fdaf41e464cfb8851a44b44e593c95d3d8`), fichiers statiques
  `Geist/ttf/Geist-{Regular,Medium,SemiBold,Bold}.ttf` et
  `GeistMono/ttf/GeistMono-{Regular,Medium,SemiBold,Bold}.ttf`, version de police 1.900
  (`usWeightClass` 400, 500, 600, 700), et `OFL.txt`.

Publiées sous SIL Open Font License 1.1 ; embarquées sans modification, hors macOS seulement
(sous macOS, Inser emploie la police et la mono système).

## Jetons typographiques d'Agent Orchestrator

Les tailles, interlignes et graisses de `crates/inser-ui/src/typography.rs` reprennent les valeurs
d'Agent Orchestrator (https://github.com/OrchestratorInc/agent-orchestrator, Apache License 2.0,
`frontend/src/styles/tokens.css`, `frontend/src/renderer/styles.css`). Aucun code n'en est copié.

## Bibliothèques Rust sous licence Apache 2.0

| Composant | Crates | Copyright | Source |
|---|---|---|---|
| gpui-kit, gpui-component, gpui-base | `gpui-kit` 0.12.0, `gpui-component` 0.12.0, `gpui-base` 0.12.0, `gpui-kit-assets` 0.12.0 | Longbridge | https://github.com/longbridge/gpui-kit |
| GPUI | `gpui-pre` 0.3.15 (instantané de Zed), `gpui-fast` 0.1.20 | Copyright 2022 - 2025 Zed Industries, Inc. / Copyright 2026 Longbridge. (`gpui-fast`) | https://github.com/zed-industries/zed, https://github.com/longbridge/gpui-fast |
| alacritty_terminal | `alacritty_terminal` 0.26.0 | Copyright 2020 The Alacritty Project | https://github.com/alacritty/alacritty |

Chacun est distribué sous la [licence Apache, version 2.0](https://www.apache.org/licenses/LICENSE-2.0).
Le fichier [`assets/licenses/LICENSE-APACHE`](assets/licenses/LICENSE-APACHE) reprend le texte fourni
par `alacritty_terminal` 0.26.0. Les autres dépendances Rust (voir `Cargo.lock`) gardent leur propre licence,
indiquée dans leur `Cargo.toml`.

## cargo-crush (tools/cargo-crush)

Copie modifiée (portage Windows, voir `tools/cargo-crush/WINDOWS.md`) de
[cargo-crush](https://gitlab.com/akanoa-test/cargo-crush) 0.2.0, sous licence MIT OR Apache-2.0 :
licences dans `tools/cargo-crush/LICENSE-MIT` et `tools/cargo-crush/LICENSE-APACHE`. Outil de
développement, non embarqué dans `inser.exe`.
