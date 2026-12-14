// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! FR-006 (spec 021): the per-contract block of a tauri-specta bindings text.
//!
//! The TS side is the committed `apps/desktop/src/bindings/index.ts`, embedded
//! at compile time; the Rust side is a fresh specta export. Both come from the
//! same generator, so a contract's block differs between them only when a
//! declaration drifted.
//!
//! A contract's block is every command whose name is the contract's camelCase
//! name (or that name plus a suffix, such as `lifecycleTransitionApply`), the
//! signature of every top-level function those commands call (such as
//! `typedError`, which declares the return type), plus every `export type`
//! those name, transitively. Comments are removed
//! by a tokenizer and the tokens are joined by single spaces, so a field after
//! a comment counts and spacing does not.
//!
//! Only `std` is used, so this file compiles alone for its tests:
//! `rustc --edition 2021 --test dev_digest.rs`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The TS bindings this build shipped with. Embedded, so the binary carries
/// them and no build-machine path is read at runtime.
pub const TS_BINDINGS: &str = include_str!("../../../src/bindings/index.ts");

/// Split TS source into tokens: identifiers and numbers, string literals,
/// `=>`, and single punctuation characters. Comments and whitespace vanish.
fn tokenize(src: &str) -> Vec<&str> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
        } else if src[i..].starts_with("//") {
            i = src[i..].find('\n').map_or(bytes.len(), |n| i + n);
        } else if src[i..].starts_with("/*") {
            i = src[i + 2..].find("*/").map_or(bytes.len(), |n| i + 2 + n + 2);
        } else if matches!(c, b'"' | b'\'' | b'`') {
            i += 1;
            while i < bytes.len() && bytes[i] != c {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(bytes.len());
            out.push(&src[start..i]);
        } else if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 {
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'$'
                    || bytes[i] >= 0x80)
            {
                i += 1;
            }
            out.push(&src[start..i]);
        } else if src[i..].starts_with("=>") {
            i += 2;
            out.push("=>");
        } else {
            i += 1;
            out.push(&src[start..i]);
        }
    }
    out
}

fn depth_change(tok: &str) -> i32 {
    match tok {
        "(" | "{" | "[" | "<" => 1,
        ")" | "}" | "]" | ">" => -1,
        _ => 0,
    }
}

fn is_ident(tok: &str) -> bool {
    tok.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
}

/// Index of a function's body brace: the first `{` at depth 0, from `start`,
/// that cannot open an object type. Only the signature before it counts: it
/// carries the declared return type.
fn signature_end(toks: &[&str], start: usize) -> usize {
    let mut depth = 0;
    let mut j = start;
    while j < toks.len() {
        if depth == 0
            && toks[j] == "{"
            && !matches!(toks[j - 1], ":" | "|" | "&" | "=>" | "," | "(")
        {
            break;
        }
        depth += depth_change(toks[j]);
        j += 1;
    }
    j
}

/// Commands (`name -> tokens of its entry`), `export type` declarations
/// (`name -> tokens`) and top-level function signatures (`name -> tokens from
/// `function` to the body's opening brace`) of a bindings text.
struct Bindings<'a> {
    commands: BTreeMap<&'a str, Vec<&'a str>>,
    types: HashMap<&'a str, Vec<&'a str>>,
    functions: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Bindings<'a> {
    fn parse(src: &'a str) -> Self {
        let toks = tokenize(src);
        let mut commands = BTreeMap::new();
        let mut types = HashMap::new();
        let mut functions = HashMap::new();
        let mut i = 0;
        while i < toks.len() {
            if toks[i] == "function" && toks.get(i + 1).is_some_and(|t| is_ident(t)) {
                let j = signature_end(&toks, i + 2);
                functions.insert(toks[i + 1], toks[i..j].to_vec());
                i = j;
            } else if toks[i] == "export" && toks.get(i + 1) == Some(&"type") {
                let Some(&name) = toks.get(i + 2) else { break };
                let mut j = i + 3;
                let mut depth = 0;
                while j < toks.len() {
                    depth += depth_change(toks[j]);
                    if depth == 0 && (toks[j] == ";" || toks[j] == "export") {
                        break;
                    }
                    j += 1;
                }
                types.insert(name, toks[i..j].to_vec());
                i = j;
            } else if toks[i..].starts_with(&["export", "const", "commands", "=", "{"]) {
                i += 5;
                let mut entry_start = i;
                let mut depth = 0;
                while i < toks.len() {
                    let tok = toks[i];
                    if depth == 0 && (tok == "," || tok == "}") {
                        let entry = &toks[entry_start..i];
                        if entry.len() > 1 && is_ident(entry[0]) && entry[1] == ":" {
                            commands.insert(entry[0], entry.to_vec());
                        }
                        entry_start = i + 1;
                        if tok == "}" {
                            break;
                        }
                    } else {
                        depth += depth_change(tok);
                    }
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        Self { commands, types, functions }
    }
}

/// `dev.contracts.list` -> `devContractsList`.
fn camel(contract: &str) -> String {
    contract
        .split('.')
        .enumerate()
        .map(|(n, part)| {
            let mut chars = part.chars();
            match chars.next() {
                Some(c) if n > 0 => c.to_uppercase().chain(chars).collect(),
                Some(c) => std::iter::once(c).chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect()
}

/// Canonical text of `contract`'s block in `src`: its commands, the signatures
/// of the functions they call, then every declaration those name, transitively,
/// one per line in name order. `None` when `src` has no command for `contract`.
#[must_use]
pub fn contract_block(src: &str, contract: &str) -> Option<String> {
    Bindings::parse(src).block(contract)
}

/// [`contract_block`] for many contracts, parsing `src` once.
#[must_use]
pub fn contract_blocks(src: &str, contracts: &[&str]) -> Vec<Option<String>> {
    let bindings = Bindings::parse(src);
    contracts.iter().map(|c| bindings.block(c)).collect()
}

impl Bindings<'_> {
    fn block(&self, contract: &str) -> Option<String> {
        let name = camel(contract);
        let exact: Vec<&str> =
            self.commands.keys().copied().filter(|k| *k == name.as_str()).collect();
        let chosen = if exact.is_empty() {
            // `lifecycle.transition` -> `lifecycleTransitionApply`, `...Preview`.
            self.commands
                .keys()
                .copied()
                .filter(|k| {
                    k.strip_prefix(name.as_str())
                        .and_then(|rest| rest.chars().next())
                        .is_some_and(char::is_uppercase)
                })
                .collect()
        } else {
            exact
        };
        if chosen.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        let mut pending = Vec::new();
        for cmd in chosen {
            let toks = &self.commands[cmd];
            lines.push(toks.join(" "));
            pending.extend(toks.iter().copied());
        }
        // Helpers such as `typedError` declare the command's return type.
        let called: BTreeSet<&str> =
            pending.iter().copied().filter(|t| self.functions.contains_key(t)).collect();
        for f in called {
            let sig = &self.functions[f];
            lines.push(sig.join(" "));
            pending.extend(sig.iter().copied());
        }
        let mut seen = BTreeSet::new();
        while let Some(tok) = pending.pop() {
            if let Some(decl) = self.types.get(tok) {
                if seen.insert(tok) {
                    pending.extend(decl.iter().copied());
                }
            }
        }
        lines.extend(seen.iter().map(|t| self.types[t].join(" ")));
        Some(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::{contract_block, tokenize, TS_BINDINGS};

    const REGISTRY: &[&str] = &[
        "lifecycle.transition",
        "provenance.read",
        "sessions.list",
        "sessions.get",
        "settings.get",
        "settings.update",
        "projects.list",
        "projects.create",
        "plans.list",
        "plans.approve",
        "audit.list",
        "dev.contracts.list",
        "dev.calls.list",
        "dev.export",
    ];

    /// `src` with exactly one `from` replaced by `to`.
    fn edit(src: &str, from: &str, to: &str) -> String {
        assert_eq!(src.matches(from).count(), 1, "binding shape changed: {from:?}");
        src.replacen(from, to, 1)
    }

    fn block(src: &str, contract: &str) -> String {
        contract_block(src, contract).unwrap_or_else(|| panic!("{contract} has no block"))
    }

    #[test]
    fn embedded_bindings_hold_a_block_for_every_registry_contract() {
        // The TS side is the embedded text, not a file on the build machine.
        assert!(TS_BINDINGS.contains("export const commands = {"));
        for contract in REGISTRY {
            assert!(contract_block(TS_BINDINGS, contract).is_some(), "{contract}");
        }
    }

    #[test]
    fn block_holds_the_commands_and_the_types_they_name() {
        let b = block(TS_BINDINGS, "dev.export");
        assert!(b.starts_with("devExport :"), "{b}");
        assert!(b.contains("export type DevExportResponse ="));
        assert!(b.contains("export type DevExportRequest_Deserialize ="));
        assert!(b.contains("export type ContractError_Serialize ="));
        assert!(b.contains("function typedError < T , E > ("), "{b}");
        assert!(!b.contains("try { return"), "the helper's body does not count");
        assert!(!b.contains("devSchemaGet"));

        let b = block(TS_BINDINGS, "lifecycle.transition");
        assert!(b.contains("lifecycleTransitionApply :"));
        assert!(b.contains("lifecycleTransitionPreview :"));
        assert!(!b.contains("lifecycleLedgerList"));

        let b = block(TS_BINDINGS, "projects.create");
        assert!(!b.contains("projectsCreatePlan"), "an exact command wins over a prefix");
    }

    #[test]
    fn return_type_change_changes_the_block() {
        let drifted = edit(
            TS_BINDINGS,
            "typedError<DevExportResponse, ContractError_Serialize>",
            "typedError<string, ContractError_Serialize>",
        );
        assert_ne!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
        // Same named types, different return type.
        let drifted = edit(
            TS_BINDINGS,
            "typedError<DevExportResponse, ContractError_Serialize>",
            "typedError<DevExportResponse | null, ContractError_Serialize>",
        );
        assert_ne!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
    }

    #[test]
    fn helper_return_type_change_changes_the_block() {
        // `devExport` gets its return type from the `typedError` helper.
        let drifted = edit(
            TS_BINDINGS,
            "Promise<{ status: \"ok\"; data: T }",
            "Promise<{ status: \"success\"; data: T }",
        );
        assert_ne!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
        // The helper's body does not count.
        let drifted = edit(
            TS_BINDINGS,
            "return { status: \"error\", error: e as any };",
            "return { status: \"error\", error: e as unknown };",
        );
        assert_eq!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
    }

    #[test]
    fn field_after_a_comment_changes_the_block() {
        let comment = "\t/**  Absolute path of the written export file. */\n";
        let drifted = edit(TS_BINDINGS, comment, &comment.replace(" */\n", " */ extra: number,\n"));
        assert_ne!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
    }

    #[test]
    fn nested_type_field_changes_the_block() {
        let needle = "export type ContractMeta_Serialize = {";
        let drifted = edit(TS_BINDINGS, needle, &format!("{needle}\n\textra: string,"));
        assert_ne!(block(&drifted, "dev.contracts.list"), block(TS_BINDINGS, "dev.contracts.list"));
        // Control: an unrelated contract is untouched.
        assert_eq!(block(&drifted, "settings.get"), block(TS_BINDINGS, "settings.get"));
    }

    #[test]
    fn comments_and_spacing_do_not_change_the_block() {
        let drifted = edit(TS_BINDINGS, "\tcallCount: number,", "\tcallCount :  number, // n");
        let drifted = edit(
            &drifted,
            "/**  Number of call records included in the export. */",
            "/**  A different comment. */",
        );
        assert_eq!(block(&drifted, "dev.export"), block(TS_BINDINGS, "dev.export"));
    }

    #[test]
    fn missing_command_has_no_block() {
        let drifted = edit(TS_BINDINGS, "\tdevExport: (", "\tdevDump: (");
        assert_eq!(contract_block(&drifted, "dev.export"), None);
        assert!(contract_block(TS_BINDINGS, "no.such.contract").is_none());
    }

    #[test]
    fn tokenizer_drops_comments_and_keeps_strings() {
        let toks = tokenize("a /* x */ b // y\n \"c // d\" => <e>");
        assert_eq!(toks, ["a", "b", "\"c // d\"", "=>", "<", "e", ">"]);
    }
}
