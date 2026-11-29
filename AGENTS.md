# AGENTS.md — инструкции для кодинговых агентов

Этот файл обязателен к прочтению любому агенту (включая самого Dutch), который
работает с репозиторием. Он фиксирует протокол работы, границы MVP и
инварианты безопасности.

## 1. Источники правды

1. [`docs/TZ-0001.md`](docs/TZ-0001.md) — исполняемая спецификация: задачи вех,
   контракты модулей, критерии приёмки и обязательные тесты.
2. [`docs/RFC-0001.md`](docs/RFC-0001.md) — архитектурная спецификация
   (после заполнения текстом RFC).
3. [`README.md`](README.md) — сборка, установка и команды проверок.
4. Этот файл — рабочие правила для агентов.

При расхождении приоритет такой: **TZ-0001 → RFC-0001 → README.md → AGENTS.md**.
Если требование TZ неоднозначно, зафиксируйте допущение в описании MR и добавьте
тест, закрепляющий выбранное поведение.

## 2. Протокол вех

- Реализация строго последовательная: **M0 → M1 → M2 → M3 → M4 → M5 → M6 → M7**.
  Переход к следующей вехе запрещён до полного прохождения проверок текущей.
- **1 веха = 1 ветка = 1 Merge Request.** Ветка: `feat/m0-infrastructure`,
  `feat/m1-protocol-config-skills`, `feat/m2-llm-gateway`, `feat/m3-tools-policy`,
  `feat/m4-mcp-hub`, `feat/m5-context-memory`, `feat/m6-core-orchestrator`,
  `feat/m7-tui-cli`.
- Перед завершением каждой вехи обязательны все четыре команды:

  ```bash
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets --locked -- -D warnings
  cargo deny check
  cargo nextest run --workspace --locked
  ```

- Если `cargo-deny` или `cargo-nextest` не установлены, установите их (см.
  README.md). Нельзя заменять проверки на `cargo test` молча: `nextest` —
  основной раннер.
- Не оставляйте в рабочей ветке частично реализованных задач следующей вехи.

## 3. Правила production-кода

- **Запрещены** `todo!()`, `unwrap()`, `expect()` и `panic!()` вне `#[cfg(test)]`.
  Workspace-линты (`unwrap_used`, `expect_used`, `panic`, `todo`) делают это
  ошибкой компиляции.
- **Запрещён** `unsafe` (`unsafe_code = "deny"`).
- **Запрещены телеметрийные крейты**: `sentry*`, `opentelemetry*`,
  `posthog*`, `segment*`, `bugsnag`, `rollbar`, `datadog`, `ddtrace`,
  `amplitude`, `mixpanel`, `heap`, `hotsh`, `analytics` и аналоги. Полный
  бан-лист — в [`deny.toml`](deny.toml).
- Все сетевые интеграции (LLM Gateway, MCP, Qdrant) покрываются
  **детерминированными локальными mock-серверами**. Тесты не ходят в интернет.
- Ошибки типизируются через `thiserror` (библиотеки) или `anyhow` (бинарник).
  Любой сбой безопасности обрабатывается **fail-closed**.
- Не логируйте секреты. `dutch-audit` обязан маскировать API-ключи,
  `Bearer`-токены и заголовки из `redact_headers` строкой `[REDACTED]`.
- Внешние зависимости добавляйте только при необходимости и только с версией в
  `[workspace.dependencies]`. Запрещены `git`-зависимости и неизвестные реестры.

## 4. Инварианты безопасности (проверяются тестами)

1. Локальный `.dutch/config.toml` **не может** переопределить:
   `execution_mode = "skip_permission"`, `gateway.base_url`, авторизационные
   `gateway.headers`, `gateway.redact_headers` и глобальные deny-хуки.
2. В каталоге с `ProjectTrustState::Untrusted` не загружаются локальные скиллы,
   локальные MCP-серверы и локальные хуки.
3. `apply_patch` проверяет canonical path и отклоняет path traversal и symlink
   escape за пределы корня проекта.
4. `PreToolUse`-хук с превышенным `timeout_ms` возвращает `Deny` (fail-closed).
5. `shell_exec` исполняется внутри `MacOsSeatbeltSandbox`; запись в `~/.ssh`,
   `~/.config/dutch`, `.git/hooks` и за пределы workspace запрещена.
6. Отмена корневого `CancellationToken` завершает субагентов за < 500 мс.
7. Субагент не может поднять права выше родительских (`permission_cap`).
8. `PromptGuardMiddleware` в MVP — `PassThroughGuard`, но вызов middleware уже
   встроен в `ToolDispatcher`.

## 5. Граф зависимостей крейтов

| Крейт | Назначение |
| :--- | :--- |
| `dutch-protocol` | SQ/EQ-типы, JSON-RPC 2.0 DTO, идентификаторы. **0 I/O-зависимостей.** |
| `dutch-config` | Global/Local TOML merge, Project Trust, runtime config. |
| `dutch-skills` | Иерархия `AGENTS.md`, `SKILL.md`, progressive disclosure. |
| `dutch-gateway` | LLM Gateway, `ModelCatalog`, `HeaderResolver`. |
| `dutch-prompt-guard` | `PromptGuardMiddleware` + `PassThroughGuard`. |
| `dutch-audit` | Append-only JSONL аудит, `RedactionFilter`. |
| `dutch-policy` | 4 режима разрешений, PreToolUse/PostToolUse-хуки. |
| `dutch-sandbox` | `SandboxBackend` + `MacOsSeatbeltSandbox`. |
| `dutch-mcp` | MCP stdio / Streamable HTTP / SSE, Trusted Registry. |
| `dutch-tools` | `ToolRegistry`, `ToolDispatcher`, встроенные инструменты. |
| `dutch-memory` | `ContextCompactor` (всегда) + `VectorMemoryPort` (опционально). |
| `dutch-core` | `TurnEngine`, `SubagentPool`, Budget/Cancel. |
| `dutch-orchestrator` | `TaskDag`, write-scope barrier, `ModelRouter`. |
| `dutch-tui` | TUI на ratatui + crossterm поверх SQ/EQ. |
| `dutch-cli` | Единственный бинарный крейт: clap, TUI bootstrap, `exec`. |

Правила графа:

```text
dutch-protocol  <- не зависит ни от одного внутреннего крейта
dutch-cli       <- единственный bin, связывает остальные модули
внутренний граф <- строго ациклический
```

### 5.1 Контракты M1

- `dutch-config`:
  - `ConfigPaths::discover()` находит `~/.config/dutch` и корень проекта;
  - `ConfigLoader::load()` объединяет global/local TOML, применяет policy и
    возвращает `LoadedConfig { config, trust, project_root, ... }`;
  - `TrustRegistry` читает `trusted_projects.toml`, канонизирует пути и
    проверяет `ProjectTrustState`;
  - локальный `.dutch/config.toml` не может включить `skip_permission`,
    переопределить `gateway.base_url`, добавить authorization-заголовки или
    ослабить глобальные deny-хуки.
- `dutch-skills`:
  - `AgentsMdLoader::load(repo_root, cwd)` собирает слои
    `global → repo → intermediate → cwd` с приоритетом `AGENTS.override.md`
    и бюджетом `agents_md_max_bytes`;
  - `SkillLoader::list_descriptors()` возвращает компактный индекс, а
    `load_full_body(id)` подгружает тело скилла; локальные скиллы доступны
    только при `ProjectTrustState::Trusted`.

Актуальная схема конфигурации и пример `SKILL.md` — в `README.md`.

### 5.2 Контракты M2

- `HeaderResolver::resolve(provider, model)` объединяет
  `[gateway.headers]` → `[gateway.providers.<provider>.headers]` →
  `[gateway.model_headers."<model>"]`; значения `env:VAR` резолвятся до HTTP,
  а имена/значения валидируются через `http::header::HeaderName`/`HeaderValue`.
- `ResolvedHeaders` помечает чувствительные заголовки по `redact_headers`
  (плюс встроенный floor для `Authorization`, `Proxy-Authorization`, `X-Api-Key`)
  и маскирует их в `Debug`/`Display` строкой `[REDACTED]`.
- `LlmGatewayClient` использует `reqwest` с `rustls-tls` (без OpenSSL),
  поддерживает SSE-стриминг, tool calling, retry/backoff на `429`/`5xx`,
  `compact()`, `embed()` и `ModelCatalog`.
- Для интеграционных тестов используется `MockGatewayServer` на `wiremock`
  (`crates/dutch-gateway/tests/common/mod.rs`); тесты не ходят в интернет.

### 5.3 Контракты M3

- `dutch-policy`:
  - `PermissionPolicy::new(mode)` реализует матрицу режимов: `Normal`
    разрешает `Read` и требует approval для `Write`/`Execute`, `Plan` жёстко
    запрещает `Write`/`Execute`, `Auto` и `SkipPermission` разрешают всё;
  - `HookPipeline` применяет декларативные правила (glob/regex matchers) и
    внешние команды с JSON stdin/stdout; timeout, некорректный вывод и
    ненулевой exit code дают `HookVerdict::Deny` (fail-closed), первый `Deny`
    останавливает конвейер, `MutateArgs` цепочкой подменяет аргументы.
- `dutch-sandbox`:
  - `SandboxBackend::wrap_command()` возвращает `SandboxedCommand`,
    `check_write_path()` проверяет путь до записи;
  - `MacOsSeatbeltSandbox` генерирует `.sb`-профиль для
    `/usr/bin/sandbox-exec`; `WorkspaceWrite` канонизирует workspace и home и
    запрещает `.git/hooks`, `~/.ssh`, `~/.config/dutch` и сеть; `ReadOnly`
    запрещает все записи; `Unrestricted` не оборачивает команду; non-macOS
    возвращает `SandboxError::UnsupportedPlatform`.
- `dutch-tools`:
  - `ToolRegistry::builtin()` регистрирует `read_file`, `list_dir`,
    `grep_search`, `apply_patch`, `shell_exec`, `load_skill`;
  - `ToolDispatcher::dispatch()` выполняет policy → PreToolUse → инструмент →
    prompt guard → PostToolUse → audit; `apply_patch` проверяет canonical
    path и отклоняет path traversal/symlink escape, `shell_exec` работает в
    `sandbox-exec` с process group и лимитами stdout/stderr.
- `dutch-prompt-guard`: `PromptGuardMiddleware` и `PassThroughGuard`, всегда
  возвращающая `GuardVerdict::Pass`.
- `dutch-audit`: потокобезопасный append-only `AuditLogger` (JSONL,
  `Mutex<File>`) и `RedactionFilter`; метки времени формируются в
  `clock.rs` без внешних зависимостей (вместо unmaintained `chrono`).

### 5.4 Контракты M4

- `dutch-config`:
  - `McpConfigLoader` загружает `~/.config/dutch/mcp.toml` и
    `.dutch/mcp.toml`; локальный файл читается только при
    `ProjectTrustState::Trusted`, не может переопределять `[mcp.trust]` и
    перекрывать глобальный server id;
  - `McpConfig.project_servers` хранит id локальных серверов, поэтому
    `TrustedMcpPolicy` различает `Global` и `Project`;
  - `McpServerConfig::validate` проверяет полноту объявления по транспорту
    (stdio → `command`, HTTP/SSE → `url`).
- `dutch-mcp`:
  - `McpTransport` — единый трейт (`send`, `notify`, `close`); реализации:
    `StdioTransport` (sandbox + `env_clear()`), `StreamableHttpTransport`
    (JSON/SSE-ответ, `Mcp-Session-Id`), `SseTransport` (endpoint event,
    reconnect);
  - `McpClient` выполняет `initialize` (protocol `2025-11-25`),
    `notifications/initialized`, `tools/list` с пагинацией и `tools/call`,
    применяя `allowed_tools`/`denied_tools`;
  - `TrustedMcpPolicy` + `McpRegistry` проверяют allowlist id, allowlist
    HTTP origin, HTTPS для не-localhost, SHA-256 исполняемого файла и
    `env:`-переменные до запуска процессов;
  - `McpHub::connect` поднимает серверы, `discover_tools` возвращает
    `McpToolBinding` с именем `mcp_tool_name` → `mcp__<id>__<tool>`.
- `dutch-tools`:
  - `ToolRegistry::register_mcp_tools` регистрирует `McpToolAdapter`;
  - `Tool::source()` возвращает `ToolSource::Mcp` для адаптера, поэтому
    `HookContext.tool_source`, `TrustOrigin` и JSONL audit содержат `mcp`;
  - `annotations.readOnlyHint = true` маппится в `ToolKind::Read`, иначе
    `ToolKind::Execute` (Plan пропускает только read-only MCP).

### 5.5 Контракты M5

- `dutch-config`:
  - `CompactionConfig` получил необязательный `compaction_model`;
  - `VectorConfig` содержит `enabled`, `backend` (`none`/`lancedb`/`qdrant`),
    `embedding_model`, `top_k`, `lancedb.path` и `qdrant.{url,collection,api_key}`;
  - `VectorConfig::validate()` разрешает `enabled = true` только с явным
    backend и валидным URL/путём.
- `dutch-memory`:
  - `estimate_tokens` / `ContextUsage` — детерминированная оценка токенов и
    триггер `trigger_ratio`;
  - `ContextCompactor` хранит `protected_prefix` (system prompt + AGENTS.md)
    и последние `keep_recent_turns` дословно; старые турны заменяются
    `CheckpointSummary` (goal/changed_files/decisions/remaining_steps/
    known_errors);
  - стратегия `Auto` сначала вызывает `CompactGateway::compact()`
    (`LlmGatewayClient::compact`), при ошибке или неуменьшении токенов
    fallback на локальный checkpoint;
  - `VectorMemoryPort`: `NoopMemoryPort` (по умолчанию, 0 I/O),
    `LanceDbMemory` (локальный JSONL-индекс с cosine-поиском, каталог
    `memory.lance/workspaces/<workspace_hash>/records.jsonl`) и
    `QdrantMemory` (REST: create collection → upsert points → search с
    payload-фильтром `workspace_hash`);
  - `build_vector_memory` валидирует конфиг, разрешает `env:` для Qdrant и
    требует `EmbeddingGateway` только при включённом backend.

### 5.6 Контракты M6

- `dutch-config`:
  - `ExecutionConfig` получил `max_parallel_subagents` (4),
    `max_recursion_depth` (2), `max_turns` (без ограничения по умолчанию), `token_budget` (без ограничения по умолчанию);
  - `Config::validate` требует, чтобы все лимиты были больше нуля.
- `dutch-core`:
  - `CancellationToken` — иерархическая отмена на `watch`-каналах с прямой
    сигнализацией дочерних токенов и проверкой родительской цепочки;
  - `ChatGateway` — потоковый шлюз (`stream_chat`), реализован для
    `LlmGatewayClient`;
  - `TurnEngine` собирает protected prefix (system prompt + `AGENTS.md` +
    Skill Index), стримит ответ, аккумулирует `tool_calls`, диспатчит их
    через `ToolDispatcher`, триггерит `ContextCompactor` и эмитит
    `AgentEvent`;
  - `SubagentPool` ограничивает параллелизм семафором, глубину —
    `max_recursion_depth`, права — `cap_mode`
    (`Plan < Normal < Auto < SkipPermission`), отмена — иерархическим
    `CancellationToken`.
- `dutch-orchestrator`:
  - `TaskDag::build` проверяет уникальные id, зависимости, ацикличность
    (топологическая сортировка) и добавляет рёбра для пересекающихся
    `write_scope`;
  - `TaskDag::levels()` группирует независимые задачи для параллельного
    запуска;
  - `ModelRouter` скорит каталог по tier, complexity, context и `hint`,
    сохраняя `RoutingDecision.rationale`;
  - `Orchestrator::run` исполняет уровни параллельно и агрегирует
    `OrchestratorResult`.

### 5.7 Контракты M7

- `dutch-tui`:
  - `TuiApp` — чистое состояние и `render(Frame)` без терминального I/O;
  - `SessionStatus` (Runtime/Model/Mode/Context/Memory), `ApprovalRequest`,
    `DiffView`, `SubagentNode`;
  - `TuiEvent`/`TuiAction` — ключи, вставка, `Core(AgentEvent)`, статус,
    approval, subagents, notice, diff;
  - `TuiTerminal` включает raw mode + alternate screen и восстанавливает их в
    `Drop`; `install_panic_hook` делает то же самое при панике;
  - `render_markdown`/`render_diff` — стриминг Markdown/кода и unified diff;
  - `SlashCommand`/`SLASH_COMMANDS` — единый реестр слэш-команд;
    `complete_slash_commands` фильтрует по префиксу (case-insensitive), TUI
    показывает список над вводом: `↑`/`↓` — выбор, `Tab`/`Enter` — принять,
    `Esc` — закрыть список/диалог (не завершает агент; выход — `Ctrl+C`,
    `Ctrl+D` или `/quit`);
  - `/model` получает `ModelOption` из каталога gateway через
    `AgentRuntime::model_options`; `↑`/`↓` и `Enter` выбирают модель,
    `Tab` подставляет id в команду;
  - `render_input` выделяет поле ввода тёмным фоном и левой cyan-границей;
  - `working_label`/`is_working` показывают `Working (Ns)` с спиннером, пока
    выполняется задача; `format_tool_output` формирует подблок из первых
    5 строк вывода тулзы и `N more`; transcript следует за последним выводом,
    `↑`/`↓` прокручивают историю.
- `dutch-cli`:
  - clap-флаги `--runtime`, `--orchestrator`, `--mode`,
    `--dangerously-skip-permissions`, `--model`, `--trust`;
  - `exec --json` — headless-запуск; single возвращает `text`/`events`,
    orchestrator — `tasks`/`routing`;
  - `RuntimeContext`/`AgentRuntime` собирают gateway, sandbox, hooks, audit,
    skills, MCP-инструменты и `TurnEngine`;
  - интерактивный цикл использует `TuiApp` и worker-канал `Prompt`/`Compact`;
    ответ на approval передаётся ожидающему вызову по его `call_id`;
  - `--trust` добавляет canonical project root в `trusted_projects.toml` через
    `TrustRegistry::add`/`save` и перезагружает конфиг.
- `ratatui` обновлён до 0.30 — устранены RUSTSEC-адвайзори в `lru`/`paste`.

## 6. Тесты

- Основной раннер — `cargo nextest run`. Doctests запускаются отдельно:
  `cargo test --workspace --doc`.
- Тесты детерминированы: временные каталоги через `tempfile`, фиксированные
  таймауты, никакого сетевого доступа.
- Для каждой вехи обязательны негативные security-тесты из критериев приёмки
  (примеры — в M1.2, M3.2, M4.2, M6.2).
- Имена тестов: `<module>_<scenario>_<expected>` на английском.
- Тест не должен зависеть от `$HOME`, локали, порядка чтения каталогов и
  системного времени.

## 7. Коммиты и Merge Request

- Conventional Commits: `feat(m1): ...`, `fix(m3): ...`, `docs: ...`, `ci: ...`,
  `test(m6): ...`.
- Один коммит — одна логическая задача; в конце вехи — коммит с полным
  набором проверок.
- Описание MR: закрытые пункты TZ (например, `M1.1–M1.4`), список тестов,
  результат всех четырёх проверок, скриншоты TUI (для M7).
- Не коммитить `target/`, `.cargo-home/`, `.rustup/`, секреты и локальный
  runtime-state. `Cargo.lock` обязан быть закоммичен.

## 8. Определение готовности вехи

Веха считается завершённой только если:

1. Выполнены все задачи пункта `Mx.1` из TZ-0001.
2. Все критерии пункта `Mx.2` покрыты тестами.
3. Все четыре команды проверок зелёные.
4. Обновлены `README.md` и этот файл, если изменились структура, команды или
   инварианты.
