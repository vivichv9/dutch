# Dutch

> Терминальный CLI-агент для кодинга на Rust: single-режим, мультиагентный
> оркестратор, TUI, macOS Seatbelt sandbox, Project Trust и обязательный JSONL
> аудит.

Dutch — MVP кодингового агента, который работает в терминале macOS. Проект
реализуется по [TZ-0001](docs/TZ-0001.md) — исполняемой спецификации с восемью
последовательными вехами M0–M7.

## Статус

| Веха | Содержание | Статус |
| :--- | :--- | :--- |
| M0 | Инфраструктура: workspace, линты, pre-commit, GitLab CI/SAST | выполнена |
| M1 | Протокол, конфиги, Project Trust, `AGENTS.md`, скиллы | выполнена |
| M2 | LLM Gateway и кастомные HTTP-заголовки | выполнена |
| M3 | Тулы, PreToolUse-хуки, macOS Seatbelt, `PassThroughGuard`, JSONL аудит | выполнена |
| M4 | MCP Hub (stdio, Streamable HTTP, SSE) и Trusted Registry | выполнена |
| M5 | Сжатие контекста и опциональная векторная память | выполнена |
| M6 | Ядро Single Mode и мультиагентный оркестратор | выполнена |
| **M7** | TUI, CLI и сквозная приёмка MVP | **выполнена** |

## Архитектура

Cargo workspace из 15 крейтов. Внутренний граф зависимостей строго ациклический:
`dutch-protocol` не зависит ни от одного внутреннего крейта, а `dutch-cli` —
единственный бинарный крейт, связывающий остальные модули.

| Крейт | Назначение |
| :--- | :--- |
| `dutch-protocol` | SQ/EQ-типы, JSON-RPC 2.0 DTO, идентификаторы (0 I/O-зависимостей) |
| `dutch-config` | Global/Local TOML merge, Project Trust, CLI/runtime config |
| `dutch-skills` | Иерархия `AGENTS.md` + загрузчик `SKILL.md` |
| `dutch-gateway` | Единый LLM Gateway, `ModelCatalog`, `HeaderResolver` |
| `dutch-prompt-guard` | `PromptGuardMiddleware` + MVP `PassThroughGuard` |
| `dutch-audit` | Append-only JSONL аудит + `RedactionFilter` |
| `dutch-policy` | 4 режима разрешений + PreToolUse/PostToolUse-хуки |
| `dutch-sandbox` | `SandboxBackend` + `MacOsSeatbeltSandbox` |
| `dutch-mcp` | MCP stdio / Streamable HTTP / SSE + Trusted Registry |
| `dutch-tools` | `ToolRegistry`, `ToolDispatcher`, встроенные инструменты |
| `dutch-memory` | `ContextCompactor` (всегда) + `VectorMemoryPort` (опционально) |
| `dutch-core` | `TurnEngine`, `SubagentPool`, Budget/Cancel |
| `dutch-orchestrator` | `TaskDag`, write-scope barrier, `ModelRouter` |
| `dutch-tui` | TUI на ratatui + crossterm поверх SQ/EQ |
| `dutch-cli` | Точка входа: clap, TUI bootstrap, `exec` |

Подробные правила для агентов — в [AGENTS.md](AGENTS.md).

## Требования

- macOS 14+ на Apple Silicon (`aarch64-apple-darwin`) или Intel
  (`x86_64-apple-darwin`).
- Xcode Command Line Tools.
- Актуальный stable Rust через `rustup` (канал и компоненты задаются в
  [`rust-toolchain.toml`](rust-toolchain.toml)).
- Git.

## Установка

### 1. Установите Rust

```bash
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version
cargo --version
```

### 2. Соберите и установите бинарник

```bash
git clone git@gitlab.com:vivichv91/dutch.git
cd dutch
cargo install --path crates/dutch-cli --locked
dutch --version
```

Альтернатива без установки в `$PATH`:

```bash
cargo build --release --locked -p dutch-cli
./target/release/dutch --version
```

### 3. Минимальный конфиг

Создайте `~/.config/dutch/config.toml`:

```toml
agents_md_max_bytes = 32768

[execution]
mode = "normal"           # normal | plan | auto | skip_permission
default_runtime = "single" # single | orchestrator
model = "gateway/coder-pro"
max_parallel_subagents = 4
max_recursion_depth = 2
# max_turns = 32  # Необязательный предел числа запросов модели за один ход.
# token_budget = 200000  # Необязательно. По умолчанию расход токенов за сессию не ограничен.

[gateway]
base_url = "https://api.openai.com/v1"
api_key = "env:OPENAI_API_KEY"
timeout_secs = 120
max_retries = 3

[gateway.headers]
X-Client-Name = "dutch"

[gateway.model_headers."gpt-4.1"]
X-Client-Feature = "dutch-mvp"

[[gateway.catalog]]
id = "gateway/coder-pro"
provider = "openai"
context_window = 128000
tiers = ["coding"]
cost_class = "medium"

[memory.compaction]
enabled = true
trigger_ratio = 0.80
keep_recent_turns = 4
strategy = "auto"          # auto | local_summary
compaction_model = "gateway/fast-mini"  # опционально, для /responses/compact

[memory.vector]
enabled = false
backend = "none"           # none | lancedb | qdrant
embedding_model = "gateway/text-embedding-3-small"
top_k = 8

# [memory.vector.lancedb]
# path = "~/.local/share/dutch/memory.lance"

# [memory.vector.qdrant]
# url = "https://qdrant.internal:6333"
# collection = "dutch_knowledge"
# api_key = "env:QDRANT_API_KEY"
```

Схема конфигурации реализована в `dutch-config`; неизвестные поля отклоняются,
а семантика проверяется при загрузке.

Экспортируйте ключ:

```bash
export OPENAI_API_KEY="sk-..."
```

Проектный конфиг кладётся в `.dutch/config.toml`. Он **не может** переопределить
`execution_mode = "skip_permission"`, `gateway.base_url`, `gateway.redact_headers`,
авторизационные `gateway.headers` и глобальные deny-хуки.

### Project Trust

Локальные скиллы, MCP-серверы и хуки загружаются только из доверенных
каталогов. Реестр хранится в `~/.config/dutch/trusted_projects.toml`:

```toml
version = 1

[[projects]]
path = "/absolute/path/to/repo"
```

Пути канонизируются при загрузке; относительные пути отклоняются. Каталог без
записи в реестре считается `ProjectTrustState::Untrusted`.

### `AGENTS.md` и скиллы

Инструкции склеиваются в порядке приоритета:

```text
~/.config/dutch/AGENTS.md  →  <repo>/AGENTS.md  →  .../AGENTS.md  →  <cwd>/AGENTS.md
```

В каждом каталоге `AGENTS.override.md` перекрывает `AGENTS.md`. Суммарный бюджет
задается `agents_md_max_bytes` (по умолчанию 32768); при превышении генерируется
детерминированное предупреждение, а более поздние слои усекаются или пропускаются.

Скиллы лежат в `~/.config/dutch/skills/<name>/SKILL.md` и
`.dutch/skills/<name>/SKILL.md` (локальные — только в доверенном проекте).
`SKILL.md` начинается с YAML frontmatter:

```markdown
---
name: rust-workspace-migration
description: Миграция Rust-проекта на Cargo workspace
triggers:
  - cargo
  - workspace
---

## Шаги
1. ...
```

`SkillLoader::list_descriptors()` возвращает компактный индекс, а
`SkillLoader::load_full_body(id)` подгружает полное тело только по запросу.

## LLM Gateway

Все запросы к моделям идут через `dutch-gateway`. Кастомные HTTP-заголовки
сливаются в порядке возрастания приоритета:

```text
[gateway.headers] → [gateway.providers.<provider>.headers] → [gateway.model_headers."<model>"]
```

Значения с префиксом `env:` берутся из окружения до отправки запроса;
отсутствующая переменная — структурная ошибка конфигурации. Имена и значения
заголовков валидируются через `http::header::HeaderName`/`HeaderValue`
(защита от CRLF), а заголовки из `redact_headers` маскируются строкой
`[REDACTED]` в `Debug`/`Display`.

`LlmGatewayClient` реализует:

- SSE-стриминг chat completions и tool calling;
- экспоненциальный backoff при `429`/`5xx`;
- `compact()` для `/responses/compact`;
- `embed()` для `/embeddings`;
- `ModelCatalog` из `[[gateway.catalog]]`.

Интеграционные тесты используют локальный `MockGatewayServer` на `wiremock`
и проверяют точные заголовки, стриминг, retry и ошибки без доступа в интернет.

## Тулы, политика и аудит

`dutch-tools` реализует `ToolRegistry` и `ToolDispatcher`. Встроенные
инструменты:

| Инструмент | Назначение |
| :--- | :--- |
| `read_file` | Чтение файла с `offset`/`limit`, путь внутри workspace |
| `list_dir` | Листинг каталога |
| `grep_search` | Поиск по регулярному выражению (`ignore` + `globset`) |
| `apply_patch` | Патчи `*** Begin Patch … *** End Patch` с проверкой canonical path |
| `shell_exec` | `/bin/sh -c` внутри `MacOsSeatbeltSandbox`, process group kill при timeout |
| `load_skill` | Загрузка тела скилла через `SkillLoader` |

`ToolDispatcher` прогоняет каждый вызов через конвейер безопасности:

```text
PermissionPolicy (Normal / Plan / Auto / SkipPermission)
  → PreToolUse hooks (glob/regex, внешние скрипты, timeout → Deny)
  → исполнение инструмента
  → PromptGuardMiddleware (PassThroughGuard)
  → PostToolUse hooks
  → AuditLogger (append-only JSONL, redaction)
```

- `plan` жёстко запрещает все write/exec, `normal` требует approval,
  `auto` и `skip_permission` разрешают.
- Хуки получают JSON на stdin и отвечают JSON на stdout; некорректный вывод,
  ненулевой exit code или превышение `timeout_ms` дают `Deny` (fail-closed),
  первый `Deny` останавливает конвейер. `MutateArgs` подменяет аргументы.
- `PassThroughGuard` в MVP пропускает всё, но middleware уже встроен в
  диспетчер.
- `dutch-audit` пишет append-only JSONL в
  `~/.local/share/dutch/audit/<date>_<session_id>.jsonl` и маскирует
  API-ключи, `Bearer`-токены, `password=`/`api_key=` и заголовки из
  `redact_headers` строкой `[REDACTED]`.

`dutch-sandbox` генерирует Seatbelt-профили для `/usr/bin/sandbox-exec`:
`ReadOnly` запрещает все записи, `WorkspaceWrite` разрешает запись только в
canonical workspace и запрещает запись в `.git/hooks`, `~/.ssh`,
`~/.config/dutch` и сеть. На Linux/Windows возвращается
`SandboxError::UnsupportedPlatform` (Post-MVP: Landlock/seccomp, AppContainer).

## MCP Hub

`dutch-mcp` реализует клиент Model Context Protocol с тремя транспортами:

| Транспорт | Механика | Изоляция |
| :--- | :--- | :--- |
| `stdio` | дочерний процесс, JSON-RPC по stdin/stdout | `MacOsSeatbeltSandbox`, очистка окружения, SHA-256 |
| `streamable_http` | POST на единый endpoint, JSON или SSE-ответ, `Mcp-Session-Id` | allowlist origin, HTTPS для не-localhost |
| `sse` | GET-поток событий + POST на endpoint, reconnect | allowlist origin, таймауты |

Серверы описываются в `~/.config/dutch/mcp.toml` и `.dutch/mcp.toml`:

```toml
[mcp.trust]
trusted_only = true
allowed_http_origins = ["https://mcp.corp.internal", "http://127.0.0.1:8787"]
require_sha256_for_project_stdio = true
allowed_server_ids = ["docs_search", "repo_db_ro"]

[mcp.servers.docs_search]
transport = "streamable_http"
url = "https://mcp.corp.internal/mcp"
headers = { Authorization = "env:DOCS_TOKEN" }
allowed_tools = ["search_docs"]

[mcp.servers.repo_db_ro]
transport = "stdio"
command = "/usr/local/bin/mcp-sqlite"
args = ["--readonly"]
sha256 = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
sandbox_profile = "read_only"
```

Правила:

- Локальный `.dutch/mcp.toml` загружается только при
  `ProjectTrustState::Trusted`; он не может переопределить `[mcp.trust]` или
  перекрыть глобальный server id.
- `TrustedMcpPolicy` до запуска процессов проверяет allowlist id, allowlist
  HTTP origin, обязательный SHA-256 для локальных stdio-серверов и
  `env:`-переменные.
- Инструменты регистрируются как `mcp__<server_id>__<tool_name>` и проходят
  тот же конвейер: policy → PreToolUse → guard → PostToolUse → audit.
- `annotations.readOnlyHint = true` даёт `ToolKind::Read` (доступен в Plan),
  иначе `ToolKind::Execute`.

## Сжатие контекста и векторная память

`ContextCompactor` включён всегда и следит за заполнением окна модели:

- автоматический триггер при `memory.compaction.trigger_ratio` (по умолчанию
  `0.80`) и ручной вызов `/compact`;
- стратегия `auto`: сначала `gateway.compact()` (`/responses/compact`), при
  ошибке или отсутствии модели — локальная структурированная суммаризация;
- локальный checkpoint сохраняет цель, изменённые файлы, решения, оставшиеся
  шаги и известные ошибки сборки;
- инвариант: system prompt, слои `AGENTS.md` и последние
  `keep_recent_turns` (по умолчанию 4) никогда не удаляются; компакция не
  увеличивает число токенов.

Векторная память по умолчанию выключена (`enabled = false`): агент не создаёт
индексов и не делает сетевых запросов. При включении выбирается один из
адаптеров `VectorMemoryPort`:

| Адаптер | Хранение | Изоляция |
| :--- | :--- | :--- |
| `lancedb` | локальный индекс в `~/.local/share/dutch/memory.lance` | `workspace_hash` |
| `qdrant` | удалённый Qdrant REST API | `workspace_hash` в payload/filter |

Текст встраивается через `dutch-gateway::embed()` с моделью
`memory.vector.embedding_model`. Ключ API Qdrant поддерживает префикс `env:`.

В MVP `lancedb` — встроенный dependency-free flat-индекс с контрактом каталога
`memory.lance`; нативный движок LanceDB подключается Post-MVP без изменения
порта `VectorMemoryPort`.

## Ядро Single Mode и оркестратор

`dutch-core` реализует асинхронный цикл SQ/EQ:

- сборка контекста: system prompt → `AGENTS.md` → Skill Index → история;
- стриминг ответа через `ChatGateway` и эмиссия `AgentEvent`;
- `tool_calls` отправляются в `ToolDispatcher` (policy → PreToolUse → guard →
  PostToolUse → audit);
- `ContextCompactor` срабатывает по `trigger_ratio` и по ручному вызову;
- `execution.max_turns` по умолчанию не ограничен. Положительное значение ограничивает число запросов модели на одну задачу;
- в Auto исправимые ошибки инструмента возвращаются модели. Ошибка транспорта шлюза или MCP завершает ход с указанием причины;
- защита от цикла завершает ход после трёх последовательных повторов одной и той же последовательности вызовов и результатов (от одного до четырёх запросов модели в цикле);
- отмена через `CancellationToken`.

`SubagentPool` добавляет:

- семафор `max_parallel_subagents` (по умолчанию 4);
- `max_recursion_depth` (по умолчанию 2) и `max_turns`/`token_budget`;
- монотонное сужение прав: `Plan < Normal < Auto < SkipPermission`;
- иерархическую отмену: cancellation root-токена останавливает субагентов
  менее чем за 500 мс.

`dutch-orchestrator` реализует режим `--runtime orchestrator`:

- `TaskDag` проверяет ацикличность (топологическая сортировка) и добавляет
  рёбра между задачами с пересекающимися `write_scope`;
- `TaskDag::levels()` возвращает уровни независимых задач;
- `ModelRouter` выбирает модель из `ModelCatalog` по `TaskKind`,
  `ComplexityTier`, размеру контекста и подсказке, сохраняя
  `routing_rationale`;
- `Orchestrator::run` параллельно исполняет независимые задачи уровня и
  агрегирует результаты.

## TUI и CLI

Бинарник `dutch` собирается из исходников:

```bash
cargo install --path crates/dutch-cli --locked
dutch --version
```

Флаги:

```text
--runtime <single|orchestrator>   режим исполнения
--orchestrator                    алиас orchestrator
--mode <normal|plan|auto>         режим разрешений
--dangerously-skip-permissions    Skip Permission (только CLI)
--model <id>                      модель из каталога
--trust                           доверять текущему проекту
exec --json "<prompt>"            headless-запуск
```

TUI построен на ratatui 0.30 + crossterm:

- статусная строка: Runtime, Model, Mode, Context %, Memory;
- потоковый Markdown/код, инлайн unified diff и approval-оверлей;
- панель дерева субагентов в режиме Orchestrator;
- panic-hook восстанавливает raw mode и alternate screen;
- слэш-команды: `/help`, `/mode`, `/model`, `/compact`, `/dag`, `/mcp`,
  `/skills`, `/agents-md`, `/audit`, `/quit`; при вводе `/` появляется список
  команд, который фильтруется по префиксу: `↑`/`↓` выбирают вариант,
  `Tab`/`Enter` дополняют команду, `Esc` закрывает список;
- `/model` показывает каталог доступных моделей из `gateway.catalog`:
  `↑`/`↓` выбирают модель, `Enter` применяет её, `Tab` подставляет id;
- `/model` и `/mode` сохраняют историю диалога и расход токенов. Если ход ещё выполняется,
  переключение применяется после его завершения, в порядке ввода команд;
- `/usage` показывает оценку размера контекста и окно модели, расход токенов по данным шлюза,
  бюджет сессии и число вызовов модели и инструментов;
- в окне подтверждения `y` разрешает показанный вызов один раз, а `n` или `Esc` отклоняет его;
- `Esc` закрывает только диалоги (approval, список команд/моделей) и не
  завершает агент; выход — `Ctrl+C`, `Ctrl+D` или `/quit` (`/exit`);
- поле ввода выделено ненавязчивым тёмным фоном и левой cyan-границей;
- во время выполнения задачи показывается `Working (Ns)` с анимированным
  спиннером;
- вывод тулзы отображается аккуратным подблоком: первые 5 строк и `N more`,
  если строк больше;
- transcript автоматически следует за последним выводом. Историю можно прокручивать стрелками `↑`/`↓`,
  колесом мыши или двумя пальцами на тачпаде над областью переписки.

`dutch exec --json` возвращает JSON с `runtime`, `mode`, `model`, `text` и
`events` (single) либо `tasks` и `routing` (orchestrator).

В Normal-режиме headless-вызов write/exec-инструмента завершается ошибкой
`approval_required`; для CI используйте `--mode auto`.

## Разработка

### Инструменты

```bash
cargo install cargo-deny cargo-nextest cargo-audit --locked

# pre-commit и gitleaks
brew install pre-commit gitleaks
# или: pipx install pre-commit && brew install gitleaks

pre-commit install
```

> Если локально установлен Rust старше 1.91/1.95, свежие `cargo-nextest` и
> `cargo-deny` могут отказаться собираться. Для Rust 1.89 проверены версии:
> `cargo install cargo-deny --version 0.21.0 --locked` и
> `cargo install cargo-nextest --version 0.9.128 --locked`.

### Проверки перед завершением вехи

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo deny check
cargo nextest run --workspace --locked
```

JUnit-отчёт nextest:

```bash
cargo nextest run --workspace --locked --profile ci
# target/nextest/ci/junit.xml
```

Doctests nextest не запускает:

```bash
cargo test --workspace --doc
```

### Если линковка падает с `tapi error: malformed file`

На macOS 27 с Command Line Tools 27 `ld` может не понять новый формат
`arm64e.x1` в `libSystem.tbd`. Это ошибка окружения, а не кода. Используйте
предыдущий SDK:

```bash
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk
cargo build --release --locked -p dutch-cli
```

### Структура репозитория

```text
dutch/
├── .gitlab-ci.yml          # lint, test (macOS), security, build
├── .pre-commit-config.yaml # rustfmt, clippy, cargo-deny, gitleaks
├── Cargo.toml              # workspace + lints + versions
├── Cargo.lock              # зафиксированные версии
├── rust-toolchain.toml     # stable + rustfmt + clippy
├── deny.toml               # Zero-Telemetry бан-лист, лицензии, RustSec
├── AGENTS.md               # инструкции для кодинговых агентов
├── docs/
│   ├── RFC-0001.md         # архитектурная спецификация
│   ├── TZ-0001.md          # исполняемая спецификация MVP
│   └── README.md
└── crates/                 # 15 крейтов (см. таблицу выше)
```

## CI/CD

Pipeline GitLab (`.gitlab-ci.yml`):

| Stage | Jobs |
| :--- | :--- |
| `lint` | `cargo fmt --check`, `cargo clippy -D warnings`, `cargo deny check` |
| `test` | `cargo nextest run --workspace --locked --profile ci` на macOS runner |
| `security` | SAST, Secret Detection, `cargo audit` |
| `build` | `cargo build --release --locked -p dutch-cli` |

Правила: один milestone = один Merge Request; ветки `feat/m0-infrastructure`,
`feat/m1-protocol-config-skills` и т. д. Pipeline запускается для Merge Request
и default branch.

## Модель безопасности MVP

- **Zero Telemetry**: телеметрийные и crash-reporting крейты запрещены на уровне
  `deny.toml`.
- **4 режима разрешений**: `normal`, `plan`, `auto`, `skip_permission`; `plan`
  жёстко запрещает write/exec.
- **macOS Seatbelt**: `sandbox-exec`-профили `ReadOnly` и `WorkspaceWrite`,
  сеть запрещена по умолчанию.
- **Project Trust**: локальные скиллы, MCP и хуки загружаются только в
  доверенных каталогах.
- **Векторная память**: по умолчанию выключена; при включении записи
  изолируются по `workspace_hash`, а исходящий трафик ограничен URL Qdrant.
- **Аудит**: append-only JSONL в
  `~/.local/share/dutch/audit/<date>_<session_id>.jsonl` с маскированием
  секретов.
- **PassThroughGuard**: в MVP guard пропускает всё, но middleware уже встроен в
  диспетчер инструментов.

## Лицензия

MIT — см. [LICENSE](LICENSE).
