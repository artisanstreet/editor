use artisan_api::{Run, RunState, Seat, Thread, Timestamp};
use forge_engines::Engines;
use forge_engines::pool::schedule::{Activity, Binding, Decision, decide};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Occupancy {
    Parked,
    Vacant,
}

fn binding(run: &Run, occupancy: Occupancy) -> Binding {
    Binding {
        seat: run.seat.clone(),
        activity: match (occupancy, &run.state) {
            (Occupancy::Parked, _) | (Occupancy::Vacant, RunState::Running) => Activity::Running,
            (Occupancy::Vacant, RunState::Finished { ended_at, .. }) => {
                Activity::IdleSince(*ended_at)
            }
        },
    }
}

pub(crate) fn choose(
    engines: &Engines,
    thread: &Thread,
    bound: Option<&Run>,
    occupancy: Occupancy,
    now: Timestamp,
) -> Seat {
    let engine = thread.config.engine;
    let binding = bound
        .filter(|run| run.engine == engine)
        .map(|run| binding(run, occupancy));
    let candidates = engines.candidates(engine);
    let decision = decide(binding.as_ref(), &candidates, now);
    if let (Decision::Move { to, reason }, Some(_)) = (&decision, &binding) {
        tracing::info!(
            thread = %thread.id,
            %engine,
            from = ?binding.as_ref().map(|binding| &binding.seat),
            to = ?to,
            ?reason,
            candidates = candidates.len(),
            "the thread moves to another account"
        );
    }
    decision.seat(binding.as_ref())
}

pub(crate) fn kept(engines: &Engines, thread: &Thread, latest: Option<&Run>) -> Seat {
    let engine = thread.config.engine;
    latest
        .filter(|run| run.engine == engine)
        .map(|run| run.seat.clone())
        .filter(|seat| engines.has_seat(engine, seat))
        .unwrap_or_default()
}
