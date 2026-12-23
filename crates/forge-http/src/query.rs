use crate::routes::{Failure, Rejected};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;

pub(crate) struct Query<T>(pub(crate) T);

impl<T: DeserializeOwned + Send, S: Sync> FromRequestParts<S> for Query<T> {
    type Rejection = Failure;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Failure>> + Send {
        std::future::ready(
            axum::extract::Query::try_from_uri(&parts.uri)
                .map(|axum::extract::Query(query)| Self(query))
                .map_err(|rejection| Rejected::Query(rejection).into()),
        )
    }
}
