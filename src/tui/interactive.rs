use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum InteractiveHarness {
    Codex,
    Antigravity,
    OpenCode,
    Muse,
    Claude,
    Copilot,
}

#[derive(Debug, Clone, Copy)]
struct InteractiveHarnessInfo {
    harness: InteractiveHarness,
    kind: HarnessKind,
}

const INTERACTIVE_AGENT_INFOS: &[InteractiveHarnessInfo] = &[
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Codex,
        kind: HarnessKind::Codex,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Antigravity,
        kind: HarnessKind::Antigravity,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::OpenCode,
        kind: HarnessKind::OpenCode,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Muse,
        kind: HarnessKind::Muse,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Claude,
        kind: HarnessKind::Claude,
    },
    InteractiveHarnessInfo {
        harness: InteractiveHarness::Copilot,
        kind: HarnessKind::Copilot,
    },
];

impl InteractiveHarness {
    pub(super) fn all() -> impl Iterator<Item = Self> {
        INTERACTIVE_AGENT_INFOS.iter().map(|info| info.harness)
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "codex" => Some(Self::Codex),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "opencode" => Some(Self::OpenCode),
            "copilot" => Some(Self::Copilot),
            "muse" => Some(Self::Muse),
            "claude" => Some(Self::Claude),
            _ => None,
        }
    }

    pub(super) fn id(self) -> &'static str {
        self.harness_kind().harness_id()
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn command(self) -> &'static str {
        self.harness_kind().command_name()
    }

    pub(super) fn label(self) -> &'static str {
        self.harness_kind().display_name()
    }

    pub(super) fn harness_kind(self) -> HarnessKind {
        self.info().kind
    }

    pub(super) fn supports_text_files(self) -> bool {
        matches!(self, Self::Claude | Self::OpenCode)
    }
    pub(super) fn is_acp(self) -> bool {
        self.harness_kind().is_acp()
    }

    fn info(self) -> &'static InteractiveHarnessInfo {
        INTERACTIVE_AGENT_INFOS
            .iter()
            .find(|info| info.harness == self)
            .expect("all interactive harnesses have metadata")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InteractivePreset {
    #[default]
    Default,
    Plan,
    Review,
}

#[derive(Debug, Clone, Copy)]
struct InteractivePresetInfo {
    preset: InteractivePreset,
    id: &'static str,
    label: &'static str,
}

const INTERACTIVE_PRESET_INFOS: &[InteractivePresetInfo] = &[
    InteractivePresetInfo {
        preset: InteractivePreset::Default,
        id: "default",
        label: "Default",
    },
    InteractivePresetInfo {
        preset: InteractivePreset::Plan,
        id: "plan",
        label: "Plan",
    },
    InteractivePresetInfo {
        preset: InteractivePreset::Review,
        id: "review",
        label: "Review",
    },
];

impl InteractivePreset {
    pub(super) fn persistent(self) -> Self {
        if self == Self::Review {
            Self::Default
        } else {
            self
        }
    }
    pub(super) fn all() -> impl Iterator<Item = Self> {
        INTERACTIVE_PRESET_INFOS.iter().map(|info| info.preset)
    }

    pub(super) fn from_id(id: &str) -> Option<Self> {
        INTERACTIVE_PRESET_INFOS
            .iter()
            .find_map(|info| (info.id == id).then_some(info.preset))
    }

    pub(super) fn id(self) -> &'static str {
        self.info().id
    }

    pub(super) fn label(self) -> &'static str {
        self.info().label
    }

    pub(super) fn read_only_intent(self) -> bool {
        matches!(self, Self::Plan | Self::Review)
    }

    fn info(self) -> &'static InteractivePresetInfo {
        INTERACTIVE_PRESET_INFOS
            .iter()
            .find(|info| info.preset == self)
            .expect("all interactive presets have metadata")
    }
}

pub(super) fn encode_key_for_pty(key: KeyEvent) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if key.modifiers.contains(KeyModifiers::ALT) {
        bytes.push(0x1b);
    }

    match key.code {
        KeyCode::Char(ch) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let code = ctrl_char_byte(ch)?;
            bytes.push(code);
        }
        KeyCode::Char(ch) => {
            let mut buffer = [0_u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        }
        KeyCode::Enter => bytes.push(b'\r'),
        KeyCode::Backspace => bytes.push(0x7f),
        KeyCode::Tab => bytes.push(b'\t'),
        KeyCode::BackTab => bytes.extend_from_slice(b"\x1b[Z"),
        KeyCode::Esc => bytes.push(0x1b),
        KeyCode::Left => bytes.extend_from_slice(b"\x1b[D"),
        KeyCode::Right => bytes.extend_from_slice(b"\x1b[C"),
        KeyCode::Up => bytes.extend_from_slice(b"\x1b[A"),
        KeyCode::Down => bytes.extend_from_slice(b"\x1b[B"),
        KeyCode::Home => bytes.extend_from_slice(b"\x1b[H"),
        KeyCode::End => bytes.extend_from_slice(b"\x1b[F"),
        KeyCode::PageUp => bytes.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => bytes.extend_from_slice(b"\x1b[6~"),
        KeyCode::Delete => bytes.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => bytes.extend_from_slice(b"\x1b[2~"),
        KeyCode::F(number) => bytes.extend_from_slice(function_key_sequence(number)?),
        _ => return None,
    }
    Some(bytes)
}

pub(super) fn ctrl_char_byte(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' => Some((ch as u8) - b'a' + 1),
        'A'..='Z' => Some((ch as u8) - b'A' + 1),
        ' ' => Some(0),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

pub(super) fn function_key_sequence(number: u8) -> Option<&'static [u8]> {
    match number {
        1 => Some(b"\x1bOP"),
        2 => Some(b"\x1bOQ"),
        3 => Some(b"\x1bOR"),
        4 => Some(b"\x1bOS"),
        5 => Some(b"\x1b[15~"),
        6 => Some(b"\x1b[17~"),
        7 => Some(b"\x1b[18~"),
        8 => Some(b"\x1b[19~"),
        9 => Some(b"\x1b[20~"),
        10 => Some(b"\x1b[21~"),
        11 => Some(b"\x1b[23~"),
        12 => Some(b"\x1b[24~"),
        _ => None,
    }
}

pub(super) fn interactive_transcript_dir(base: &Utf8Path) -> Utf8PathBuf {
    forgra_root(base).join("interactive")
}
