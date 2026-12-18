use std::path::Path;

/// Which server owns a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ServerKind {
    Pyright,
    Vtsls,
}

impl ServerKind {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Pyright => "Pyright",
            Self::Vtsls => "vtsls",
        }
    }

    pub(super) const fn binary(self) -> &'static str {
        match self {
            Self::Pyright => "pyright-langserver",
            Self::Vtsls => "vtsls",
        }
    }

    pub(super) const fn env_override(self) -> &'static str {
        match self {
            Self::Pyright => "PALIM_PYRIGHT_LANGSERVER",
            Self::Vtsls => "PALIM_VTSLS",
        }
    }

    pub(super) fn install_hint(self) -> String {
        match self {
            Self::Pyright => format!(
                "{} not found on PATH; install it (npm install -g pyright) \
                 or set {}",
                self.binary(),
                self.env_override()
            ),
            Self::Vtsls => format!(
                "{} not found on PATH; install it \
                 (npm install -g @vtsls/language-server) or set {}",
                self.binary(),
                self.env_override()
            ),
        }
    }
}

/// LSP `languageId` and owning server for a path, if supported.
pub(super) fn language_of(path: &Path) -> Option<(&'static str, ServerKind)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "py" | "pyi" => Some(("python", ServerKind::Pyright)),
        "js" | "mjs" | "cjs" => Some(("javascript", ServerKind::Vtsls)),
        "jsx" => Some(("javascriptreact", ServerKind::Vtsls)),
        "ts" | "mts" | "cts" => Some(("typescript", ServerKind::Vtsls)),
        "tsx" => Some(("typescriptreact", ServerKind::Vtsls)),
        _ => None,
    }
}
