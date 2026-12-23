<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">Rust puro. Rápido y limpio.</h1>

<p align="center">Una aplicación nativa de Windows para Codex, Claude Code y herramientas ACP con tus cuentas habituales.</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>Descargar</strong></a>&ensp;
  <a href="#primeros-pasos"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Guía</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Rendimiento</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <strong>Español</strong> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Arco con proyectos, una conversación de Codex, código Rust y el selector de modelos">
</picture>

**Escritorio nativo**　La interfaz de Windows y el núcleo de sesiones están escritos en Rust y comparten un proceso. CPUI dibuja la ventana principal. Abre el navegador con el icono del globo en la barra lateral o con `Ctrl+Shift+L`. WebView2 se inicia al visitar la primera página. Al visitar un sitio por primera vez, elige el navegador predeterminado o el integrado y guarda la elección si quieres. Haz clic derecho para cambiarla una vez u olvidarla.

**Desplazamiento fluido**　Arco muestra los mensajes recientes y carga el historial anterior bajo demanda. [Rendimiento](../../README.md#性能实测)

**Tus mensajes intactos**　Arco respeta la configuración del agente y no añade instrucciones ocultas, herramientas ni servidores MCP. Puedes revisar y editar el contexto antes de autorizar su transferencia.

## Primeros pasos

Inicia sesión en Codex, Claude Code o una herramienta ACP compatible desde la terminal. Añade tu repositorio a Arco y abre una conversación. Pulsa <kbd>Ctrl</kbd> + <kbd>K</kbd> para buscar mensajes.

### Cambiar de modelo

En la versión de desarrollo 1.1.0, pulsa el nombre del modelo bajo el cuadro de texto o escribe `@` para buscarlo. Comprueba la herramienta y la cuenta antes de enviar. Las siguientes preguntas irán al modelo elegido. Si hay una tarea en curso, el cambio espera a que terminen el trabajo y las aprobaciones pendientes.

Antes de cambiar de herramienta puedes revisar y editar el historial seleccionado. Tu mensaje se envía por separado. Transferir datos entre cuentas requiere permiso explícito. Al volver, Arco recupera la sesión original cuando es posible. Si la entrega es incierta, consulta el historial antes de reenviar.

El panel de uso separa datos registrados, estimaciones y reservas. El presupuesto permite pausar nuevos envíos en conversaciones gestionadas. No limita el consumo de una solicitud en curso. Consulta las funciones públicas en la página de versiones.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="Revisa la respuesta junto al diff de Git">
</picture>

## Instalación

Descarga la [versión para Windows x64](https://github.com/PPBOND/arco/releases/latest). Usa `*-setup.exe` para instalar Arco para el usuario actual o ejecuta `*-windows-x64.exe` directamente. Comprueba el archivo con `SHA256SUMS.txt`. Los binarios no tienen firma Authenticode de Windows.

## Agentes compatibles

Arco inicia directamente la interfaz CLI oficial de cada agente conservando tu configuración y sesión actuales:

| Agente | Protocolo | Qué se conserva |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, hooks, skills, plugins, MCP, sesión iniciada |
| **Codex** | `codex app-server` | `config.toml`, acceso ChatGPT / API, proveedores propios, MCP |
| **Pi** | `pi --mode rpc` | Tu propia puerta de enlace de modelos con dirección y clave, sesiones de los proveedores, extensiones, comandos con barra |
| **19 agentes ACP integrados** | ACP oficial (`acp` / `--acp` / `--profile acp`) y adaptadores ACP comunitarios (`amp-acp`) | Herramientas nativas, ajustes y autenticación de cada agente |
| **ACP personalizado** | Cualquier comando stdio ACP | Añadido en **Ajustes → Harness** |

<details>
<summary><strong>19 agentes ACP integrados</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Interfaz nativa de Windows.** CPUI dibuja la ventana de escritorio. El núcleo en Rust sirve la interfaz web a los navegadores vinculados.
- **Una barra lateral para todo.** Explora sesiones locales de Arco, apps oficiales y CLIs, busca en inglés y CJK, y salta directo a sesiones secundarias lanzadas por otro agente (como Claude Code ejecutando `codex exec`).
- **Acceso remoto privado.** Empareja un teléfono o navegador mediante Tailscale Serve, tu propio proxy inverso HTTPS o la red local, aprueba permisos desde cualquier lugar e interviene en turnos activos.

<details>
<summary><strong>Interfaz del navegador</strong></summary>

**10 temas integrados y personalizados**

![Ajustes de apariencia mostrando los 10 temas integrados](../images/es/themes.webp)

#### Registro sin procesar y línea de comandos

![Panel de registro sin procesar junto a un hilo de Codex](../images/es/raw-log.webp)

#### Aprobación de permisos y tema Papel cálido

![Solicitud de permiso de Devin en el tema claro Papel cálido](../images/es/permission.webp)

#### Sesión secundaria vinculada

![Hilo de Claude Code inspeccionando una sesión secundaria de Codex](../images/es/linked-child.webp)

#### Aprobación remota desde el móvil

<p align="center">
  <img src="../images/es/phone.webp" width="300" alt="Diseño móvil mostrando opciones interactivas de respuesta">
</p>

</details>

### Servidor sin interfaz gráfica

Ejecuta el mismo núcleo sin ventana y abre la UI en tu navegador:

```sh
arco serve --open
```

Utilidades: `arco agents`, `arco threads`, `arco show <thread-id>` y `arco probe`. Asegúrate de tener instalado e iniciado sesión en al menos un agente compatible.

## Compilar desde el código fuente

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
<summary>CI · Compilar desde el código fuente</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## Documentación

- [Acceso remoto](../remote.md) — Tailscale Serve, proxy inverso HTTPS propio, red local y límites de emparejamiento
- [Arquitectura](../ARCHITECTURE.md) — Diseño del núcleo, almacenamiento y pruebas de limpieza (en inglés)
- [API WebSocket / RPC](../API.md) — Contrato de comunicación con la interfaz (en inglés)
- [Compilación y empaquetado de escritorio](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [Política de seguridad](../../SECURITY.md) — Límites de datos, enmascarado y reporte de vulnerabilidades (en inglés)
- [Notas sobre Antigravity](../agents/antigravity.md) y [lista de verificación](../ACCEPTANCE.md) (en inglés)

## Agradecimientos

- [CPUI](https://github.com/DEEIX-AI/cpui) — Biblioteca de interfaz en Rust que dibuja el escritorio nativo de Windows. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — referencia de diseño UX/UI y componentes visuales bajo licencia MIT listados en [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md).
- [Agent Client Protocol](https://agentclientprotocol.com) — protocolo cliente común sobre stdio para múltiples agentes.
- [LINUX DO](https://linux.do/)

## Licencia

[MIT](../../LICENSE)
