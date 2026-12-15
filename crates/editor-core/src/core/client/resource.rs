use super::{BodyLimit, CallError, CallFailure, ForgeClient};
use artisan_api::{
    Failure, ImageSize, Limited, RESOURCE_RANGE_BYTES, ResourceFailure, ResourceRange, ThreadId,
};
use reqwest::Method;

#[derive(serde::Serialize)]
struct Query<'a> {
    path: &'a str,
    from_home: bool,
    item: Option<&'a str>,
    edge: Option<u32>,
    offset: Option<u64>,
}

impl ForgeClient {
    pub async fn resource(
        &self,
        thread: &ThreadId,
        path: &str,
        from_home: bool,
        item: Option<&str>,
        size: ImageSize,
    ) -> Result<Vec<u8>, CallError> {
        let route = format!("/threads/{thread}/resource");
        let query = Query {
            path,
            from_home,
            item,
            edge: size.edge(),
            offset: None,
        };
        let request = self.request(Method::GET, &route).query(&query);
        match self.call_bytes(request, BodyLimit::RESOURCE).await {
            Ok(bytes) => Ok(bytes),
            Err(error) => match error.refused() {
                Some(Failure::Resource(ResourceFailure::TooLarge {
                    subject: Limited::File,
                    actual: Some(total),
                    limit,
                })) if total > limit => self.resource_parts(&route, query, *total).await,
                _ => Err(error),
            },
        }
    }

    async fn resource_parts(
        &self,
        route: &str,
        mut query: Query<'_>,
        total: u64,
    ) -> Result<Vec<u8>, CallError> {
        let failed = |failure| CallError {
            method: Method::GET,
            path: route.to_owned(),
            failure: Box::new(failure),
        };
        let mut version = None;
        let mut bytes = Vec::new();
        query.edge = None;
        while (bytes.len() as u64) < total {
            let offset = bytes.len() as u64;
            query.offset = Some(offset);
            let page: ResourceRange = self
                .call(self.request(Method::GET, route).query(&query))
                .await?;
            if page.version.size != total || page.version != *version.get_or_insert(page.version) {
                return Err(failed(CallFailure::Inconsistent {
                    check: "the resource changed during transfer",
                }));
            }
            let expected = (total - offset).min(RESOURCE_RANGE_BYTES as u64);
            if page.start != offset || page.bytes.len() as u64 != expected {
                return Err(failed(CallFailure::Inconsistent {
                    check: "the resource range does not cover the requested bytes",
                }));
            }
            bytes
                .try_reserve(page.bytes.len())
                .map_err(|source| failed(CallFailure::ReserveResource { offset, source }))?;
            bytes.extend_from_slice(&page.bytes);
        }
        Ok(bytes)
    }
}
