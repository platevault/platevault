// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Args-template renderer (spec 011 T001, R3).
//!
//! Renders a `&[ArgsToken]` against a substitution context, returning a
//! `Vec<OsString>` of concrete CLI arguments. Only the closed token vocabulary
//! `{folder}` and `{file}` is supported. Path operands are native OS values and
//! reach argv unchanged; they are never converted through text.
//!
//! Constitution III: this module only builds argv; it never spawns processes.

use std::ffi::OsString;
use std::path::Path;

use crate::ArgsToken;

/// Context supplied to [`render`] for token substitution.
#[derive(Clone, Debug, Default)]
pub struct RenderContext<'a> {
    /// The resolved working folder path. Used for `ArgsToken::Folder`.
    pub folder: Option<&'a Path>,
    /// An optional selected file path. Used for `ArgsToken::File`.
    pub file: Option<&'a Path>,
}

/// Render a `&[ArgsToken]` against the given context.
///
/// Each `Literal` is passed through unchanged. `Folder` and `File` tokens are
/// replaced with the corresponding context field. If a token's field is `None`
/// in the context the argument is simply omitted (not an error).
///
/// A substituted `Folder`/`File` value must be an absolute path: a relative value
/// whose first segment begins with `-` is read as an option by the callee's own
/// argument parser. Neither Siril nor PixInsight documents a `--` end-of-options
/// token, so absoluteness is the enforceable form of the operand boundary.
///
/// # Errors
///
/// Returns a descriptive string when a substituted `Folder`/`File` value is not
/// an absolute path.
pub fn render(template: &[ArgsToken], ctx: &RenderContext<'_>) -> Result<Vec<OsString>, String> {
    let mut out = Vec::with_capacity(template.len());
    for token in template {
        match token {
            ArgsToken::Literal(s) => out.push(OsString::from(s)),
            ArgsToken::Folder => {
                if let Some(f) = ctx.folder {
                    out.push(absolute_operand("{folder}", f)?);
                }
            }
            ArgsToken::File => {
                if let Some(f) = ctx.file {
                    out.push(absolute_operand("{file}", f)?);
                }
            }
        }
    }
    Ok(out)
}

fn absolute_operand(token: &str, value: &Path) -> Result<OsString, String> {
    if value.is_absolute() {
        Ok(value.as_os_str().to_owned())
    } else {
        // Display only: the message names the refused operand.
        Err(format!(
            "args-template token '{token}' requires an absolute path; got '{}' (R3)",
            value.display()
        ))
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Test operands as paths.
    fn p(s: &str) -> &Path {
        Path::new(s)
    }

    const NONE: Vec<OsString> = Vec::new();

    // `render` requires an absolute operand, and absoluteness is platform-defined:
    // a POSIX literal has no drive prefix, so `is_absolute` is false on Windows.
    #[cfg(windows)]
    const ABS_DIR: &str = r"C:\mnt\library\project";
    #[cfg(not(windows))]
    const ABS_DIR: &str = "/mnt/library/project";

    #[cfg(windows)]
    const ABS_FILE: &str = r"C:\mnt\library\project\capture.fit";
    #[cfg(not(windows))]
    const ABS_FILE: &str = "/mnt/library/project/capture.fit";

    #[test]
    fn render_folder_token() {
        let tokens = &[ArgsToken::Folder];
        let ctx = RenderContext { folder: Some(p(ABS_DIR)), file: None };
        assert_eq!(render(tokens, &ctx).unwrap(), vec![ABS_DIR]);
    }

    #[test]
    fn render_file_token() {
        let tokens = &[ArgsToken::File];
        let ctx = RenderContext { folder: None, file: Some(p(ABS_FILE)) };
        assert_eq!(render(tokens, &ctx).unwrap(), vec![ABS_FILE]);
    }

    #[test]
    fn render_literal_token() {
        let tokens = &[ArgsToken::Literal("--open".to_owned()), ArgsToken::Folder];
        let ctx = RenderContext { folder: Some(p(ABS_DIR)), file: None };
        assert_eq!(render(tokens, &ctx).unwrap(), vec!["--open", ABS_DIR]);
    }

    #[test]
    fn render_omits_missing_folder() {
        let tokens = &[ArgsToken::Folder];
        let ctx = RenderContext { folder: None, file: None };
        assert_eq!(render(tokens, &ctx).unwrap(), NONE);
    }

    #[test]
    fn render_empty_template_returns_empty() {
        assert_eq!(render(&[], &RenderContext::default()).unwrap(), NONE);
    }

    #[test]
    fn render_rejects_relative_folder_operand() {
        let tokens = &[ArgsToken::Folder];
        let ctx = RenderContext { folder: Some(p("-rf")), file: None };
        let err = render(tokens, &ctx).unwrap_err();
        assert!(err.contains("{folder}"), "err: {err}");
        assert!(err.contains("absolute"), "err: {err}");
    }

    #[test]
    fn render_rejects_relative_file_operand() {
        let tokens = &[ArgsToken::File];
        let ctx = RenderContext { folder: None, file: Some(p("capture.fit")) };
        let err = render(tokens, &ctx).unwrap_err();
        assert!(err.contains("{file}"), "err: {err}");
    }

    // A rooted POSIX path lacks a drive prefix, so Windows must reject it rather
    // than hand the tool a path the OS cannot resolve.
    #[cfg(windows)]
    #[test]
    fn render_rejects_a_rooted_path_without_a_drive_prefix() {
        let ctx = RenderContext { folder: Some(p("/mnt/library/project")), file: None };
        assert!(render(&[ArgsToken::Folder], &ctx).is_err());
    }

    #[test]
    fn render_siril_folder() {
        use crate::seed;
        let profile = seed::find("siril").unwrap();
        let ctx = RenderContext { folder: Some(p(ABS_DIR)), file: None };
        let argv = render(&profile.args_template, &ctx).unwrap();
        assert_eq!(argv, vec![ABS_DIR]);
    }

    #[test]
    fn render_pixinsight_bare_no_args() {
        // #778: PixInsight can't open a bare folder path -- launch bare (no
        // args) rather than pass a broken {folder} token.
        use crate::seed;
        let profile = seed::find("pixinsight").unwrap();
        let ctx = RenderContext { folder: Some(p(ABS_DIR)), file: None };
        let argv = render(&profile.args_template, &ctx).unwrap();
        assert_eq!(argv, NONE);
    }

    /// A folder operand that is not valid UTF-8 reaches argv byte-identical.
    #[cfg(unix)]
    #[test]
    fn a_non_utf8_folder_operand_is_rendered_unchanged() {
        use std::os::unix::ffi::OsStrExt as _;
        let folder = Path::new(std::ffi::OsStr::from_bytes(b"/mnt/lib\xffrary"));
        assert!(folder.to_str().is_none());
        let ctx = RenderContext { folder: Some(folder), file: Some(folder) };
        let argv = render(&[ArgsToken::Folder, ArgsToken::File], &ctx).unwrap();
        assert_eq!(argv, vec![folder.as_os_str(), folder.as_os_str()]);
    }
}
