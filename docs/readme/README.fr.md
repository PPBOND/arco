<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">Rust pur. Rapide et épuré.</h1>

<p align="center">Un espace de travail Windows natif pour Codex, Claude Code et les outils ACP, avec vos comptes habituels.</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>Télécharger</strong></a>&ensp;
  <a href="#démarrage"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Guide</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Performances</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <a href="README.es.md">Español</a> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <strong>Français</strong>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Projets, conversation Codex, code Rust et sélecteur de modèle dans Arco">
</picture>

**Bureau natif**　L’interface Windows et le cœur de gestion des sessions sont écrits en Rust et partagent le même processus. CPUI dessine la fenêtre principale. Cliquez sur le globe dans la barre latérale ou appuyez sur `Ctrl+Shift+L` pour ouvrir le navigateur. WebView2 démarre à la première navigation. À la première visite, choisissez le navigateur par défaut ou intégré et mémorisez ce choix par site. Un clic droit permet de le modifier ponctuellement ou de l’oublier.

**Défilement fluide**　Arco affiche les messages récents en premier et charge l’historique à la demande. [Performances](../../README.md#性能实测)

**Messages préservés**　Arco conserve la configuration de votre outil et n’ajoute aucune consigne cachée, aucun outil ni serveur MCP. Vous pouvez modifier et approuver le contexte transmis à un autre outil.

## Démarrage

Connectez-vous à Codex, Claude Code ou à un outil ACP compatible dans le terminal. Ajoutez votre dépôt à Arco et ouvrez une conversation existante. Utilisez <kbd>Ctrl</kbd> + <kbd>K</kbd> pour rechercher un message.

### Changer de modèle

Dans la version de développement 1.1.0, cliquez sur le nom du modèle sous le champ de saisie ou tapez `@` pour lancer la recherche. Vérifiez l’outil et le compte avant l’envoi. Les questions suivantes vont au modèle choisi. Le changement attend la fin du travail et des validations en cours.

Avant de changer d’outil, vous pouvez relire et modifier l’historique sélectionné. Votre message reste séparé. Le transfert entre deux comptes nécessite une autorisation explicite. Au retour, Arco reprend si possible la session d’origine. En cas de doute sur la livraison, vérifiez l’historique avant de renvoyer le message.

Le panneau de consommation distingue les mesures, les estimations et les réserves. Les budgets peuvent suspendre les prochains envois dans les conversations gérées, sans plafonner une requête en cours. Consultez la page des versions pour les fonctionnalités publiées.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="Comparer la réponse aux modifications Git">
</picture>

## Installation

Téléchargez la [version Windows x64](https://github.com/PPBOND/arco/releases/latest). Utilisez `*-setup.exe` pour installer Arco pour le compte actuel ou lancez directement `*-windows-x64.exe`. Vérifiez le fichier avec `SHA256SUMS.txt`. Les exécutables ne portent pas de signature Windows Authenticode.

## Agents pris en charge

Arco lance directement l’interface CLI officielle de chaque agent tout en conservant votre configuration et votre session :

| Agent | Protocole | Ce qui reste actif |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, hooks, skills, extensions, MCP, connexion |
| **Codex** | `codex app-server` | `config.toml`, compte ChatGPT / API, fournisseurs personnalisés, MCP |
| **Pi** | `pi --mode rpc` | Votre propre passerelle de modèles par adresse et clé, connexions aux fournisseurs, extensions, commandes slash |
| **19 agents ACP intégrés** | ACP officiel (`acp` / `--acp` / `--profile acp`) et adaptateurs ACP communautaires (`amp-acp`) | Outils, réglages et authentification propres à chaque agent |
| **ACP personnalisé** | Toute commande ACP stdio | Ajoutée dans **Paramètres → Harness** |

<details>
<summary><strong>19 agents ACP intégrés</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Interface native de Windows.** CPUI dessine la fenêtre de bureau. Le cœur Rust fournit l’interface web aux navigateurs associés.
- **Une barre latérale unifiée.** Parcourez les sessions locales issues d’Arco, des apps officielles et des CLI, recherchez en anglais et CJC, et ouvrez directement les sous-sessions liées (par exemple quand Claude Code lance `codex exec`).
- **Accès distant privé.** Associez un téléphone ou un navigateur via Tailscale Serve, votre propre proxy inverse HTTPS ou le réseau local, approuvez des actions à distance et intervenez en cours de tour.

<details>
<summary><strong>Interface web</strong></summary>

**10 thèmes intégrés et personnalisés**

![Réglages d’apparence présentant les 10 thèmes intégrés](../images/fr/themes.webp)

#### Journal brut et ligne de commande

![Panneau de journal brut à côté d’un fil Codex](../images/fr/raw-log.webp)

#### Demande d’autorisation et thème Papier chaud

![Demande d’autorisation Devin avec le thème clair Papier chaud](../images/fr/permission.webp)

#### Sous-session liée

![Fil Claude Code inspectant une sous-session Codex](../images/fr/linked-child.webp)

#### Approbation à distance sur mobile

<p align="center">
  <img src="../images/fr/phone.webp" width="300" alt="Interface mobile affichant des choix interactifs">
</p>

</details>

### Serveur sans interface

Lancez le même cœur sans fenêtre bureau et ouvrez l’UI dans votre navigateur :

```sh
arco serve --open
```

Commandes utiles : `arco agents`, `arco threads`, `arco show <thread-id>` et `arco probe`. Assurez-vous qu’au moins un agent compatible est installé et connecté sur votre machine.

## Compiler depuis les sources

[Windows x64 · CPUI](../../apps/windows-cpui/README.md#build-from-source) · Rust 1.100+ · Node.js 24 · pnpm 10 · Git

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop
```

[CLI](../../crates/arco-cli) · Rust 1.100+

```sh
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

<details>
<summary>CI · Compiler depuis les sources</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## Documentation

- [Accès distant](../remote.md) — Tailscale Serve, proxy inverse HTTPS personnel, réseau local et règles d’association
- [Architecture](../ARCHITECTURE.md) — Conception du cœur, stockage et tests de propreté (en anglais)
- [API WebSocket / RPC](../API.md) — Contrat d’interface (en anglais)
- [Compilation et distribution de l’application](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [Politique de sécurité](../../SECURITY.md) — Frontières des données, masquage et signalement de failles (en anglais)
- [Notes Antigravity](../agents/antigravity.md) & [liste de validation](../ACCEPTANCE.md) (en anglais)

## Remerciements

- [CPUI](https://github.com/DEEIX-AI/cpui) — Bibliothèque Rust utilisée pour le rendu natif de l’interface Windows. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — référence UI/UX et composants de présentation sous licence MIT listés dans [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md).
- [Agent Client Protocol](https://agentclientprotocol.com) — protocole client unifié sur stdio entre agents de code.
- [LINUX DO](https://linux.do/)

## Licence

[MIT](../../LICENSE)
