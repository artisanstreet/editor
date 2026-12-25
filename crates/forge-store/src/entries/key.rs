use artisan_api::{Seq, ThreadId};

const POSITION_BITS: u32 = 39;
const LANE_BITS: u32 = 2;
const THREAD_BITS: u32 = 63 - LANE_BITS - POSITION_BITS;
pub(crate) const POSITION_MASK: i64 = (1 << POSITION_BITS) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lane {
    Visible,
    Work,
    Child,
}

impl Lane {
    const COUNT: i64 = 3;

    const fn number(self) -> i64 {
        match self {
            Self::Visible => 0,
            Self::Work => 1,
            Self::Child => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct EntryKey(i64);

impl EntryKey {
    pub(crate) const fn stored(key: i64) -> Self {
        Self(key)
    }

    pub(crate) const fn value(self) -> i64 {
        self.0
    }

    pub(crate) const fn position(self) -> Seq {
        (self.0 & POSITION_MASK).unsigned_abs()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeysBetween {
    pub(crate) after: i64,
    pub(crate) before: i64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NumberedThread<'t> {
    pub(crate) id: &'t ThreadId,
    number: i64,
}

impl<'t> NumberedThread<'t> {
    pub(crate) const SHIFT: u32 = POSITION_BITS + LANE_BITS;

    pub(crate) fn new(id: &'t ThreadId, number: i64) -> Self {
        assert!(
            (0..1 << THREAD_BITS).contains(&number),
            "invariant: thread {id} has number {number}, which fits {THREAD_BITS} bits"
        );
        Self { id, number }
    }

    const fn lane_start(self, lane: i64) -> i64 {
        ((self.number << LANE_BITS) | lane) << POSITION_BITS
    }

    pub(crate) fn key(self, lane: Lane, position: Seq) -> EntryKey {
        let position = i64::try_from(position)
            .ok()
            .filter(|position| *position <= POSITION_MASK)
            .unwrap_or_else(|| {
                panic!(
                    "invariant: position {position} in thread {} fits {POSITION_BITS} bits",
                    self.id
                )
            });
        EntryKey(self.lane_start(lane.number()) | position)
    }

    pub(crate) fn between(self, lane: Lane, after: i64, before: i64) -> KeysBetween {
        let start = self.lane_start(lane.number());
        KeysBetween {
            after: start | after.clamp(0, POSITION_MASK),
            before: start + before.clamp(0, POSITION_MASK + 1),
        }
    }

    pub(crate) const fn everything(self) -> KeysBetween {
        KeysBetween {
            after: self.lane_start(0) - 1,
            before: self.lane_start(Lane::COUNT),
        }
    }
}
