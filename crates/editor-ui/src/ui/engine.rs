use crate::ui::theme::{ArtisanTheme, Oklch, ThemeMode};
use artisan_api::EngineId;
use editor_assets::AssetId;

pub fn engine_icon(theme: &ArtisanTheme, engine: EngineId) -> AssetId {
    match engine {
        EngineId::Claude => AssetId::SVGL_CLAUDE_AI,
        EngineId::Codex => AssetId::SVGL_OPENAI,
        EngineId::OpenCode if theme.colors.mode == ThemeMode::Dark => AssetId::BRANDS_OPENCODE,
        EngineId::OpenCode => AssetId::BRANDS_OPENCODE_LIGHT,
        EngineId::Antigravity => AssetId::SVGL_ANTIGRAVITY,
    }
}

pub fn engine_glyph(theme: &ArtisanTheme, engine: EngineId) -> (AssetId, Oklch) {
    match engine {
        EngineId::Codex => (AssetId::SVGL_OPENAI, theme.colors.text),
        EngineId::OpenCode => (AssetId::BRANDS_OPENCODE_FOREGROUND, theme.colors.text),
        EngineId::Claude | EngineId::Antigravity => {
            (engine_icon(theme, engine), theme.colors.text_muted)
        }
    }
}

pub fn engine_accent(theme: &ArtisanTheme, engine: EngineId) -> aqua::style::Hsla {
    engine_color(theme, engine).to_reference_paint()
}

pub fn engine_color(theme: &ArtisanTheme, engine: EngineId) -> Oklch {
    match engine {
        EngineId::Claude => theme.colors.claude,
        EngineId::Codex => theme.colors.text,
        EngineId::OpenCode => theme.colors.gray.step(9),
        EngineId::Antigravity => theme.colors.antigravity,
    }
}
