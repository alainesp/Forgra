use super::*;

pub(super) fn onboarding_setup_body_lines(
    app: &mut TuiApp,
    width: u16,
    height: u16,
) -> Vec<String> {
    app.onboarding
        .as_mut()
        .unwrap()
        .set_step(OnboardingStep::Models);
    let buffer = render_to_buffer(app, width, height);
    let body = onboarding_body_hit(app).body_area;
    buffer_area_text(&buffer, body)
        .lines()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

pub(super) fn onboarding_role_profiles_lines(lines: &[String]) -> Vec<String> {
    let heading = lines
        .iter()
        .position(|line| line.trim() == "Role profiles")
        .unwrap_or_else(|| panic!("{lines:#?}"));
    let end = lines[heading + 1..]
        .iter()
        .position(|line| line.trim() == "Plan difficulty profiles")
        .map(|offset| heading + 1 + offset)
        .unwrap_or(lines.len());
    let mut table = lines[heading + 1..end].to_vec();
    while table.last().is_some_and(|line| line.trim().is_empty()) {
        table.pop();
    }
    table
}

pub(super) fn onboarding_setup_test_catalog(primary_harness: HarnessKind) -> HarnessCatalog {
    let mut catalog = HarnessCatalog::with_static_fallbacks();
    match primary_harness {
        HarnessKind::Codex => {
            catalog.harnesses.insert(
                HarnessKind::Codex,
                HarnessCatalogEntry {
                    models: vec![
                        HarnessModel {
                            value: "gpt-6.3-astra".to_owned(),
                            display: None,
                            is_default: true,
                            context_window_tokens: None,
                            input_modalities: None,
                            efforts: ["low", "medium", "high", "xhigh"]
                                .into_iter()
                                .map(str::to_owned)
                                .collect(),
                            default_effort: Some("medium".to_owned()),
                            codex_fast: CodexFastCapability::Unknown,
                            codex_ultrafast: CodexFastCapability::Unknown,
                        },
                        HarnessModel::plain("gpt-6.2-sol"),
                    ],
                    fallback_efforts: ["low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    ..Default::default()
                },
            );
        }
        HarnessKind::Antigravity => {
            catalog.harnesses.insert(
                HarnessKind::Antigravity,
                HarnessCatalogEntry {
                    models: vec![HarnessModel {
                        value: "Gemini 4 Neon".to_owned(),
                        display: None,
                        is_default: true,
                        context_window_tokens: None,
                        input_modalities: None,
                        efforts: ["Low", "Medium", "High"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        default_effort: Some("High".to_owned()),
                        codex_fast: CodexFastCapability::Unknown,
                        codex_ultrafast: CodexFastCapability::Unknown,
                    }],
                    ..Default::default()
                },
            );
        }
        HarnessKind::OpenCode => {
            catalog.harnesses.insert(
                HarnessKind::OpenCode,
                HarnessCatalogEntry {
                    models: vec![HarnessModel::plain("opencode-go/other-model")],
                    ..Default::default()
                },
            );
        }
        _ => {}
    }
    catalog
}

pub(super) fn onboarding_click(app: &mut TuiApp, action: OnboardingAction) {
    render_to_buffer(app, 140, 40);
    let rect = app
        .layout
        .onboarding_actions
        .iter()
        .find(|(_, a)| *a == action)
        .unwrap_or_else(|| panic!("{action:?} missing"))
        .0;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rect.x,
        rect.y,
    ));
}
