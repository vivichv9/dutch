//! Slash command registry and prefix completion.

/// One interactive slash command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommand {
    /// Canonical name including the leading slash.
    pub name: &'static str,
    /// Alternative names accepted by the parser.
    pub aliases: &'static [&'static str],
    /// Short description shown in the completion list.
    pub description: &'static str,
    /// Argument hint rendered after the name; empty for no-argument commands.
    pub args_hint: &'static str,
}

impl SlashCommand {
    /// Whether the command accepts arguments.
    #[must_use]
    pub const fn takes_args(&self) -> bool {
        !self.args_hint.is_empty()
    }

    /// Whether `input` is the canonical name or an alias.
    #[must_use]
    pub fn matches_name(&self, input: &str) -> bool {
        self.name.eq_ignore_ascii_case(input)
            || self
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(input))
    }

    /// Whether `prefix` is a case-insensitive prefix of the name or an alias.
    #[must_use]
    pub fn matches_prefix(&self, prefix: &str) -> bool {
        std::iter::once(self.name)
            .chain(self.aliases.iter().copied())
            .any(|candidate| is_prefix(candidate, prefix))
    }
}

/// All slash commands in display order.
pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/help",
        aliases: &[],
        description: "show this command list",
        args_hint: "",
    },
    SlashCommand {
        name: "/mode",
        aliases: &[],
        description: "switch permission mode",
        args_hint: "<normal|plan|auto|skip_permission>",
    },
    SlashCommand {
        name: "/model",
        aliases: &[],
        description: "switch model",
        args_hint: "<catalog-model-id>",
    },
    SlashCommand {
        name: "/usage",
        aliases: &[],
        description: "show context size and session usage",
        args_hint: "",
    },
    SlashCommand {
        name: "/compact",
        aliases: &[],
        description: "compact conversation context",
        args_hint: "",
    },
    SlashCommand {
        name: "/dag",
        aliases: &[],
        description: "show task DAG (orchestrator)",
        args_hint: "",
    },
    SlashCommand {
        name: "/mcp",
        aliases: &[],
        description: "list MCP servers",
        args_hint: "",
    },
    SlashCommand {
        name: "/skills",
        aliases: &[],
        description: "list discovered skills",
        args_hint: "",
    },
    SlashCommand {
        name: "/agents-md",
        aliases: &["/agents_md"],
        description: "show AGENTS.md layers",
        args_hint: "",
    },
    SlashCommand {
        name: "/audit",
        aliases: &[],
        description: "show audit log path",
        args_hint: "",
    },
    SlashCommand {
        name: "/quit",
        aliases: &["/exit"],
        description: "quit the TUI",
        args_hint: "",
    },
];

/// Returns commands whose canonical name or alias starts with `input`.
#[must_use]
pub fn complete_slash_commands(input: &str) -> Vec<SlashCommand> {
    let input = input.trim_start();
    if !input.starts_with('/') || input.contains(char::is_whitespace) {
        return Vec::new();
    }
    SLASH_COMMANDS
        .iter()
        .copied()
        .filter(|command| command.matches_prefix(input))
        .collect()
}

fn is_prefix(candidate: &str, prefix: &str) -> bool {
    candidate.len() >= prefix.len()
        && candidate
            .as_bytes()
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}
