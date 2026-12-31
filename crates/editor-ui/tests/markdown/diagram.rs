use super::super::worker::{MarkdownEngine, Wake};
use super::*;
use aqua_core::vector::{SvgSource, VectorSource};
use aqua_media::vector::{VectorBudget, rasterize};

#[test]
fn outlined_labels_render_with_bundled_fonts_and_keep_span_colors() {
    let source = outline_text(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text x="4" y="30" font-family="Spline Sans" font-size="20" fill="white">Start<tspan x="100" fill="red">End</tspan></text></svg>"#,
    )
    .unwrap();
    assert!(!source.contains("<text"));
    let raster = rasterize(
        &VectorSource::Svg(Arc::new(SvgSource {
            source: source.into(),
            tint: None,
        })),
        200,
        50,
        VectorBudget::default(),
    )
    .unwrap();
    let count = |start: usize, end: usize, red: bool| {
        raster
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(index, pixel)| {
                (start..end).contains(&(index % 200))
                    && pixel[3] > 128
                    && pixel[0] > 128
                    && if red { pixel[1] == 0 } else { pixel[1] > 128 }
            })
            .count()
    };
    assert!(count(0, 100, false) > 100);
    assert!(count(100, 200, true) > 100);
}

#[test]
fn mermaid_diagrams_outline_labels_in_both_themes() {
    for source in [
        "flowchart LR\nA[Start] -->|next| B[End]",
        "sequenceDiagram\nAlice->>Bob: Hello",
        "classDiagram\nAnimal <|-- Duck",
    ] {
        let drawing = lay_out(source).unwrap();
        for palette in [Palette::Dark, Palette::Light] {
            let svg = paint(source, &drawing, palette).unwrap();
            assert!(!svg.contains("<text"), "{source}");
            assert!(svg.contains("<path"), "{source}");
        }
    }
}

#[cfg(windows)]
fn laid_out_glyphs(group: &usvg::Group, glyphs: &mut Vec<(String, u32)>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => laid_out_glyphs(group, glyphs),
            usvg::Node::Text(text) => glyphs.extend(
                text.layouted()
                    .iter()
                    .flat_map(|span| &span.positioned_glyphs)
                    .map(|glyph| (glyph.text.clone(), glyph.id.0)),
            ),
            usvg::Node::Path(_) | usvg::Node::Image(_) => {}
        }
    }
}

#[cfg(windows)]
#[test]
fn non_latin_mermaid_labels_draw_real_glyphs_from_system_fallbacks() {
    let labels = ["日本語", "한국어", "العربية", "עברית", "Кириллица", "हिन्दी"];
    let source = format!(
        "flowchart LR\nA[{}] --> B[{}]\nB --> C[{}]\nC --> D[{}]\nD --> E[{}]\nE --> F[{}]",
        labels[0], labels[1], labels[2], labels[3], labels[4], labels[5]
    );
    let theme = diagram_theme(ArtisanTheme::for_mode(ThemeMode::Dark));
    let config = LayoutConfig {
        fast_text_metrics: true,
        ..LayoutConfig::default()
    };
    let parsed = parse_mermaid_strict(&source).unwrap();
    let svg = render_svg(
        &compute_layout(&parsed.graph, &theme, &config),
        &theme,
        &config,
    );
    let tree = usvg::Tree::from_str(&svg, &diagram_options()).unwrap();
    let mut glyphs = Vec::new();
    laid_out_glyphs(tree.root(), &mut glyphs);
    let drawn: String = glyphs.iter().map(|(text, _)| text.as_str()).collect();
    for label in labels {
        assert!(
            label.chars().all(|character| drawn.contains(character)),
            "{label} was not laid out: {drawn}"
        );
    }
    let missing: Vec<&str> = glyphs
        .iter()
        .filter(|(text, id)| *id == 0 && !text.trim().is_empty())
        .map(|(text, _)| text.as_str())
        .collect();
    assert!(missing.is_empty(), "drawn as .notdef: {missing:?}");
}

const LEAK_DATA: &str = "EDITOR_UI_DIAGRAM_LEAK_DATA";
const SENTINEL: &str = "PRIVATESENTINEL";

fn leaking_sources() -> [String; 3] {
    [
        format!("sequenceDiagram\nparticipant A\n{SENTINEL}->>A: hello"),
        format!("flowchart LR\nA --> B\nsubgraph {SENTINEL}\nB --> C"),
        format!("%%{{init: {{\"theme\": \"{SENTINEL}\" }}%%\nflowchart LR\nA --> B"),
    ]
}

#[expect(
    clippy::panic,
    reason = "the child crashes on purpose to write its recent log"
)]
fn render_and_crash(data: &std::path::Path) -> ! {
    let log = std::fs::File::create(data.join("editor.log")).unwrap();
    let recent = diagnostics::subscribe("debug", std::sync::Mutex::new(log)).unwrap();
    diagnostics::CrashReporter {
        app: artisan_paths::App::Editor,
        version: "9.9.9 (test)",
        data: data.to_owned(),
        recent,
    }
    .install();
    for source in leaking_sources() {
        assert!(lay_out(&source).is_none(), "{source}");
    }
    panic!("invariant: the test ends here")
}

#[test]
fn a_diagram_that_fails_logs_none_of_its_source() {
    if let Some(data) = std::env::var_os(LEAK_DATA) {
        render_and_crash(std::path::Path::new(&data));
    }
    let test = format!(
        "{}::a_diagram_that_fails_logs_none_of_its_source",
        module_path!().split_once("::").unwrap().1
    );
    let directory = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(LEAK_DATA, directory.path())
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    assert!(!output.status.success(), "the child must crash");
    let log = std::fs::read_to_string(directory.path().join("editor.log")).unwrap();
    assert_eq!(
        log.matches("the diagram shows as its source").count(),
        leaking_sources().len(),
        "each failure is logged: {log}"
    );
    assert!(
        !log.contains(SENTINEL),
        "the log holds diagram source: {log}"
    );
    let reports: Vec<_> = std::fs::read_dir(diagnostics::CrashReporter::folder(directory.path()))
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(reports.len(), 1);
    assert!(
        reports[0].contains("the diagram shows as its source"),
        "the crash report carries the recent log: {}",
        reports[0]
    );
    assert!(
        !reports[0].contains(SENTINEL),
        "the crash report holds diagram source: {}",
        reports[0]
    );
}

fn services<'a>(engine: &'a MarkdownEngine, wake: &'a Wake) -> Services<'a> {
    Services { engine, wake }
}

fn hold_worker(engine: &MarkdownEngine) -> std::sync::mpsc::Sender<()> {
    let (release, held) = std::sync::mpsc::channel();
    engine
        .run(move || {
            held.recv().expect("the test releases the worker");
            std::future::ready(())
        })
        .unwrap();
    release
}

#[test]
fn a_diagram_is_drawn_off_the_ui_thread_in_the_shown_theme_only() {
    let engine = MarkdownEngine::new();
    let mut arrivals = aqua::mailbox::Mailbox::new(std::num::NonZeroUsize::MIN);
    let wake = Wake::new(arrivals.sender());
    let diagram = Diagram::new(&Arc::from("flowchart LR\nA[Start] --> B[Finish]"));
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let release = hold_worker(&engine);
    let shown = diagram.show(theme, services(&engine, &wake));
    assert!(matches!(shown, Shown::Pending));
    release.send(()).unwrap();
    engine.settle();
    assert_eq!(arrivals.drain().len(), 1);
    let Shown::Ready {
        drawing,
        ink: Some(_),
    } = diagram.show(theme, services(&engine, &wake))
    else {
        panic!("the drawing arrived");
    };
    assert!(drawing.summary.contains("Start \u{2192} Finish"));
    let painted = |diagram: &Diagram| {
        diagram
            .inks
            .iter()
            .filter(|ink| ink.get().is_some())
            .count()
    };
    assert_eq!(painted(&diagram), 1);
    let light = ArtisanTheme::for_mode(ThemeMode::Light);
    let release = hold_worker(&engine);
    assert!(matches!(
        diagram.show(light, services(&engine, &wake)),
        Shown::Ready { ink: None, .. }
    ));
    release.send(()).unwrap();
    engine.settle();
    assert!(matches!(
        diagram.show(light, services(&engine, &wake)),
        Shown::Ready { ink: Some(_), .. }
    ));
}

#[test]
fn a_diagram_nobody_shows_any_more_is_not_drawn() {
    let engine = MarkdownEngine::new();
    let mut arrivals = aqua::mailbox::Mailbox::new(std::num::NonZeroUsize::MIN);
    let wake = Wake::new(arrivals.sender());
    let release = hold_worker(&engine);
    let diagram = Diagram::new(&Arc::from("flowchart LR\nA --> B"));
    diagram.show(
        ArtisanTheme::for_mode(ThemeMode::Dark),
        services(&engine, &wake),
    );
    drop(diagram);
    release.send(()).unwrap();
    engine.settle();
    assert!(arrivals.drain().is_empty());
}

#[test]
fn a_tall_sequence_keeps_the_end_of_the_conversation() {
    let mut source = "sequenceDiagram\nparticipant A\nparticipant B\n".to_owned();
    source.push_str(&"A->>B: Reading\n".repeat(525));
    source.push_str("B->>A: Finished\n");
    let diagram = lay_out(&source).expect("tall diagram");
    assert!(diagram.height > 8192.0);
    assert!(diagram.summary.contains("Finished"));
}

#[test]
fn undated_gantt_tasks_use_the_previous_end_and_keep_decimal_weeks() {
    for date in ["2024-05-10", "2024/05/10", "2024.05.10"] {
        let source =
            format!("gantt\nStart :a, {date}, 1d\nNext :1.5w\nFollow :1w\nOverlap :after a, 2d");
        let parsed = parse_mermaid_strict(&source).unwrap();
        let next = &parsed.graph.gantt_tasks[1];
        assert!(next.start.is_none());
        assert_eq!(next.duration.as_deref(), Some("1.5w"));
        let layout = compute_layout(
            &parsed.graph,
            &Theme::mermaid_default(),
            &LayoutConfig::default(),
        );
        let mermaid_rs_renderer::layout::DiagramData::Gantt(chart) = layout.diagram else {
            panic!("a Gantt chart")
        };
        assert_eq!(chart.tasks.len(), 4);
        for (task, (expected, days)) in chart.tasks.iter().zip([
            (19_853.0, 1.0),
            (19_854.0, 10.5),
            (19_864.5, 7.0),
            (19_854.0, 2.0),
        ]) {
            assert!((task.start - expected).abs() < 0.001, "{task:?}");
            assert!((task.duration - days).abs() < 0.001, "{task:?}");
        }
    }
}

#[test]
fn sankey_columns_and_both_ends_of_each_flow_fit_without_overlapping() {
    for flows in [
        "A,C,10\nB,C,10",
        "A,B,4\nA,C,6",
        "A,B,3\nC,D,5",
        "A,B,6\nA,C,4\nB,D,6\nC,D,4",
    ] {
        let source = format!("sankey\n{flows}");
        let parsed = parse_mermaid_strict(&source).unwrap();
        let layout = compute_layout(
            &parsed.graph,
            &Theme::mermaid_default(),
            &LayoutConfig::default(),
        );
        let mermaid_rs_renderer::layout::DiagramData::Sankey(chart) = layout.diagram else {
            panic!("a Sankey chart")
        };
        assert_eq!(chart.links.len(), flows.lines().count());
        for (idx, node) in chart.nodes.iter().enumerate() {
            for other in &chart.nodes[..idx] {
                assert!(
                    node.rank != other.rank
                        || node.y >= other.y + other.height
                        || other.y >= node.y + node.height,
                    "{node:?} overlaps {other:?}"
                );
            }
            let mut full_side = 0.0_f32;
            for outbound in [false, true] {
                let mut spans = chart
                    .links
                    .iter()
                    .filter_map(|flow| {
                        let (id, center) = if outbound {
                            (&flow.source, flow.start.1)
                        } else {
                            (&flow.target, flow.end.1)
                        };
                        (id == &node.id).then_some((
                            center - flow.thickness / 2.0,
                            center + flow.thickness / 2.0,
                        ))
                    })
                    .collect::<Vec<_>>();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut top = node.y;
                for (begin, end) in spans {
                    assert!(
                        (begin - top).abs() < 0.001
                            && end <= node.y + node.height + 0.001
                            && end > begin
                    );
                    top = end;
                }
                full_side = full_side.max(top - node.y);
            }
            assert!((full_side - node.height).abs() < 0.001);
        }
    }
}

#[test]
fn continued_timeline_events_stay_under_their_own_section_and_period() {
    for direction in ["LR", "TD"] {
        let input = format!(
            "timeline {direction}\n  title Launch\n  : Orphan\n  section Pilot\n  2020 : First\n\n    : Second\n  2021 : Third\n  section Rollout\n    : Missing\n  2020 : Fourth"
        );
        let parsed = parse_mermaid_strict(&input).unwrap();
        let events = &parsed.graph.timeline.events;
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].events, ["First", "Second"]);
        assert_eq!(events[1].events, ["Third"]);
        assert_eq!(events[2].events, ["Fourth"]);
        let theme = Theme::mermaid_default();
        let config = LayoutConfig::default();
        let layout = compute_layout(&parsed.graph, &theme, &config);
        let svg = render_svg(&layout, &theme, &config);
        for name in ["Pilot", "Rollout", "First", "Second", "Third", "Fourth"] {
            assert_eq!(svg.matches(name).count(), 1, "{direction} missing {name}");
        }
        let mermaid_rs_renderer::layout::DiagramData::Timeline(chart) = layout.diagram else {
            panic!("a timeline")
        };
        let [first, second] = chart.sections.as_slice() else {
            panic!("two sections")
        };
        if direction == "LR" {
            assert!(first.x + first.width <= second.x && second.y + second.height < chart.line_y);
        } else {
            assert!(first.y + first.height <= chart.events[0].y);
            assert!(
                second.y > chart.events[1].y + chart.events[1].height
                    && second.y + second.height <= chart.events[2].y
            );
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the test diagrams fit in a small positive integer viewport"
)]
fn render_chart(source: &str, mode: ThemeMode) -> (Layout, aqua_media::vector::RasterizedVector) {
    let parsed = parse_mermaid_strict(source).unwrap();
    let theme = diagram_theme(ArtisanTheme::for_mode(mode));
    let config = LayoutConfig::default();
    let layout = compute_layout(&parsed.graph, &theme, &config);
    let svg = outline_text(&render_svg(&layout, &theme, &config)).unwrap();
    let raster = rasterize(
        &VectorSource::Svg(Arc::new(SvgSource {
            source: svg.into(),
            tint: None,
        })),
        layout.width.ceil() as u32,
        layout.height.ceil() as u32,
        VectorBudget::default(),
    )
    .unwrap();
    (layout, raster)
}

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "all pixels in the test surface fit within f32 precision"
)]
fn sankey_names_and_values_remain_visible_beside_their_own_streams() {
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        for flows in [
            "East,Market,10\nWest,Market,10",
            "East,Market,1\nWest,Market,99\nSouth,Market,1",
        ] {
            let (layout, raster) = render_chart(&format!("sankey\n{flows}"), mode);
            let mermaid_rs_renderer::layout::DiagramData::Sankey(chart) = layout.diagram else {
                panic!("a Sankey chart")
            };
            assert_eq!(chart.nodes.len(), flows.lines().count() + 1);
            let width = raster.width as usize;
            for node in chart.nodes {
                let middle = node.y + node.height / 2.0;
                for (top, bottom) in [(middle - 17.0, middle), (middle, middle + 17.0)] {
                    let visible = raster.pixels.as_chunks::<4>().0.iter().enumerate().any(
                        |(index, pixel)| {
                            let x = (index % width) as f32;
                            let y = (index / width) as f32;
                            let offset = if node.rank == 0 {
                                x - node.x - node.width
                            } else {
                                node.x - x
                            };
                            (3.0..68.0).contains(&offset)
                                && (top..bottom).contains(&y)
                                && pixel[3] > 235
                                && match mode {
                                    ThemeMode::Dark => pixel[..3].iter().all(|c| *c > 210),
                                    ThemeMode::Light => pixel[..3].iter().all(|c| *c < 54),
                                }
                        },
                    );
                    assert!(
                        visible,
                        "missing text beside {} from {top} to {bottom}",
                        node.label
                    );
                }
            }
        }
    }
}

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "all pixels in the test surface fit within f32 precision"
)]
fn timeline_text_stands_out_against_the_card_in_both_color_modes() {
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let (layout, raster) = render_chart("timeline\n2026 : Milestone", mode);
        let width = raster.width;
        let mermaid_rs_renderer::layout::DiagramData::Timeline(chart) = layout.diagram else {
            panic!("a timeline")
        };
        let card = &chart.events[0];
        let brightness = raster
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(index, pixel)| {
                let x = (index % width as usize) as f32 - card.x;
                let y = (index / width as usize) as f32 - card.y;
                (x > 3.0
                    && x < card.width - 3.0
                    && y > 3.0
                    && y < card.height - 3.0
                    && pixel[3] > 200)
                    .then(|| u16::from(pixel[0]) + u16::from(pixel[1]) + u16::from(pixel[2]))
            })
            .collect::<Vec<_>>();
        let range = brightness.iter().max().unwrap() - brightness.iter().min().unwrap();
        assert!(range > 340, "the glyphs and the card blend together");
    }
}

#[test]
fn sequence_validation_distinguishes_activation_markers_from_misspelled_actors() {
    for header in ["", "---\ntitle: Flow\n---\n"] {
        let source = format!(
            "{header}sequenceDiagram\nparticipant Client\nparticipant Worker\nClient->>+Worker: Start\nWorker-->>-Client: Done"
        );
        let parsed = parse_mermaid_strict(&source).unwrap();
        let [open, close] = parsed.graph.sequence_activations.as_slice() else {
            panic!("a paired activation")
        };
        assert_eq!(open.participant, "Worker");
        assert_eq!(close.participant, open.participant);
        assert!(
            matches!(parse_mermaid_strict(&source.replace("+Worker:", "+Workre:")),Err(mermaid_rs_renderer::ParseError::UnknownParticipant{name,line,..}) if name=="Workre" && line==4+u32::try_from(header.lines().count()).unwrap())
        );
    }
}

#[test]
fn entity_diagrams_keep_attribute_types_names_and_primary_keys_before_outlining() {
    let source =
        "erDiagram\n    ORDERS {\n        uuid order_id PK\n        decimal price_paid\n    }";
    let parsed = parse_mermaid_strict(source).unwrap();
    for fast_text_metrics in [true, false] {
        let theme = diagram_theme(ArtisanTheme::for_mode(ThemeMode::Dark));
        let config = LayoutConfig {
            fast_text_metrics,
            ..LayoutConfig::default()
        };
        let layout = compute_layout(&parsed.graph, &theme, &config);
        let svg = render_svg(&layout, &theme, &config);
        for label in ["uuid", "order_id", "PK", "decimal", "price_paid"] {
            assert!(svg.contains(&format!(">{label}<")), "lost {label} in {svg}");
        }
    }
}
