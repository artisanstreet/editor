use super::RangeCollector;
use artisan_api::{ContentRange, ContentRef, SourceLeafDescriptor};
use editor_core::client::RangeError;
use editor_core::delivery::DeliverySender;
use editor_core::host::ScopedSourceProvider;
use editor_core::runtime::{self, AbortHandle};
use std::ops::Range;
use std::sync::Arc;

pub(super) struct Task(AbortHandle);

impl Task {
    pub(super) fn spawn(work: impl runtime::TaskFuture<()>) -> Self {
        Self(runtime::runtime().spawn(work).abort_handle())
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::markdown) enum Part {
    Metadata,
    Source,
}

pub(in crate::ui::markdown) struct Arrival {
    pub(in crate::ui::markdown) owner: String,
    pub(in crate::ui::markdown) revision: u64,
    pub(in crate::ui::markdown) frame: u64,
    pub(in crate::ui::markdown) part: Part,
    pub(in crate::ui::markdown) result: Result<ContentRange, RangeError>,
}

#[derive(Clone, Debug)]
pub(in crate::ui::markdown) struct Fragment {
    text: Arc<str>,
    range: Range<usize>,
}

impl Fragment {
    pub(in crate::ui::markdown) fn text(&self) -> &str {
        crate::ui::text::slice::slice(&self.text, self.range.clone())
    }
}

struct Loaded {
    start: u64,
    text: Arc<str>,
}

impl Loaded {
    fn fragment(&self, range: Range<u64>) -> Option<Fragment> {
        let at = |offset: u64| usize::try_from(offset.checked_sub(self.start)?).ok();
        let range = at(range.start)?..at(range.end)?;
        self.text.get(range.clone())?;
        Some(Fragment {
            text: Arc::clone(&self.text),
            range,
        })
    }
}

enum Piece {
    Loading {
        collector: RangeCollector,
        task: Option<Task>,
    },
    Loaded(Loaded),
}

impl Piece {
    fn new(reference: ContentRef, range: Range<u64>) -> Result<Self, String> {
        let start = super::platform_offset(range.start)?;
        let end = super::platform_offset(range.end)?;
        Ok(Self::Loading {
            collector: RangeCollector::new(reference, start..end)?,
            task: None,
        })
    }
}

#[derive(Clone)]
pub(in crate::ui::markdown) struct Route<'a, T> {
    pub(in crate::ui::markdown) provider: &'a ScopedSourceProvider,
    pub(in crate::ui::markdown) owner: &'a str,
    pub(in crate::ui::markdown) revision: u64,
    pub(in crate::ui::markdown) sender: DeliverySender<T>,
}

struct Frame {
    id: u64,
    leaves: Range<u64>,
    metadata: Option<Piece>,
    source: Piece,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::ui::markdown) enum FrameUpdate {
    Waiting,
    Ready(Range<u64>),
    Failed { leaves: Range<u64>, cause: String },
}

pub(in crate::ui::markdown) struct FrameRequest<'a> {
    pub(in crate::ui::markdown) descriptors: &'a [SourceLeafDescriptor],
    pub(in crate::ui::markdown) metadata: Option<&'a ContentRef>,
    pub(in crate::ui::markdown) source: &'a ContentRef,
}

#[derive(Default)]
pub(in crate::ui::markdown) struct Frames {
    frames: Vec<Frame>,
    next: u64,
}

impl Frames {
    fn holding(&self, leaf: u64) -> Option<&Frame> {
        self.frames
            .iter()
            .find(|frame| frame.leaves.contains(&leaf))
    }

    pub(in crate::ui::markdown) fn covers(&self, leaf: u64) -> bool {
        self.holding(leaf).is_some()
    }

    pub(in crate::ui::markdown) fn request<T: From<Arrival> + Send + 'static>(
        &mut self,
        request: &FrameRequest<'_>,
        route: &Route<'_, T>,
    ) -> Result<(), String> {
        let (Some(first), Some(last)) = (request.descriptors.first(), request.descriptors.last())
        else {
            unreachable!("invariant: a frame holds at least the leaf it was requested for");
        };
        let source = request
            .descriptors
            .iter()
            .fold(first.source_start..first.source_end, |range, leaf| {
                range.start.min(leaf.source_start)..range.end.max(leaf.source_end)
            });
        let mut frame = Frame {
            id: self.next,
            leaves: first.ordinal..last.ordinal + 1,
            metadata: request
                .metadata
                .map(|reference| {
                    Piece::new(reference.clone(), first.metadata_start..last.metadata_end)
                })
                .transpose()?,
            source: Piece::new(request.source.clone(), source)?,
        };
        self.next += 1;
        frame.advance(Part::Metadata, route)?;
        frame.advance(Part::Source, route)?;
        self.frames.push(frame);
        Ok(())
    }

    pub(in crate::ui::markdown) fn accept<T: From<Arrival> + Send + 'static>(
        &mut self,
        arrival: Arrival,
        route: &Route<'_, T>,
    ) -> FrameUpdate {
        let Some(at) = self
            .frames
            .iter()
            .position(|frame| frame.id == arrival.frame)
        else {
            return FrameUpdate::Waiting;
        };
        let frame = &mut self.frames[at];
        let applied = arrival
            .result
            .map_err(|error| error.to_string())
            .and_then(|page| frame.push(arrival.part, &page))
            .and_then(|()| frame.advance(arrival.part, route));
        match applied {
            Err(cause) => FrameUpdate::Failed {
                leaves: self.frames.remove(at).leaves,
                cause,
            },
            Ok(()) if frame.loaded() => FrameUpdate::Ready(frame.leaves.clone()),
            Ok(()) => FrameUpdate::Waiting,
        }
    }

    pub(in crate::ui::markdown) fn metadata(
        &self,
        leaf: &SourceLeafDescriptor,
    ) -> Option<Fragment> {
        let Some(Piece::Loaded(loaded)) = &self.holding(leaf.ordinal)?.metadata else {
            return None;
        };
        loaded.fragment(leaf.metadata_start..leaf.metadata_end)
    }

    pub(in crate::ui::markdown) fn source(&self, leaf: &SourceLeafDescriptor) -> Option<Fragment> {
        let Piece::Loaded(loaded) = &self.holding(leaf.ordinal)?.source else {
            return None;
        };
        loaded.fragment(leaf.source_start..leaf.source_end)
    }

    pub(in crate::ui::markdown) fn retain(&mut self, keep: impl Fn(&Range<u64>) -> bool) {
        self.frames.retain(|frame| keep(&frame.leaves));
    }
}

impl Frame {
    fn loaded(&self) -> bool {
        matches!(self.metadata, None | Some(Piece::Loaded(_)))
            && matches!(self.source, Piece::Loaded(_))
    }

    fn piece(&mut self, part: Part) -> Option<&mut Piece> {
        match part {
            Part::Metadata => self.metadata.as_mut(),
            Part::Source => Some(&mut self.source),
        }
    }

    fn push(&mut self, part: Part, page: &ContentRange) -> Result<(), String> {
        match self.piece(part) {
            Some(Piece::Loading { collector, task }) => {
                *task = None;
                collector.push(page)
            }
            Some(Piece::Loaded(_)) | None => {
                unreachable!("invariant: a frame hears only from the range it is loading")
            }
        }
    }

    fn advance<T: From<Arrival> + Send + 'static>(
        &mut self,
        part: Part,
        route: &Route<'_, T>,
    ) -> Result<(), String> {
        let frame = self.id;
        let Some(piece) = self.piece(part) else {
            return Ok(());
        };
        let Piece::Loading { collector, task } = piece else {
            return Ok(());
        };
        if let Some((offset, limit)) = collector.next_request() {
            let future = route
                .provider
                .content_range(collector.reference.clone(), offset, limit)
                .ok_or_else(|| "Host disconnected".to_owned())?;
            let (owner, revision) = (route.owner.to_owned(), route.revision);
            let sender = route.sender.clone();
            *task = Some(Task::spawn(async move {
                let result = future.await;
                sender
                    .offer(T::from(Arrival {
                        owner,
                        revision,
                        frame,
                        part,
                        result,
                    }))
                    .await;
            }));
            return Ok(());
        }
        let start = collector.range.start as u64;
        let text = Arc::from(collector.finish()?);
        *piece = Piece::Loaded(Loaded { start, text });
        Ok(())
    }
}

pub(in crate::ui::markdown) fn frame_around(
    wanted: &SourceLeafDescriptor,
    limit: u64,
    with_metadata: bool,
    available: impl Fn(u64) -> Option<SourceLeafDescriptor>,
) -> Vec<SourceLeafDescriptor> {
    let mut leaves = std::collections::VecDeque::from([wanted.clone()]);
    let mut source = wanted.source_start..wanted.source_end;
    let mut metadata = wanted.metadata_start..wanted.metadata_end;
    let mut admit = |leaf: &SourceLeafDescriptor| {
        let joined =
            |range: &Range<u64>, start: u64, end: u64| range.start.min(start)..range.end.max(end);
        let next_source = joined(&source, leaf.source_start, leaf.source_end);
        let next_metadata = joined(&metadata, leaf.metadata_start, leaf.metadata_end);
        let fits = next_source.end - next_source.start <= limit
            && (!with_metadata || next_metadata.end - next_metadata.start <= limit);
        if fits {
            source = next_source;
            metadata = next_metadata;
        }
        fits
    };
    let mut before = wanted.ordinal.checked_sub(1);
    let mut after = Some(wanted.ordinal + 1);
    while before.is_some() || after.is_some() {
        if let Some(ordinal) = after {
            after = available(ordinal).filter(&mut admit).map(|leaf| {
                leaves.push_back(leaf);
                ordinal + 1
            });
        }
        if let Some(ordinal) = before {
            before = available(ordinal).filter(&mut admit).and_then(|leaf| {
                leaves.push_front(leaf);
                ordinal.checked_sub(1)
            });
        }
    }
    leaves.into()
}

#[cfg(test)]
#[path = "../../../../tests/markdown/stored/frames.rs"]
mod tests;
