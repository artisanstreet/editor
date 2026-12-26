use super::{
    CallError, CallFailure, ForgeClient, ForgeFault, RESPONSE_TIMEOUT, RangeError, ReadBodyError,
};
use crate::core::runtime::TimerInstant;
use artisan_account::relay_client::CallFailure as RelayFailure;
use artisan_api::{
    CONTENT_RANGE_BYTES, ContentRange, ContentRef, Failure, RESOURCE_RANGE_BYTES, ResourceFailure,
};
use std::time::Duration;

fn page_bytes(first_response: usize, elapsed: Duration) -> u64 {
    const TARGET_RESPONSE_BYTES: usize = RESOURCE_RANGE_BYTES / 2;
    let by_size = TARGET_RESPONSE_BYTES / first_response.max(CONTENT_RANGE_BYTES as usize);
    let by_time = (RESPONSE_TIMEOUT.as_nanos() / elapsed.as_nanos().max(1)).saturating_sub(1);
    let pages = by_time.min(by_size as u128).max(1);
    u64::try_from(pages * u128::from(CONTENT_RANGE_BYTES))
        .expect("invariant: the transfer size is bounded by a resource page")
}

pub(super) struct Transfer<'a> {
    client: &'a ForgeClient,
    source: &'a ContentRef,
    page_bytes: u64,
}

impl<'a> Transfer<'a> {
    pub(super) const fn new(client: &'a ForgeClient, source: &'a ContentRef) -> Self {
        Self {
            client,
            source,
            page_bytes: CONTENT_RANGE_BYTES as u64,
        }
    }

    pub(super) async fn read(&mut self, offset: u64) -> Result<ContentRange, RangeError> {
        if offset == 0 {
            let started = TimerInstant::now();
            let (first, bytes) = self
                .client
                .content_page(self.source, offset, CONTENT_RANGE_BYTES)
                .await?;
            self.page_bytes = page_bytes(bytes, started.elapsed());
            return Ok(first);
        }
        let remaining = self.source.bytes - offset;
        let limit = u32::try_from(remaining.clamp(u64::from(CONTENT_RANGE_BYTES), self.page_bytes))
            .expect("invariant: a resource page fits a content query");
        let result = self.client.content_range(self.source, offset, limit).await;
        if limit > CONTENT_RANGE_BYTES
            && let Err(RangeError::Call { source, .. }) = &result
            && self.needs_smaller_pages(source)
        {
            self.page_bytes = u64::from(CONTENT_RANGE_BYTES);
            return self
                .client
                .content_range(self.source, offset, CONTENT_RANGE_BYTES)
                .await;
        }
        result
    }

    fn needs_smaller_pages(&self, error: &CallError) -> bool {
        if let Some(Failure::Resource(ResourceFailure::InvalidContent { content })) =
            error.refused()
        {
            return content == &self.source.id;
        }
        error.fault() == ForgeFault::Unresponsive
            || matches!(&*error.failure, CallFailure::Read(ReadBodyError::Chunk(chunk)) if chunk.is_timeout())
            || matches!(&*error.failure, CallFailure::Relay(call) if matches!(*call.failure, RelayFailure::TimedOut))
    }
}
