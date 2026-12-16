use editor_ui::theme::{ArtisanTheme, Contrast, Oklch, ThemeMode};

fn luminance(color: Oklch) -> f64 {
    let srgb = color.to_srgb();
    let linear = |channel: f32| {
        let channel = f64::from(channel);
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.0722f64.mul_add(
        linear(srgb.b),
        0.7152f64.mul_add(linear(srgb.g), 0.2126 * linear(srgb.r)),
    )
}

fn ratio(foreground: Oklch, background: Oklch) -> f64 {
    let (a, b) = (luminance(foreground), luminance(background));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn failures(contrast: Contrast, text_floor: f64, ring_floor: f64) -> Vec<String> {
    let mut failed = Vec::new();
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let colors = ArtisanTheme::for_mode_and_contrast(mode, contrast).colors;
        let grounds = [
            ("background", colors.background),
            ("surface", colors.surface),
            ("raised", colors.raised),
        ];
        let inks = [
            ("text", colors.text, text_floor),
            ("text_muted", colors.text_muted, text_floor),
            ("text_faint", colors.text_faint, text_floor),
            ("link", colors.link, text_floor),
            ("ring", colors.ring, ring_floor),
            ("red.text", colors.red.text, text_floor),
            ("amber.text", colors.amber.text, text_floor),
            ("green.text", colors.green.text, text_floor),
            ("destructive_text", colors.destructive_text, text_floor),
            ("favourite", colors.favourite, text_floor),
            ("mention_command", colors.mention_command, text_floor),
            ("banner_info.text", colors.banner_info.text, text_floor),
            (
                "banner_warning.text",
                colors.banner_warning.text,
                text_floor,
            ),
            (
                "banner_success.text",
                colors.banner_success.text,
                text_floor,
            ),
            ("banner_error.text", colors.banner_error.text, text_floor),
        ];
        for (ink_name, ink, floor) in inks {
            for (ground_name, ground) in grounds {
                let measured = ratio(ink, ground);
                if measured < floor {
                    failed.push(format!(
                        "{mode:?} {ink_name} on {ground_name}: {measured:.2} < {floor}"
                    ));
                }
            }
        }
        let pairs = [
            ("red.text", colors.red.text, "red.bg", colors.red.bg),
            ("amber.text", colors.amber.text, "amber.bg", colors.amber.bg),
            ("green.text", colors.green.text, "green.bg", colors.green.bg),
            (
                "banner_info.text",
                colors.banner_info.text,
                "banner_info.bg",
                colors.banner_info.bg,
            ),
            (
                "banner_warning.text",
                colors.banner_warning.text,
                "banner_warning.bg",
                colors.banner_warning.bg,
            ),
            (
                "banner_success.text",
                colors.banner_success.text,
                "banner_success.bg",
                colors.banner_success.bg,
            ),
            (
                "banner_error.text",
                colors.banner_error.text,
                "banner_error.bg",
                colors.banner_error.bg,
            ),
            (
                "red.contrast",
                colors.red.contrast,
                "red.solid",
                colors.red.solid,
            ),
            (
                "destructive_contrast",
                colors.destructive_contrast,
                "destructive",
                colors.destructive,
            ),
            (
                "destructive_contrast",
                colors.destructive_contrast,
                "destructive_hover",
                colors.destructive_hover,
            ),
        ];
        for (ink_name, ink, ground_name, ground) in pairs {
            let measured = ratio(ink, ground);
            if measured < text_floor {
                failed.push(format!(
                    "{mode:?} {ink_name} on {ground_name}: {measured:.2} < {text_floor}"
                ));
            }
        }
    }
    failed
}

#[test]
fn text_and_focus_tokens_meet_wcag_aa_on_every_surface() {
    assert_eq!(failures(Contrast::Standard, 4.5, 3.0), Vec::<String>::new());
}

#[test]
fn the_high_contrast_palette_meets_wcag_aaa() {
    assert_eq!(failures(Contrast::High, 7.0, 4.5), Vec::<String>::new());
}
