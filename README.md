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
| **M0** | Инфраструктура: workspace, линты, pre-commit, GitLab CI/SAST | **готова к MR** |
| M1 | Протокол, конфиги, Project Trust, `AGENTS.md`, скиллы | не начата |
| M2 | LLM Gateway и кастомные HTTP-заголовки | не начата |
| M3 | Тулы, PreToolUse-хуки, macOS Seatbelt, `PassThroughGuard`, JSONL аудит | не начата |
| M4 | MCP Hub (stdio, Streamable HTTP, SSE) и Trusted Registry | не начата |
| M5 | Сжатие контекста и опциональная векторная память | не начата |
| M6 | Ядро Single Mode и мультиагентный оркестратор | не начата |
| M7 | TUI, CLI и сквозная приёмка MVP | не начата |

До вехи M7 бинарник `dutch` является компилируемой заглушкой.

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
[execution]
mode = "normal"          # normal | plan | auto | skip_permission

[gateway]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"

[gateway.headers]
X-Client-Name = "dutch"

[gateway.model_headers."gpt-4.1"]
X-Client-Feature = "dutch-mvp"

[memory]
context_window = 200000
trigger_ratio = 0.80
keep_recent_turns = 4

[memory.vector]
enabled = false
```

> Схема конфигурации финализируется в вехе M1. Значения выше — рабочий
> минимальный пример, а не устойчивый публичный контракт.

Экспортируйте ключ:

```bash
export OPENAI_API_KEY="sk-..."
```

Проектный конфиг кладётся в `.dutch/config.toml`. Он **не может** переопределить
`execution_mode = "skip_permission"`, `gateway.base_url`, авторизационные
`gateway.headers` и глобальные deny-хуки.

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
- **Аудит**: append-only JSONL в
  `~/.local/share/dutch/audit/<date>_<session_id>.jsonl` с маскированием
  секретов.
- **PassThroughGuard**: в MVP guard пропускает всё, но middleware уже встроен в
  диспетчер инструментов.

## Лицензия

MIT — см. [LICENSE](LICENSE).
