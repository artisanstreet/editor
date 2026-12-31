use super::close;
use editor_ui::kit::{Media, Picker, Surface, Tone, Tooltip};

const ALL: [Surface; 18] = [
    Surface::Menu,
    Surface::Picker(Picker::List),
    Surface::Picker(Picker::Sheet),
    Surface::Picker(Picker::Group),
    Surface::Tooltip(Tooltip::Brief),
    Surface::Tooltip(Tooltip::Card),
    Surface::Dialog,
    Surface::Card,
    Surface::Inset,
    Surface::Code,
    Surface::Composer,
    Surface::Field,
    Surface::Media(Media::Frame),
    Surface::Media(Media::Thumb),
    Surface::Callout(Tone::Neutral),
    Surface::Callout(Tone::Danger),
    Surface::Pill(24.0),
    Surface::Bubble,
];

#[test]
fn text_only_surfaces_keep_text_off_the_corner_curve() {
    for surface in ALL {
        if surface.child_radius().is_none() && surface.padding().is_some() {
            let curve = surface.radius_px() * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
            assert!(
                surface.padding_px() >= curve,
                "{surface:?} lets text clip the corner: padding {} < {curve}",
                surface.padding_px()
            );
        }
    }
}

#[test]
fn a_banded_card_keeps_the_card_padding_outside_and_none_at_its_seams() {
    use editor_ui::kit::surface::band::Band;
    let card = Surface::Card.padding_px();
    let stack = [
        Band::of(true, false),
        Band::of(false, false),
        Band::of(false, true),
    ];
    assert_eq!(
        stack,
        [Band::First, Band::Middle, Band::Last],
        "position picks the band"
    );
    let outside = stack[0].padding().top + stack[2].padding().bottom;
    assert!(
        close(outside, 2.0 * card),
        "the stack's ends carry the card padding"
    );
    let seams = stack
        .windows(2)
        .map(|pair| pair[0].padding().bottom + pair[1].padding().top)
        .sum::<f32>();
    assert!(close(seams, 0.0), "bands meet without padding between them");
    assert!(
        stack
            .iter()
            .all(|band| close(band.padding().left, card) && close(band.padding().right, card)),
        "every band keeps the card's side padding"
    );
    assert_eq!(
        Band::of(true, true).padding(),
        Band::Only.inset(card),
        "a lone band is a whole card"
    );
    let corners = Band::Middle.corners(Surface::Card.radius_px());
    assert!(
        close(corners.top_left + corners.bottom_right, 0.0),
        "a middle band is square"
    );
}

#[expect(
    clippy::disallowed_types,
    reason = "the renderer reports the fill as an Aqua paint value"
)]
fn painted_fill(
    surface: Surface,
    theme: &editor_ui::theme::ArtisanTheme,
) -> aqua_core::BackgroundPaint {
    use aqua_core::{BackgroundPaint, DisplayItem};
    use aqua_ui::element::Container;
    let content = Container::new().width(160.0).height(80.0).build();
    let element = surface.build(theme, vec![content]);
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(move |_| element).expect("mount the surface");
    app.set_viewport(400.0, 200.0, 1.0);
    app.build_frame().expect("lay out the surface");
    let scene = app.tree_mut().emit_scene();
    assert!(
        !scene.iter().any(|(_, item)| matches!(
            item,
            DisplayItem::BackdropBlurRounded { .. }
                | DisplayItem::BackdropBlurPath { .. }
                | DisplayItem::BackdropBlur { .. }
        )),
        "{surface:?} must not sample the content behind it"
    );
    let fill = scene
        .iter()
        .find_map(|(_, item)| {
            if let DisplayItem::BackgroundPaint { background, .. } = item {
                Some(*background)
            } else {
                None
            }
        })
        .expect("the surface covers the content behind it");
    let opaque = match fill {
        BackgroundPaint::Solid(color) => close(color.a, 1.0),
        BackgroundPaint::LinearGradient { stops, .. } => {
            stops.iter().all(|stop| close(stop.color.a, 1.0))
        }
    };
    assert!(opaque, "{surface:?} lets the page show through");
    fill
}

#[test]
fn floating_cards_cover_the_page_and_stand_apart_from_their_host() {
    use editor_ui::theme::{ArtisanTheme, Contrast, ThemeMode};
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        for contrast in [Contrast::Standard, Contrast::High] {
            let theme = ArtisanTheme::for_mode_and_contrast(mode, contrast);
            let card = painted_fill(Surface::Card, theme);
            let inset = painted_fill(Surface::Inset, theme);
            for surface in [
                Surface::Menu,
                Surface::Picker(Picker::Sheet),
                Surface::Tooltip(Tooltip::Brief),
                Surface::Pill(32.0),
            ] {
                let fill = painted_fill(surface, theme);
                assert_ne!(fill, inset, "{surface:?} blends into its host");
                assert_eq!(fill, card);
            }
            for surface in [
                Surface::Picker(Picker::List),
                Surface::Picker(Picker::Group),
                Surface::Tooltip(Tooltip::Card),
                Surface::Dialog,
                Surface::Composer,
            ] {
                let fill = painted_fill(surface, theme);
                assert_ne!(fill, card, "{surface:?} blends into its host");
                assert_eq!(fill, inset);
            }
        }
    }
}
