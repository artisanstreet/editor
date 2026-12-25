use artisan_api::activity::{ActivityCategory, GoalEvent};
use artisan_api::{ItemId, RunId, WorkChain};

const MEMBERS: [ActivityCategory; 7] = [
    ActivityCategory::Command,
    ActivityCategory::MemoryRead { memories: 2 },
    ActivityCategory::Command,
    ActivityCategory::FileRead,
    ActivityCategory::MemoryRead { memories: 3 },
    ActivityCategory::Goal(GoalEvent::Set),
    ActivityCategory::Command,
];

fn member(at: usize) -> (u64, ItemId, ActivityCategory) {
    let position = at as u64 + 10;
    (position, format!("item-{position}").into(), MEMBERS[at])
}

fn forward(range: std::ops::Range<usize>) -> WorkChain {
    let (position, item, category) = member(range.start);
    let mut chain = WorkChain::of(Some(RunId::from("run")), position, item, category);
    for at in range.skip(1) {
        let (position, item, category) = member(at);
        chain.include(position, item, category);
    }
    chain
}

fn backward(range: std::ops::Range<usize>) -> WorkChain {
    let (position, item, category) = member(range.end - 1);
    let mut chain = WorkChain::of(Some(RunId::from("run")), position, item, category);
    for at in range.rev().skip(1) {
        let (position, item, category) = member(at);
        chain.include(position, item, category);
    }
    chain
}

#[test]
fn a_chain_reads_the_same_whichever_way_and_in_whatever_parts_it_was_read() {
    let whole = forward(0..MEMBERS.len());
    assert_eq!(whole.members, 7);
    assert_eq!(
        whole.activities,
        [
            (ActivityCategory::Command, 3),
            (ActivityCategory::MemoryRead { memories: 2 }, 1),
            (ActivityCategory::FileRead, 1),
            (ActivityCategory::MemoryRead { memories: 3 }, 1),
            (ActivityCategory::Goal(GoalEvent::Set), 1),
        ]
    );
    assert_eq!(backward(0..MEMBERS.len()), whole);
    for left in 1..MEMBERS.len() - 1 {
        for right in left + 1..MEMBERS.len() {
            let parts = || {
                (
                    backward(0..left),
                    forward(left..right),
                    backward(right..MEMBERS.len()),
                )
            };
            let (first, middle, last) = parts();
            assert_eq!(first.joined(middle).joined(last), whole);
            let (first, middle, last) = parts();
            assert_eq!(first.joined(middle.joined(last)), whole);
        }
    }
}
