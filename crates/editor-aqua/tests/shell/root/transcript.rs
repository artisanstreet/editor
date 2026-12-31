use super::{keyed, wide};
use aqua::Application;
use aqua::prelude::WindowEvent;
use aqua_core::{InputEvent, Rect, ScrollDelta};
use artisan_api::{
    EngineId, Event, Item, ItemKind, ItemsPage, McpServerIssue, McpServerOrigin, McpServerProblem,
    NoticeKind, Phase, Run, RunOutcome, RunState, Seat, TextContent, Usage, WorkSpan,
};
use editor_aqua::conversation::controller::Conversation;
use editor_aqua::conversation::fold::{RowKey, Slot};
use editor_aqua::conversation::view::transcript::content_key;
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::application::{NotificationStart, SectionViews, ShellApplication};
use editor_aqua::shell::root::RootViews;
use editor_aqua::shell::wheel::keyed_node;
use editor_aqua::ui::text::wheel_glide::{WheelGlide, WheelInput};
use std::time::Duration;
use test_support::clock::ManualClock;
use test_support::editor::forge::StubForge;
use test_support::editor::shell::{Motion, ThreadShell, headless, window_id};
use test_support::items::{assistant_reply, item, read_tool, user_message};
use test_support::wait::{LIVENESS, wait_until};

const LIST: &str = "conversation-transcript";
const HISTORY: &str = "/threads/thread/transcript";

pub(super) struct Reader {
    pub(super) app: ShellApplication<RootViews>,
    pub(super) runtime: aqua::Aqua,
    clock: std::sync::Arc<ManualClock>,
    pub(super) forge: StubForge,
    frame: u64,
    _directory: tempfile::TempDir,
}

#[derive(Debug)]
pub(super) struct Screen {
    clip: Rect,
    offset: f32,
    maximum: f32,
    rows: Vec<(RowKey, Rect)>,
}

impl Screen {
    #[track_caller]
    fn moved_by(&self, next: &Self, distance: f32) {
        let mut shared = 0;
        for (key, rect) in &self.rows {
            let expected = rect.y - distance;
            if expected + rect.h <= next.clip.y + 1.0 || expected >= next.clip.y + next.clip.h - 1.0
            {
                continue;
            }
            let shown = next.rows.iter().find(|(name, _)| name == key);
            assert!(
                shown.is_some_and(|(_, actual)| (actual.y - expected).abs() < 0.05),
                "{key:?} should move by {distance} to {expected}, was {shown:?}\n{self:?}\n{next:?}"
            );
            shared += 1;
        }
        assert!(
            shared > 0,
            "no common content between {self:?} and {next:?}"
        );
    }
}

impl Reader {
    fn publish_finish(&self) {
        self.forge.publish(Event::Run {
            run: turn(RunState::Finished {
                outcome: RunOutcome::Done,
                error: None,
                ended_at: 1_700_000_000_000,
            }),
        });
    }

    fn wait_for_closing_animation(&mut self) {
        self.publish_finish();
        wait_until("the turn to finish", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            self.conversation().disclosures.active()
        });
    }
    pub(super) fn open(page: ItemsPage, motion: Motion) -> Self {
        Self::at_scale(page, motion, 1.0)
    }

    fn at_scale(page: ItemsPage, motion: Motion, scale: f32) -> Self {
        Self::on_thread("thread", 1120.0, page, motion, scale)
    }

    pub(super) fn beside_a_panel(thread: &str, mut page: ItemsPage) -> Self {
        for item in &mut page.items {
            item.thread_id = thread.into();
        }
        Self::on_thread(thread, 1600.0, page, Motion::Reduced, 1.0)
    }

    fn on_thread(thread: &str, width: f32, page: ItemsPage, motion: Motion, scale: f32) -> Self {
        let clock = ManualClock::starting_at(1_700_000_000_000);
        let mut opened = ThreadShell::open_at("host", thread, motion, clock.clock());
        let mut window = wide(&mut opened, width);
        window.scale_factor = f64::from(scale);
        opened
            .resources
            .ui
            .tree_mut()
            .set_layout_pixel_scale(Some(scale));
        opened.resources.ui.set_viewport(width, 700.0, scale);
        let forge = opened.forge.take().unwrap();
        forge
            .take("GET", &format!("/threads/{thread}/transcript"))
            .respond(page);
        wait_until("the latest messages", LIVENESS, || {
            opened
                .shell
                .entry
                .workspace_mut()
                .unwrap()
                .conversation_mut()
                .drain(&mut opened.shell.core)
        });
        let mut runtime = headless(window);
        let mut app = ShellApplication::new(
            EditorFiles {
                dir: opened.directory.path().to_owned(),
            },
            opened.resources,
            RootViews::default(),
        );
        app.shell = opened.shell;
        app.initial = None;
        app.notifications_start = NotificationStart::Disabled;
        runtime.dispatch_start(&mut app, window_id());
        let mut reader = Self {
            app,
            runtime,
            clock,
            forge,
            frame: 0,
            _directory: opened.directory,
        };
        for _ in 0..12 {
            reader.draw(Duration::from_millis(120));
            if !reader.conversation().is_landing() {
                break;
            }
        }
        assert!(!reader.conversation().is_landing());
        reader.draw(Duration::from_millis(120));
        assert_eq!(
            reader.app.ui.ui().host().motion().reduced_motion(),
            match motion {
                Motion::Full => aqua_ui::motion::ReducedMotion::Full,
                Motion::Reduced => aqua_ui::motion::ReducedMotion::Reduce,
            }
        );
        reader
    }

    pub(super) fn conversation(&mut self) -> &mut Conversation {
        self.app
            .shell
            .entry
            .workspace_mut()
            .unwrap()
            .conversation_mut()
    }

    fn screen(&mut self) -> Screen {
        let ui = self.app.ui.ui();
        let node = keyed_node(ui, LIST).unwrap();
        let clip = keyed(ui, LIST).unwrap();
        let rows = self
            .app
            .shell
            .entry
            .workspace_mut()
            .unwrap()
            .conversation_mut()
            .rows
            .iter()
            .filter_map(|(row, _)| {
                let key = row.key();
                let id = ui
                    .tree()
                    .last_node_with_key(aqua_ui::tree::hash_key(content_key(&key)))?;
                let rect = ui.tree().visual_rect(id)?;
                (!rect.intersect(clip).is_empty()).then_some((key, rect))
            })
            .collect();
        Screen {
            clip,
            offset: ui.tree().scroll_offset(node).unwrap().y,
            maximum: (ui.tree().content_size(node).unwrap().h - clip.h).max(0.0),
            rows,
        }
    }

    pub(super) fn draw(&mut self, elapsed: Duration) -> Screen {
        self.clock.advance(elapsed);
        self.draw_at(self.runtime.clock() + elapsed)
    }

    pub(super) fn present(&mut self, elapsed: Duration) {
        self.clock.advance(elapsed);
        self.present_at(self.runtime.clock() + elapsed);
    }

    fn draw_at(&mut self, now: aqua::Instant) -> Screen {
        self.present_at(now);
        self.screen()
    }

    fn present_at(&mut self, now: aqua::Instant) {
        let id = window_id();
        let window = self.runtime.observed(id).unwrap().clone();
        self.runtime.dispatch_wake(&mut self.app, id);
        aqua::run_headless_externals(&mut self.app, &window, now);
        self.app.prepare_accessibility(&window, now);
        self.app.build_scene(&window, now);
        self.runtime.flush_output(&mut self.app, id);
        self.frame += 1;
        self.runtime
            .dispatch_frame_completed(&mut self.app, id, self.frame);
    }

    fn animate(&mut self, frames: u32) -> Vec<Screen> {
        const FRAME: Duration = Duration::from_millis(16);
        let id = window_id();
        let start = self.runtime.clock();
        (1..=frames)
            .map(|frame| {
                self.clock.advance(FRAME);
                self.runtime.dispatch_wake(&mut self.app, id);
                self.runtime
                    .draw_ready(&mut self.app, start + FRAME * frame);
                self.app.ui.ui_mut().build_frame().unwrap();
                let screen = self.screen();
                self.frame += 1;
                self.runtime
                    .dispatch_frame_completed(&mut self.app, id, self.frame);
                screen
            })
            .collect()
    }

    fn wheel(&mut self, delta: f32) {
        let event = self.event(ScrollDelta::Pixels { x: 0.0, y: delta });
        self.runtime
            .dispatch_input(&mut self.app, window_id(), &event);
    }

    fn scroll(&mut self, delta: f32) -> Screen {
        self.wheel(delta);
        self.draw(Duration::from_millis(120))
    }

    fn access_scroll(&mut self, y: f64) {
        use aqua_protocol::{A11yAction, A11yActionData, A11yActionRequest, AccessTreeUpdate};

        struct Scroller(Vec<A11yActionRequest>);

        impl aqua::AccessSink for Scroller {
            fn needs_snapshot(&self) -> bool {
                false
            }

            fn apply(&mut self, _: &AccessTreeUpdate) {}

            fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
                std::mem::take(&mut self.0)
            }
        }

        let node = keyed_node(self.app.ui.ui(), LIST).unwrap();
        self.runtime.attach_access(
            window_id(),
            Box::new(Scroller(vec![A11yActionRequest {
                node,
                action: A11yAction::SetScrollOffset,
                data: A11yActionData::ScrollOffset { x: 0.0, y },
            }])),
        );
        self.runtime
            .drain_access_actions(&mut self.app, window_id());
    }

    fn near_start(&mut self) -> Screen {
        let mut shown = self.screen();
        for _ in 0..90 {
            if shown.offset < 900.0 {
                break;
            }
            let next = self.scroll(-179.0);
            shown.moved_by(&next, -179.0);
            shown = next;
        }
        assert!(shown.offset > 400.0 && shown.offset < 900.0);
        shown
    }

    fn event(&self, delta: ScrollDelta) -> InputEvent {
        InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: keyed(self.app.ui.ui(), LIST).unwrap().center(),
            delta,
        }
    }

    fn deliver(&mut self, page: ItemsPage) {
        self.forge.take("GET", HISTORY).respond(page);
        wait_until("the history page", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            !self
                .conversation()
                .view
                .as_ref()
                .unwrap()
                .viewport
                .in_flight
        });
    }

    fn publish(&mut self, changed: Item) {
        let (id, seq) = (changed.id.clone(), changed.seq);
        self.forge.publish(Event::Item { item: changed });
        wait_until("an updated message", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            self.conversation()
                .view
                .as_ref()
                .unwrap()
                .item(&id)
                .is_some_and(|item| item.seq == seq)
        });
    }

    fn finish_turn(&mut self) {
        self.publish_finish();
        wait_until("the finished work to fold away", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            let conversation = self.conversation();
            conversation.disclosures.active()
                || conversation
                    .rows
                    .iter()
                    .all(|(row, _)| row.key() != RowKey::Item("step-80".into()))
        });
    }
}

fn is_summary(key: &RowKey) -> bool {
    matches!(key, RowKey::Work(run, 0) if run.0 == "turn")
}

pub(super) fn messages(first: u64) -> ItemsPage {
    ItemsPage {
        items: (first..first + 40).map(|i| {
            let kind = if i % 2 == 0 {
                let detail = "Compare the renderer at both display scales and check the edge of each line. ".repeat(usize::try_from(1 + i % 11).unwrap());
                assistant_reply(format!("## Findings {i}\n\n{detail}\n\n- First pass\n- Second pass"))
            } else {
                user_message(format!("Compare sample {i} at both display scales."))
            };
            item(format!("sample-{i}"), "thread", i, kind)
        }).collect(),
        runs: Vec::new(),
        work: Vec::new(),
        more: first > 1,
    }
}

#[test]
fn the_reader_moves_only_by_the_requested_distance_through_unmeasured_replies() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let mut before = reader.screen();
        assert!(
            before.maximum > 0.0 && (before.maximum - before.offset).abs() < 1.0,
            "{before:?}"
        );
        for distance in [
            -45.0, -229.0, -437.0, -543.0, -321.0, -409.0, -511.0, 333.0, 221.0,
        ] {
            let next = reader.scroll(distance);
            before.moved_by(&next, distance);
            before = next;
        }
    }
}

#[test]
fn reversing_fast_scrolls_returns_to_the_same_line_in_a_cold_transcript() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let mut reference = Reader::open(messages(1), motion);
        let start = reader.scroll(-117.0);
        let mut expected = reference.scroll(-117.0);
        for distance in [-1581.0_f32, -1769.0, -1489.0, 1489.0, 1769.0, 1581.0] {
            for step in [distance / 8.0; 8] {
                let shown = reference.scroll(step);
                expected.moved_by(&shown, step);
                expected = shown;
            }
            expected.moved_by(&reader.scroll(distance), 0.0);
        }
        start.moved_by(&reader.screen(), 0.0);
    }
}

#[test]
fn a_return_to_the_same_text_lines_up_at_fractional_display_scales() {
    for scale in [1.5, 1.25, 1.75, 1.2] {
        let mut reader = Reader::at_scale(messages(1), Motion::Full, scale);
        check_pixel_alignment(&mut reader, scale);
    }
}

#[test]
fn changing_the_display_scale_retains_the_top_message_and_its_position_on_return() {
    for scale in [1.5, 1.2, 4.0 / 3.0] {
        let mut reader = Reader::open(messages(1), Motion::Reduced);
        let original = reader.scroll(-538.0);
        let (key, bounds) = original.rows.first().unwrap();
        let top = bounds.y - original.clip.y;
        let id = window_id();
        reader.runtime.dispatch_window_event(
            &mut reader.app,
            id,
            &WindowEvent::ScaleChanged(id, f64::from(scale)),
        );
        for _ in 0..3 {
            let next = reader.draw(Duration::from_millis(16));
            let actual = next.rows.iter().find(|(id, _)| id == key);
            assert!(
                actual.is_some_and(|(_, rect)| (rect.y - next.clip.y - top).abs() < 0.05),
                "at scale {scale}, expected {key:?} at {top} within the clip, got {next:?}"
            );
        }
        check_pixel_alignment(&mut reader, scale);
    }
}

fn check_pixel_alignment(reader: &mut Reader, scale: f32) {
    let start = reader.scroll(-117.0);
    for distance in [-1581.0, -1769.0, -1489.0, 1489.0, 1769.0, 1581.0] {
        reader.wheel(distance);
        reader.draw(Duration::ZERO);
        reader.draw(Duration::from_millis(120));
    }
    let finish = reader.screen();
    start.moved_by(&finish, 0.0);
    for (key, initial) in start.rows {
        let (_, actual) = finish.rows.iter().find(|(id, _)| *id == key).unwrap();
        assert_eq!(
            (initial.y * scale).round(),
            (actual.y * scale).round(),
            "{scale}x {key:?} {initial:?} {actual:?}"
        );
    }
}

#[test]
fn tiny_trackpad_inputs_cross_a_half_pixel_without_being_lost() {
    let mut reader = Reader::at_scale(messages(1), Motion::Full, 1.5);
    let before = reader.scroll(-117.0);
    for _ in 0..128 {
        reader.scroll(1.0 / 128.0);
    }
    before.moved_by(&reader.screen(), 1.0);
}

#[test]
fn measuring_several_times_before_presenting_a_frame_does_not_repeat_a_height_change() {
    for motion in [Motion::Full, Motion::Reduced] {
        compare_layout_passes(motion, &[1581.0, 1769.0]);
        compare_layout_passes(motion, &[251.0, 433.0, 311.0, 337.0, 511.0, 173.0]);
    }
}

fn compare_layout_passes(motion: Motion, distances: &[f32]) {
    let mut reader = Reader::open(messages(1), motion);
    let mut reference = Reader::open(messages(1), motion);
    let start = reader.scroll(-117.0);
    reference.scroll(-117.0);
    let window = reader.runtime.observed(window_id()).unwrap().clone();
    for distance in distances
        .iter()
        .map(|step| -step)
        .chain(distances.iter().rev().copied())
    {
        reader.wheel(distance);
        let now = reader.runtime.clock();
        for elapsed in [0, 8, 8, 24] {
            aqua::run_headless_externals(
                &mut reader.app,
                &window,
                now + Duration::from_millis(elapsed),
            );
        }
        let shown = reader.draw_at(now + Duration::from_millis(120));
        reference.scroll(distance).moved_by(&shown, 0.0);
    }
    start.moved_by(&reader.screen(), 0.0);
}

#[test]
fn one_fling_can_cross_the_initial_height_estimate_without_losing_distance() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let start = reader.scroll(-117.0);
        let far = reader.scroll(-4839.0);
        assert!(far.offset > 0.0);
        let end = reader.scroll(4839.0);
        start.moved_by(&end, 0.0);
    }
}

#[test]
fn history_arriving_at_the_edge_never_moves_the_line_or_eats_the_next_input() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(41), motion);
        let mut before = reader.near_start();
        for _ in 0..90 {
            if before.offset <= 0.01 {
                break;
            }
            let next = reader.scroll(-137.0);
            let distance_to_top = next.maximum - (before.maximum - before.offset);
            before.moved_by(&next, -distance_to_top.min(137.0));
            before = next;
        }
        assert!(before.offset <= 0.01, "{before:?}");
        reader.deliver(messages(1));
        let restored = reader.draw(Duration::from_millis(16));
        before.moved_by(&restored, 0.0);
        let next = reader.scroll(-57.0);
        restored.moved_by(&next, -57.0);
        next.moved_by(&reader.draw(Duration::from_millis(120)), 0.0);
    }
}

#[test]
fn changing_a_message_above_the_reader_does_not_move_the_viewport() {
    let page = messages(1);
    let mut changed = page.items[36].clone();
    let mut reader = Reader::open(page, Motion::Reduced);
    let before = reader.scroll(-89.0);
    assert!(
        before
            .rows
            .iter()
            .all(|(key, _)| key != &RowKey::Item(changed.id.clone()))
    );
    for length in [30, 1] {
        changed.seq += 1;
        changed.kind = user_message("A paragraph that arrived later. ".repeat(length));
        reader.publish(changed.clone());
        for _ in 0..3 {
            before.moved_by(&reader.draw(Duration::from_millis(120)), 0.0);
        }
    }
}

#[test]
fn a_message_growing_above_a_glide_between_layout_passes_preserves_the_remaining_input() {
    let page = messages(1);
    let mut changed = page.items[36].clone();
    let mut reader = Reader::open(page, Motion::Full);
    let start = reader.scroll(-89.0);
    let window = reader.runtime.observed(window_id()).unwrap().clone();
    let now = reader.runtime.clock();
    reader.wheel(-274.0);
    aqua::run_headless_externals(&mut reader.app, &window, now);
    let first = reader.screen();
    start.moved_by(&first, -137.0);
    assert!(
        first
            .rows
            .iter()
            .all(|(key, _)| key != &RowKey::Item(changed.id.clone()))
    );
    changed.seq += 1;
    changed.kind = user_message("A later paragraph. ".repeat(37));
    reader.publish(changed);
    let shown = reader.draw_at(now + Duration::from_millis(120));
    start.moved_by(&shown, -274.0);
    start.moved_by(&reader.draw(Duration::from_millis(16)), -274.0);
}

#[test]
fn scrolling_into_an_unloaded_picture_keeps_the_text_in_place_when_it_resizes() {
    let mut page = messages(1);
    let picture = &mut page.items[33];
    picture.kind = ItemKind::Image {
        blob: artisan_api::BlobHash("picture".into()),
        caption: None,
        source: artisan_api::ImageSource::Reply,
    };
    let key = RowKey::Item(picture.id.clone());
    let mut reader = Reader::open(page, Motion::Reduced);
    let mut visible = reader.screen();
    for _ in 0..40 {
        let next = reader.scroll(-111.0);
        visible.moved_by(&next, -111.0);
        visible = next;
        if visible.rows.first().is_some_and(|(row, _)| *row == key) {
            break;
        }
    }
    let (row, placeholder) = visible.rows.remove(0);
    assert_eq!(row, key);
    reader
        .forge
        .take("GET", "/blobs/picture")
        .respond_bytes("image/png", test_support::editor::forge::png(24));
    wait_until("the picture to take its final size", LIVENESS, || {
        let shown = reader.draw(Duration::from_millis(16));
        visible.moved_by(&shown, 0.0);
        shown
            .rows
            .iter()
            .any(|(id, rect)| *id == key && rect.h > placeholder.h)
    });
    visible.moved_by(&reader.draw(Duration::from_millis(120)), 0.0);
}

#[test]
fn replacing_a_partially_visible_reply_keeps_the_next_message_in_place() {
    let page = messages(1);
    let mut reply = page.items[37].clone();
    let mut reader = Reader::open(page, Motion::Reduced);
    let mut before = reader.scroll(-83.0);
    assert!(matches!(before.rows.first(), Some((RowKey::Text(id, _, _), _)) if id == &reply.id));
    before
        .rows
        .retain(|(key, _)| !matches!(key, RowKey::Text(id, _, _) if id == &reply.id));
    reply.seq += 1;
    reply.kind = assistant_reply("Short replacement");
    reader.publish(reply);
    for _ in 0..3 {
        let after = reader.draw(Duration::from_millis(120));
        before.moved_by(&after, 0.0);
    }
}

#[test]
fn a_page_arriving_during_a_glide_preserves_every_frame_including_a_reversal() {
    let mut reader = Reader::open(messages(41), Motion::Full);
    let start = reader.near_start();
    let mut reference = WheelGlide::default();
    let mut expected = start.offset;
    let epoch = aqua::Instant::from_nanos(60_000_000_000);
    for ms in [0, 8, 16, 16, 24, 32, 48, 64, 72, 88, 104, 120, 144, 176] {
        let now = epoch + Duration::from_millis(ms);
        if ms == 24 {
            reader.deliver(messages(1));
        }
        if ms == 0 || ms == 48 {
            let delta = ScrollDelta::Lines {
                x: 0.0,
                y: if ms == 0 { -2.0 } else { 1.0 },
            };
            let event = reader.event(delta);
            let app = &mut reader.app;
            assert_eq!(
                app.views
                    .pre_input(&mut app.shell, app.ui.ui_mut(), &event, now),
                Some(true)
            );
            reference.push_down(
                expected,
                WheelInput::classify(delta).unwrap(),
                start.maximum,
                now,
            );
        }
        if let Some(next) = reference.step_down(expected, start.maximum, now) {
            expected = next;
        }
        let shown = reader.draw_at(now);
        start.moved_by(&shown, expected - start.offset);
    }
    assert!(!reader.app.views.glide_active());
}

#[test]
fn a_page_measured_between_wheel_events_only_moves_the_text_by_the_input() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(41), motion);
        let before = reader.near_start();
        reader.wheel(-43.0);
        reader.deliver(messages(1));
        reader.app.ui.ui_mut().layout().unwrap();
        reader.wheel(-23.0);
        let after = reader.scroll(-7.0);
        before.moved_by(&after, -73.0);
        after.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
    }
}

#[test]
fn a_screen_reader_scroll_after_history_reflow_keeps_the_same_line() {
    let mut reader = Reader::open(messages(41), Motion::Full);
    let before = reader.near_start();
    reader.deliver(messages(1));
    reader.app.ui.ui_mut().layout().unwrap();
    let offset = reader.screen().offset;
    reader.access_scroll(f64::from(offset) - 72.0);
    before.moved_by(&reader.draw(Duration::from_millis(16)), -72.0);
}

#[test]
fn the_first_scroll_at_the_old_top_can_enter_newly_loaded_history() {
    for motion in [Motion::Full, Motion::Reduced] {
        for measured in [false, true] {
            let mut reader = Reader::open(messages(41), motion);
            reader.near_start();
            let before = reader.scroll(-3001.0);
            assert!(before.offset < 0.1);
            reader.deliver(messages(1));
            if measured {
                reader.app.ui.ui_mut().layout().unwrap();
            }
            before.moved_by(&reader.scroll(-119.0), -119.0);
        }
    }
}

#[test]
fn scrolling_while_a_live_reply_trims_old_history_moves_only_by_the_wheel_distance() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut page = messages(1);
        for first in [41, 81, 121] {
            page.items.extend(messages(first).items);
        }
        let mut reader = Reader::open(page, motion);
        reader.scroll(-220.0);
        let before = reader.scroll(-214.0);
        reader.publish(item(
            "incoming",
            "thread",
            161,
            assistant_reply("New reply"),
        ));
        reader.app.ui.ui_mut().layout().unwrap();
        let after = reader.scroll(-31.0);
        before.moved_by(&after, -31.0);
        after.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
    }
}

#[test]
fn paging_and_scrolling_on_the_same_frame_apply_the_input_once() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(41), motion);
        let before = reader.near_start();
        reader.deliver(messages(1));
        let after = reader.scroll(-171.0);
        before.moved_by(&after, -171.0);
        after.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
        after.moved_by(&reader.scroll(97.0), 97.0);
    }
}

#[test]
fn a_new_wheel_input_supersedes_an_unapplied_reveal() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let before = reader.scroll(-333.0);
        reader.conversation().reveal_row(0);
        let after = reader.scroll(-169.0);
        before.moved_by(&after, -169.0);
        for _ in 0..3 {
            after.moved_by(&reader.draw(Duration::from_millis(120)), 0.0);
        }
    }
}

#[test]
fn rewrapping_messages_above_the_reader_retains_the_top_visible_block() {
    let mut reader = Reader::open(messages(1), Motion::Reduced);
    let mut before = reader.scroll(-1157.0);
    before.rows.truncate(1);
    let id = window_id();
    for width in [920.0, 1210.0, 1120.0] {
        let mut size = reader.runtime.observed(id).unwrap().inner_size;
        size.width = width;
        reader
            .runtime
            .dispatch_window_event(&mut reader.app, id, &WindowEvent::Resized(id, size));
        for _ in 0..3 {
            before.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
        }
    }
}

#[test]
fn a_burst_of_wheel_events_between_frames_matches_individual_steps() {
    let mut burst = Reader::open(messages(1), Motion::Full);
    let mut separate = Reader::open(messages(1), Motion::Full);
    let start = burst.scroll(-119.5);
    let mut expected = separate.scroll(-119.5);
    for y in [-1.0, 1.0] {
        let delta = ScrollDelta::Lines { x: 0.0, y };
        let WheelInput::Notch(distance) = WheelInput::classify(delta).unwrap() else {
            panic!("the test input {delta:?} needs to be a wheel notch")
        };
        for _ in 0..65 {
            let event = separate.event(delta);
            separate
                .runtime
                .dispatch_input(&mut separate.app, window_id(), &event);
            let next = separate.draw(Duration::from_millis(120));
            expected.moved_by(&next, distance);
            expected = next;
        }
        for _ in 0..65 {
            let event = burst.event(delta);
            burst
                .runtime
                .dispatch_input(&mut burst.app, window_id(), &event);
        }
        expected.moved_by(&burst.draw(Duration::from_millis(120)), 0.0);
        expected.moved_by(&burst.draw(Duration::from_millis(16)), 0.0);
    }
    start.moved_by(&burst.screen(), 0.0);
}

#[test]
fn a_new_reply_never_drags_a_reader_back_to_the_bottom() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let before = reader.scroll(-385.25);
        let mut reply = item("incoming", "thread", 41, assistant_reply("New reply"));
        reader.publish(reply.clone());
        let after = reader.scroll(97.75);
        before.moved_by(&after, 97.75);
        for length in [80, 4, 120] {
            reply.seq += 1;
            reply.kind = assistant_reply("More details in a live answer. ".repeat(length));
            reader.publish(reply.clone());
            for _ in 0..3 {
                after.moved_by(&reader.draw(Duration::from_millis(120)), 0.0);
            }
        }
        after.moved_by(&reader.scroll(-37.5), -37.5);
    }
}

#[test]
fn the_first_upward_scroll_detaches_even_when_a_new_reply_arrives_before_paint() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let start = reader.screen();
        reader.wheel(-117.25);
        reader.publish(item(
            "incoming",
            "thread",
            41,
            assistant_reply("Another paragraph. ".repeat(80)),
        ));
        for _ in 0..3 {
            start.moved_by(&reader.draw(Duration::from_millis(120)), -117.25);
        }
    }
}

#[test]
fn diagonal_trackpad_input_preserves_the_vertical_distance() {
    let mut reader = Reader::open(messages(1), Motion::Full);
    let mut before = reader.scroll(-135.5);
    for distance in [-312.5, -251.25, -525.75, -97.25, 293.5, 479.25] {
        let event = InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: before.clip.center(),
            delta: ScrollDelta::Pixels {
                x: 0.25,
                y: distance,
            },
        };
        reader
            .runtime
            .dispatch_input(&mut reader.app, window_id(), &event);
        let after = reader.draw(Duration::from_millis(8));
        before.moved_by(&after, distance);
        before = after;
    }
}

#[test]
fn moving_to_the_start_with_a_screen_reader_stops_a_glide_on_unmeasured_rows() {
    let mut reader = Reader::open(messages(1), Motion::Full);
    reader.scroll(-211.5);
    reader.wheel(89.5);
    reader.access_scroll(0.0);
    for elapsed in [8, 16, 48, 120] {
        let shown = reader.draw(Duration::from_millis(elapsed));
        assert!(shown.offset < 0.05, "{shown:?}");
    }
}

#[test]
fn accessibility_scrolling_survives_reflow_on_the_same_frame() {
    let page = messages(1);
    let mut changed = page.items[36].clone();
    let mut reader = Reader::open(page, Motion::Reduced);
    let before = reader.scroll(-89.0);
    changed.seq += 1;
    changed.kind = user_message("Later text. ".repeat(100));
    reader.publish(changed);
    reader.access_scroll(f64::from(before.offset) - 111.5);
    for _ in 0..3 {
        before.moved_by(&reader.draw(Duration::from_millis(16)), -111.5);
    }
}

#[test]
fn flinging_from_the_tail_respects_the_real_edges_in_both_directions() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(messages(1), motion);
        let tail = reader.screen();
        let top = reader.scroll(-30001.0);
        assert!(top.offset < 0.05, "{top:?}");
        top.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
        let near = reader.scroll(211.5);
        top.moved_by(&near, 211.5);
        let end = reader.scroll(30001.0);
        tail.moved_by(&end, 0.0);
        tail.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
    }
}

#[test]
fn returning_to_recent_replies_before_history_arrives_keeps_the_visible_text() {
    let mut page = messages(41);
    for first in [81, 121, 161] {
        page.items.extend(messages(first).items);
    }
    let mut reader = Reader::open(page, Motion::Full);
    for _ in 0..12 {
        if reader.scroll(-3901.0).offset < 900.0 {
            break;
        }
    }
    assert!(
        reader
            .conversation()
            .view
            .as_ref()
            .unwrap()
            .viewport
            .in_flight
    );
    for _ in 0..12 {
        let shown = reader.scroll(3901.0);
        if shown.maximum - shown.offset <= 0.05 {
            break;
        }
    }
    let before = reader.scroll(-197.5);
    assert!((before.maximum - before.offset - 197.5).abs() < 0.05);
    reader.deliver(messages(1));
    for _ in 0..3 {
        before.moved_by(&reader.draw(Duration::from_millis(16)), 0.0);
    }
    before.moved_by(&reader.scroll(-133.75), -133.75);
}

fn turn_item(position: u64, kind: ItemKind) -> Item {
    Item {
        run_id: Some("turn".into()),
        ..item(format!("step-{position}"), "thread", position, kind)
    }
}

fn turn(state: RunState) -> Run {
    Run {
        id: "turn".into(),
        thread_id: "thread".into(),
        engine: EngineId::Codex,
        model: None,
        config: None,
        input_cutoff: 41,
        state,
        usage: Usage::default(),
        session_id: None,
        seq: 83,
        started_at: 1_699_999_000_000,
        continuation: None,
        seat: Seat::Primary,
    }
}

fn working_turn(reply_paragraphs: usize) -> ItemsPage {
    let mut page = messages(1);
    page.items
        .push(turn_item(41, user_message("Check every result.")));
    page.items.extend((42..82).map(|position| {
        let kind = if position % 2 == 0 {
            ItemKind::AssistantMessage {
                text: TextContent::Inline(format!(
                    "Reading result {position} next. {}",
                    "It needs a closer look. ".repeat(12)
                )),
                phase: Phase::Commentary,
            }
        } else {
            read_tool(format!("results-{position}.csv"))
        };
        turn_item(position, kind)
    }));
    let paragraph = "The totals match what we measured before. ".repeat(6);
    page.items.push(turn_item(
        82,
        assistant_reply(vec![paragraph; reply_paragraphs].join("\n\n")),
    ));
    page.runs = vec![turn(RunState::Running)];
    page
}

#[test]
fn work_folding_away_after_a_reply_keeps_the_reader_at_the_end() {
    for motion in [Motion::Full, Motion::Reduced] {
        for paragraphs in [2, 12] {
            let mut reader = Reader::open(working_turn(paragraphs), motion);
            reader.finish_turn();
            for _ in 0..40 {
                let shown = reader.draw(Duration::from_millis(16));
                assert!(
                    (shown.maximum - shown.offset).abs() < 1.0,
                    "{motion:?} {paragraphs} {shown:?}"
                );
            }
        }
    }
}

fn reply_line(screen: &Screen) -> f32 {
    let line = RowKey::Text("step-82".into(), Slot::Prose, 9);
    screen
        .rows
        .iter()
        .find(|(key, _)| *key == line)
        .unwrap_or_else(|| panic!("the reply is on screen: {screen:?}"))
        .1
        .y
}

#[test]
fn scrolling_while_work_folds_away_moves_only_by_the_requested_distance() {
    for motion in [Motion::Full, Motion::Reduced] {
        for wheel_first in [true, false] {
            let mut reader = Reader::open(working_turn(12), motion);
            let before = reply_line(&reader.screen());
            if wheel_first {
                reader.wheel(-117.0);
            }
            reader.finish_turn();
            if !wheel_first {
                reader.wheel(-117.0);
            }
            for _ in 0..3 {
                let shown = reader.draw(Duration::from_millis(120));
                let moved = match motion {
                    Motion::Full => reply_line(&shown) - before,
                    Motion::Reduced => shown.maximum - shown.offset,
                };
                assert!(
                    (moved - 117.0).abs() < 1.0,
                    "{motion:?} {wheel_first} {shown:?}"
                );
            }
        }
    }
}

#[test]
fn work_folding_away_under_the_reader_shows_its_summary_and_the_reply() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut reader = Reader::open(working_turn(2), motion);
        reader.scroll(-700.0);
        let before = reader.scroll(-700.0);
        assert!(before.rows.iter().all(|(key, _)| !is_summary(key)));
        reader.finish_turn();
        for _ in 0..3 {
            let shown = reader.draw(Duration::from_millis(120));
            let summary = shown.rows.iter().position(|(key, _)| is_summary(key));
            assert!(
                summary.is_some_and(|index| shown
                    .rows
                    .get(index + 1)
                    .is_some_and(|(key, _)| *key == RowKey::Item("step-82".into()))),
                "{motion:?} {shown:?}"
            );
        }
        let view = reader.conversation().view.as_ref().unwrap();
        assert!(view.viewport.state().is_following(), "{motion:?}");
    }
}

fn server_warning() -> Item {
    turn_item(
        42,
        ItemKind::Notice {
            kind: NoticeKind::McpServers {
                servers: vec![McpServerIssue {
                    name: "elevenlabs".into(),
                    origin: McpServerOrigin::Artisan,
                    problem: McpServerProblem::NeedsSignIn,
                }],
            },
            text: String::new().into(),
        },
    )
}

fn distance(screen: &Screen, above: &RowKey, below: &RowKey) -> f32 {
    let top = |key| {
        screen
            .rows
            .iter()
            .find(|(shown, _)| shown == key)
            .unwrap_or_else(|| panic!("{key:?} is on screen: {screen:?}"))
            .1
            .y
    };
    top(below) - top(above)
}

#[test]
fn a_server_warning_makes_room_gradually_above_the_running_turn() {
    let (asked, work) = (
        RowKey::Item("step-41".into()),
        RowKey::Work("turn".into(), 0),
    );
    let mut reader = Reader::open(
        ItemsPage {
            items: vec![turn_item(41, user_message("Check every result."))],
            runs: vec![turn(RunState::Running)],
            work: Vec::new(),
            more: false,
        },
        Motion::Full,
    );
    reader.runtime.dispatch_window_event(
        &mut reader.app,
        window_id(),
        &WindowEvent::Focused(window_id(), true),
    );
    let before = distance(&reader.screen(), &asked, &work);
    reader.publish(server_warning());
    let frames: Vec<f32> = reader
        .animate(24)
        .iter()
        .map(|shown| distance(shown, &asked, &work))
        .collect();
    test_support::assert_near!(frames[0], before);
    assert!(
        frames.windows(2).all(|pair| pair[1] >= pair[0] - 0.05),
        "the turn never moves back up: {frames:?}"
    );
    assert_glides(before, &frames);
}

fn commentary(position: u64) -> Item {
    turn_item(
        position,
        ItemKind::AssistantMessage {
            text: format!("Reading result {position} next.").into(),
            phase: Phase::Commentary,
        },
    )
}

fn low_disk(position: u64) -> Item {
    turn_item(
        position,
        ItemKind::Notice {
            kind: NoticeKind::DiskLow {
                free_bytes: 5 << 30,
            },
            text: String::new().into(),
        },
    )
}

fn answered_turn(steps: Vec<Item>, work: Vec<WorkSpan>) -> ItemsPage {
    let mut items = vec![turn_item(41, user_message("Check every result."))];
    items.extend(steps);
    items.push(turn_item(50, assistant_reply("The totals match.")));
    ItemsPage {
        items,
        runs: vec![turn(RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 1_700_000_000_000,
        })],
        work,
        more: false,
    }
}

fn unloaded(first: u64, last: u64) -> WorkSpan {
    WorkSpan {
        first,
        last,
        count: u32::try_from(last - first + 1).unwrap(),
        run_id: Some("turn".into()),
        worked: true,
    }
}

fn click_work(reader: &mut Reader) {
    let header = RowKey::Work("turn".into(), 0);
    let screen = reader.screen();
    let bounds = screen
        .rows
        .iter()
        .find(|(key, _)| *key == header)
        .unwrap_or_else(|| panic!("the turn's header is on screen: {screen:?}"))
        .1;
    let at = |buttons| aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: aqua_core::Point::new(bounds.x + 60.0, bounds.y + bounds.h / 2.0),
        buttons,
    };
    let button = aqua_core::PointerButton::Primary;
    for event in [
        InputEvent::PointerMove(at(0)),
        InputEvent::PointerDown(at(1), button),
        InputEvent::PointerUp(at(0), button),
    ] {
        reader
            .runtime
            .dispatch_input(&mut reader.app, window_id(), &event);
    }
}

fn turn_heights(reader: &mut Reader, frames: u32) -> Vec<f32> {
    let (work, reply) = (
        RowKey::Work("turn".into(), 0),
        RowKey::Item("step-50".into()),
    );
    reader
        .animate(frames)
        .iter()
        .map(|shown| distance(shown, &work, &reply))
        .collect()
}

#[track_caller]
fn assert_glides(from: f32, frames: &[f32]) {
    let to = *frames.last().unwrap();
    assert!(
        (to - from).abs() > 40.0,
        "the turn changes height: {frames:?}"
    );
    let largest = std::iter::once(from)
        .chain(frames.iter().copied())
        .collect::<Vec<_>>()
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(
        largest < (to - from).abs() / 5.0,
        "no frame moves more than a fifth of the way, from {from}: {frames:?}"
    );
}

#[test]
fn work_glides_open_and_closed_around_every_card_in_the_turn() {
    for steps in [
        vec![server_warning(), commentary(43), commentary(44)],
        vec![commentary(42), low_disk(43), commentary(44), commentary(45)],
        vec![
            server_warning(),
            commentary(43),
            low_disk(44),
            commentary(45),
            low_disk(46),
            commentary(47),
        ],
    ] {
        let mut reader = Reader::open(answered_turn(steps, Vec::new()), Motion::Full);
        let closed = turn_heights(&mut reader, 30)[29];
        click_work(&mut reader);
        let opening = turn_heights(&mut reader, 40);
        assert_glides(closed, &opening);
        click_work(&mut reader);
        let closing = turn_heights(&mut reader, 40);
        assert_glides(opening[39], &closing);
        test_support::assert_near!(closing[39], closed);
    }
}

#[test]
fn work_reversed_halfway_glides_back_from_where_it_was() {
    let steps = vec![commentary(42), low_disk(43), commentary(44), commentary(45)];
    let mut reader = Reader::open(answered_turn(steps, Vec::new()), Motion::Full);
    let closed = turn_heights(&mut reader, 30)[29];
    click_work(&mut reader);
    let halfway = turn_heights(&mut reader, 10)[9];
    assert!(halfway > closed + 20.0);
    click_work(&mut reader);
    let back = turn_heights(&mut reader, 40);
    assert!((back[0] - halfway).abs() < 15.0, "{halfway} {back:?}");
    test_support::assert_near!(back[39], closed);
}

#[test]
fn steps_that_load_after_the_click_glide_open_when_they_arrive() {
    let work = "/threads/thread/work";
    let page = |items: Vec<Item>| ItemsPage {
        items,
        runs: Vec::new(),
        work: Vec::new(),
        more: false,
    };
    let mut reader = Reader::open(
        answered_turn(vec![low_disk(45)], vec![unloaded(42, 43), unloaded(46, 47)]),
        Motion::Full,
    );
    let closed = turn_heights(&mut reader, 30)[29];
    click_work(&mut reader);
    let waiting = turn_heights(&mut reader, 40);
    assert!(
        waiting.iter().all(|shown| (shown - closed).abs() < 0.05),
        "nothing moves before the steps arrive: {waiting:?}"
    );
    let mut before = closed;
    for later in [true, false] {
        let first = if later { 46 } else { 42 };
        reader
            .forge
            .take("GET", work)
            .respond(page((first..first + 2).map(commentary).collect()));
        let arrived = RowKey::Item(format!("step-{first}").as_str().into());
        wait_until("the steps", LIVENESS, || {
            reader.runtime.dispatch_wake(&mut reader.app, window_id());
            reader
                .conversation()
                .rows
                .iter()
                .any(|(row, _)| row.key() == arrived)
        });
        let opening = turn_heights(&mut reader, 40);
        assert_glides(before, &opening);
        before = opening[39];
    }
    click_work(&mut reader);
    let closing = turn_heights(&mut reader, 40);
    assert_glides(before, &closing);
    test_support::assert_near!(closing[39], closed);
}

#[test]
fn closing_a_turn_before_its_steps_load_keeps_it_closed() {
    let mut reader = Reader::open(
        answered_turn(Vec::new(), vec![unloaded(42, 44)]),
        Motion::Full,
    );
    let closed = turn_heights(&mut reader, 30)[29];
    click_work(&mut reader);
    turn_heights(&mut reader, 5);
    click_work(&mut reader);
    reader
        .forge
        .take("GET", "/threads/thread/work")
        .respond(ItemsPage {
            items: (42..45).map(commentary).collect(),
            runs: Vec::new(),
            work: Vec::new(),
            more: false,
        });
    wait_until("the steps", LIVENESS, || {
        reader.runtime.dispatch_wake(&mut reader.app, window_id());
        reader
            .conversation()
            .view
            .as_ref()
            .unwrap()
            .item(&"step-42".into())
            .is_some()
    });
    let after = turn_heights(&mut reader, 40);
    assert!(
        after.iter().all(|shown| (shown - closed).abs() < 0.05),
        "{closed} {after:?}"
    );
    assert!(!reader.conversation().disclosures.active());
}

fn header_top(screen: &Screen) -> f32 {
    let header = RowKey::Work("turn".into(), 0);
    screen
        .rows
        .iter()
        .find(|(key, _)| *key == header)
        .unwrap_or_else(|| panic!("the turn's header is on screen: {screen:?}"))
        .1
        .y
}

fn follows_the_end(reader: &mut Reader) -> bool {
    let view = reader.conversation().view.as_ref().unwrap();
    view.viewport.state().is_following()
}

#[test]
fn opening_a_turn_at_the_end_keeps_its_header_under_the_pointer() {
    for motion in [Motion::Full, Motion::Reduced] {
        let mut page = answered_turn((42..50).map(commentary).collect(), Vec::new());
        let mut earlier = messages(1);
        page.items.splice(0..0, earlier.items.drain(..).take(30));
        let mut reader = Reader::open(page, motion);
        reader.animate(30);
        let resting = header_top(&reader.screen());
        assert!(follows_the_end(&mut reader));
        click_work(&mut reader);
        let opening = reader.animate(40);
        assert!(
            opening
                .iter()
                .all(|shown| (header_top(shown) - resting).abs() < 0.6),
            "{motion:?} {resting} {:?}",
            opening.iter().map(header_top).collect::<Vec<_>>()
        );
        assert!(opening[39].maximum - opening[39].offset > 100.0);
        assert!(!follows_the_end(&mut reader));
        click_work(&mut reader);
        let closing = reader.animate(40);
        assert!(
            (header_top(&closing[39]) - resting).abs() < 0.6,
            "{motion:?}"
        );
        assert!(follows_the_end(&mut reader), "{motion:?}");
    }
}

#[test]
fn opening_a_turn_that_fits_keeps_following_the_conversation() {
    let mut reader = Reader::open(
        answered_turn(vec![commentary(42)], Vec::new()),
        Motion::Full,
    );
    reader.animate(30);
    click_work(&mut reader);
    reader.animate(40);
    assert!(follows_the_end(&mut reader));
}

#[test]
fn a_finished_turn_glides_its_steps_closed_before_the_reply() {
    let mut page = answered_turn(
        vec![
            server_warning(),
            commentary(43),
            commentary(44),
            low_disk(45),
            commentary(46),
        ],
        Vec::new(),
    );
    page.runs = vec![turn(RunState::Running)];
    let mut reader = Reader::open(page, Motion::Full);
    let before = turn_heights(&mut reader, 30)[29];
    reader.wait_for_closing_animation();
    let closing = turn_heights(&mut reader, 40);
    assert_glides(before, &closing);
    assert!(follows_the_end(&mut reader));
}

#[test]
fn a_new_step_makes_room_gradually_above_the_status() {
    let mut reader = Reader::open(
        ItemsPage {
            items: vec![
                turn_item(41, user_message("Check every result.")),
                commentary(42),
            ],
            runs: vec![turn(RunState::Running)],
            work: Vec::new(),
            more: false,
        },
        Motion::Full,
    );
    let (work, status) = (
        RowKey::Work("turn".into(), 0),
        RowKey::Status("turn".into()),
    );
    reader.runtime.dispatch_window_event(
        &mut reader.app,
        window_id(),
        &WindowEvent::Focused(window_id(), true),
    );
    reader.animate(30);
    let before = distance(&reader.screen(), &work, &status);
    reader.publish(commentary(43));
    let opening: Vec<_> = reader
        .animate(40)
        .iter()
        .map(|shown| distance(shown, &work, &status))
        .collect();
    assert_glides(before, &opening);
}

#[test]
fn the_status_leaves_gradually_below_a_reply_at_the_end() {
    let mut page = messages(1);
    page.items
        .push(turn_item(41, user_message("Check every result.")));
    page.items
        .push(turn_item(50, assistant_reply("The totals match.")));
    page.runs = vec![turn(RunState::Running)];
    let mut reader = Reader::open(page, Motion::Full);
    reader.animate(30);
    let reply = RowKey::Item("step-50".into());
    let top = |shown: &Screen| {
        shown
            .rows
            .iter()
            .find(|(key, _)| *key == reply)
            .unwrap()
            .1
            .y
    };
    let before = top(&reader.screen());
    reader.wait_for_closing_animation();
    let settling: Vec<_> = reader.animate(40).iter().map(top).collect();
    assert_glides(before, &settling);
    assert!(follows_the_end(&mut reader));
}

fn text_left(reader: &Reader, words: &str) -> f32 {
    let tree = reader.app.ui.ui().tree();
    let node = tree
        .traverse()
        .into_iter()
        .find(|node| {
            tree.get(*node).is_some_and(|record| {
                matches!(&record.kind, aqua_ui::tree::NodeKind::Text(text) if text.text() == words)
            })
        })
        .unwrap_or_else(|| panic!("{words:?} is mounted"));
    tree.pre_transform_rect(node).unwrap().x
}

#[test]
fn a_card_keeps_its_words_in_place_once_it_has_arrived() {
    for (notice, words) in [
        (
            server_warning(),
            "The following MCP server needs your attention",
        ),
        (server_warning(), "elevenlabs"),
        (server_warning(), "Open MCP settings"),
        (low_disk(42), "Disk space is running low"),
        (
            low_disk(42),
            "5 GiB left. Artisan Editor asked the agent to free up space.",
        ),
    ] {
        let mut reader = Reader::open(
            ItemsPage {
                items: vec![turn_item(41, user_message("Check every result."))],
                runs: vec![turn(RunState::Running)],
                work: Vec::new(),
                more: false,
            },
            Motion::Full,
        );
        reader.runtime.dispatch_window_event(
            &mut reader.app,
            window_id(),
            &WindowEvent::Focused(window_id(), true),
        );
        reader.publish(notice);
        let lefts: Vec<_> = (0..60)
            .map(|_| {
                reader.animate(1);
                text_left(&reader, words)
            })
            .collect();
        assert!(
            lefts.iter().all(|left| (left - lefts[0]).abs() < 0.05),
            "{words:?} stays in place: {lefts:?}"
        );
    }
}

#[test]
fn opening_a_search_hit_selects_the_full_query_across_soft_wrapping() {
    use artisan_api::{ProjectId, SearchCoverage, TextHit, TextSearchPage};
    use editor_aqua::sidebar::view::ViewAction;
    let path = "store/inventory/stock/report/cafe\u{301}/details";
    let shown = "The stock total includes transfers between warehouses. See the latest inventory report under ";
    let query = format!("{shown}{path}");
    let message = format!("Check the search result for {query} here.");
    let reply = item("message", "thread", 1, assistant_reply(&message));
    let mut reader = Reader::open(
        ItemsPage {
            items: vec![reply.clone()],
            runs: Vec::new(),
            work: Vec::new(),
            more: false,
        },
        Motion::Reduced,
    );
    let shell = &mut reader.app.shell;
    let mut sidebar = editor_aqua::sidebar::controller::Sidebar::new();
    sidebar.sync(&shell.core, 0);
    sidebar.search.borrow_mut().set_text(&query);
    sidebar.search_text(&shell.core);
    let start = u32::try_from(message.find(&query).unwrap()).unwrap();
    reader
        .forge
        .take("GET", "/search/text")
        .respond(TextSearchPage {
            hits: vec![TextHit {
                thread_id: reply.thread_id,
                thread_title: Some("Inventory".into()),
                project_id: ProjectId::from("store"),
                item_id: reply.id,
                position: 1,
                created_at: 0,
                snippet: format!("{shown}…"),
                matched: (0, u32::try_from(shown.len()).unwrap()),
                offset: (start, start + u32::try_from(query.len()).unwrap()),
                length: u32::try_from(message.len()).unwrap(),
            }],
            coverage: SearchCoverage::Complete,
        });
    wait_until("the search hit reaches the sidebar", LIVENESS, || {
        sidebar.drain(&mut shell.core, 0);
        !sidebar.lists.hits.is_empty()
    });
    let owner = sidebar.host_data(&shell.core).unwrap();
    let action = ViewAction::OpenHit {
        host: owner.id.clone(),
        instance: owner.instance(),
        hit: sidebar.lists.hits[0].clone(),
    };
    shell.entry.workspace_mut().unwrap().sidebar_emit()(action);
    reader.animate(36);
    assert_eq!(
        reader.app.ui.ui().selected_text().as_deref(),
        Some(query.as_str())
    );
}
