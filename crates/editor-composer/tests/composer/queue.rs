use super::*;
use artisan_api::{BlobHash, Steer};
use std::time::Duration;

const ROW: f32 = 40.0;

fn id(name: &str) -> ItemId {
    ItemId(name.into())
}

fn message(name: &str, text: &str) -> SendMessage {
    SendMessage {
        id: id(name),
        text: text.into(),
        images: Vec::new(),
        config: None,
        draft: None,
        steer: Steer::Queue,
    }
}

fn queued(names: &[&str]) -> Vec<QueuedMessage> {
    names
        .iter()
        .map(|name| QueuedMessage::of(&message(name, name)))
        .collect()
}

fn names(queued: &[QueuedMessage]) -> Vec<&str> {
    queued.iter().map(|message| message.id.as_str()).collect()
}

fn slot(index: usize) -> Rect {
    let top = steps(index) * ROW;
    Rect::from_edges(0.0, top, 300.0, top + ROW)
}

struct Hand {
    reorder: Reorder,
    order: Vec<ItemId>,
    index: usize,
}

impl Hand {
    fn on(order: &[&str], index: usize) -> Self {
        let order: Vec<_> = order.iter().map(|name| id(name)).collect();
        let mut reorder = Reorder::default();
        let slot = slot(index);
        reorder.press(
            1,
            order[index].clone(),
            Point::new(50.0, slot.y + 10.0),
            slot,
        );
        Self {
            reorder,
            order,
            index,
        }
    }

    fn pull(&mut self, distance: f32) -> Travel {
        let slot = slot(self.index);
        self.reorder.travel(
            1,
            Point::new(50.0, slot.y + 10.0 + distance),
            slot,
            &self.order,
            ROW,
        )
    }
}

#[test]
fn a_press_that_barely_moves_stays_a_click() {
    let mut hand = Hand::on(&["a", "b"], 0);
    assert_eq!(hand.pull(3.0), Travel::Pass);
    assert_eq!(hand.reorder.release(1), Release::Pass);
    assert!(!hand.reorder.moving());
}

#[test]
fn a_dragged_row_lands_where_most_of_it_is() {
    for (index, distance, before) in [
        (0, 25.0, Some("c")),
        (0, 500.0, None),
        (2, -25.0, Some("b")),
        (2, -500.0, Some("a")),
    ] {
        let mut hand = Hand::on(&["a", "b", "c"], index);
        assert_eq!(hand.pull(distance), Travel::Lifted);
        assert_eq!(
            hand.reorder.release(1),
            Release::Placed(Placement {
                item: hand.order[index].clone(),
                before: before.map(id),
            }),
            "row {index} pulled {distance}"
        );
    }
    let mut hand = Hand::on(&["a", "b", "c"], 1);
    hand.pull(15.0);
    assert_eq!(hand.reorder.release(1), Release::Returned);
}

#[test]
fn dropped_rows_glide_home_from_where_they_were_let_go() {
    let mut hand = Hand::on(&["a", "b"], 0);
    let start = Instant::now();
    hand.pull(30.0);
    hand.reorder.advance(start, false);
    hand.reorder.release(1);
    assert!((hand.reorder.shift(&id("a")) - (30.0 - ROW)).abs() < 0.01);
    assert!((hand.reorder.shift(&id("b")) - ROW).abs() < 0.01);
    let end = start + Duration::from_secs(1);
    hand.reorder.advance(end, false);
    assert_eq!(hand.reorder.advance(end, false), Motion::Resting);
    assert!(hand.reorder.lifted().is_none());
}

#[test]
fn a_drag_ends_when_the_queue_changes_under_it() {
    let mut queue = Queue::default();
    let hand = {
        let mut hand = Hand::on(&["a", "b", "c"], 2);
        hand.pull(-60.0);
        hand
    };
    queue.reorder = Rc::new(RefCell::new(hand.reorder));
    assert!(queue.follow(&queued(&["b", "c"])).is_none());
    assert_eq!(queue.reorder.borrow_mut().release(1), Release::Pass);
}

#[test]
fn a_new_order_shows_at_once_and_gives_way_to_the_forge() {
    let mut queue = Queue::default();
    let before = queued(&["a", "b", "c"]);
    let placement = queue.nudged(&before, &id("c"), Direction::Earlier).unwrap();
    queue.place(&before, &placement);
    assert_eq!(names(&queue.shown(&before)), ["a", "c", "b"]);
    assert_eq!(queue.nudged(&before, &id("b"), Direction::Later), None);

    let after = queued(&["c", "a", "b"]);
    assert!(queue.follow(&after).is_none());
    assert_eq!(names(&queue.shown(&after)), ["c", "a", "b"]);
    assert_eq!(names(&queue.shown(&before)), ["a", "b", "c"]);
}

fn open(original: SendMessage, text: &str) -> OpenMessage {
    OpenMessage::new(Box::new(original), text)
}

#[test]
fn clearing_a_message_leaves_it_as_it_was_unless_it_has_images() {
    assert!(open(message("a", "text"), "  ").rewording().is_none());
    assert!(open(message("a", "text"), "text").rewording().is_none());
    let pictured = SendMessage {
        images: vec![BlobHash("hash".into())],
        ..message("a", "text")
    };
    assert_eq!(open(pictured, "").rewording().unwrap().text, "");
}

#[test]
fn an_edit_outlives_a_message_that_is_sent_while_it_is_open() {
    let mut queue = Queue {
        editing: Editing::Open(open(message("a", "a"), "a, reworded")),
        ..Queue::default()
    };
    assert!(queue.follow(&queued(&["a", "b"])).is_none());
    assert_eq!(queue.follow(&queued(&["b"])).unwrap().text, "a, reworded");
    assert!(matches!(queue.editing, Editing::Closed));
}

#[test]
fn editing_a_queued_message_keeps_its_images_where_they_were_written() {
    let text = "[Image 1] beside[Image 2]";
    let pictured = SendMessage {
        images: vec![BlobHash("first".into()), BlobHash("second".into())],
        ..message("a", text)
    };
    let opened = open(pictured.clone(), text);
    assert!(!opened.editor.borrow().text().contains("[Image"));
    assert!(opened.rewording().is_none());

    let opened = open(pictured, text);
    let end = opened.editor.borrow().text().len();
    opened.editor.borrow_mut().replace(end..end, " now");
    assert_eq!(
        opened.rewording().unwrap().text,
        "[Image 1] beside [Image 2] now"
    );
}
