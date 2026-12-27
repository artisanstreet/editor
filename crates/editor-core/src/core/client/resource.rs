use super::{BodyLimit, CallError, CallFailure, ForgeClient};
use artisan_api::{
    Failure, ImageSize, Limited, RESOURCE_RANGE_BYTES, ResourceFailure, ResourceRange, ThreadId,
};
use reqwest::Method;
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

#[derive(serde::Serialize)]
struct Query<'a> {
    path: &'a str,
    from_home: bool,
    item: Option<&'a str>,
    edge: Option<u32>,
    offset: Option<u64>,
}

impl<'a> Query<'a> {
    fn new(path: &'a str, from_home: bool, item: Option<&'a str>, size: ImageSize) -> Self {
        Self {
            path,
            from_home,
            item,
            edge: size.edge(),
            offset: None,
        }
    }
}

enum Destination<'a> {
    Memory(&'a mut Vec<u8>),
    #[cfg(not(target_arch = "wasm32"))]
    Preview(&'a mut crate::core::media::Collector),
    Writer(&'a mut (dyn AsyncWrite + Send + Unpin)),
}

impl Destination<'_> {
    async fn append(&mut self, offset: u64, page: Vec<u8>) -> Result<(), CallFailure> {
        match self {
            Self::Memory(bytes) => {
                if offset == 0 {
                    **bytes = page;
                } else {
                    bytes
                        .try_reserve(page.len())
                        .map_err(|source| CallFailure::ReserveResource { offset, source })?;
                    bytes.extend_from_slice(&page);
                }
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Preview(preview) => preview
                .append(offset, &page)
                .await
                .map_err(CallFailure::Preview),
            Self::Writer(writer) => writer
                .write_all(&page)
                .await
                .map_err(|source| CallFailure::WriteResource { offset, source }),
        }
    }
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
        let query = Query::new(path, from_home, item, size);
        let mut bytes = Vec::new();
        self.receive_resource(thread, query, Destination::Memory(&mut bytes))
            .await?;
        Ok(bytes)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn resource_preview(
        &self,
        thread: &ThreadId,
        path: &str,
        from_home: bool,
        item: Option<&str>,
        size: ImageSize,
    ) -> Result<crate::core::media::MediaData, CallError> {
        let query = Query::new(path, from_home, item, size);
        let mut preview = crate::core::media::Collector::new();
        self.receive_resource(thread, query, Destination::Preview(&mut preview))
            .await?;
        preview.finish().await.map_err(|source| CallError {
            forge: self.name.clone(),
            method: Method::GET,
            path: format!("/threads/{thread}/resource"),
            failure: Box::new(CallFailure::Preview(source)),
        })
    }

    pub async fn resource_into(
        &self,
        thread: &ThreadId,
        path: &str,
        from_home: bool,
        item: Option<&str>,
        destination: &mut (impl AsyncWrite + Send + Unpin),
    ) -> Result<(), CallError> {
        let query = Query::new(path, from_home, item, ImageSize::Original);
        self.receive_resource(thread, query, Destination::Writer(destination))
            .await
    }

    async fn receive_resource(
        &self,
        thread: &ThreadId,
        mut query: Query<'_>,
        mut destination: Destination<'_>,
    ) -> Result<(), CallError> {
        let route = format!("/threads/{thread}/resource");
        let failed = |failure| CallError {
            forge: self.name.clone(),
            method: Method::GET,
            path: route.clone(),
            failure: Box::new(failure),
        };
        let request = self.request(Method::GET, &route).query(&query);
        let total = match self.call_bytes(request, BodyLimit::RESOURCE).await {
            Ok(bytes) => return destination.append(0, bytes).await.map_err(failed),
            Err(error) => match error.refused() {
                Some(Failure::Resource(ResourceFailure::TooLarge {
                    subject: Limited::File,
                    actual: Some(total),
                    limit,
                })) if total > limit => *total,
                _ => return Err(error),
            },
        };
        let mut version = None;
        let mut offset = 0;
        query.edge = None;
        while offset < total {
            query.offset = Some(offset);
            let page: ResourceRange = self
                .call(self.request(Method::GET, &route).query(&query))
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
            destination
                .append(offset, page.bytes)
                .await
                .map_err(failed)?;
            offset += expected;
        }
        Ok(())
    }
}
