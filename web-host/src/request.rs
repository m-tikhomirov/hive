//! Reading what a page sends.
use crate::Refusal;
use http_body_util::{BodyExt, Limited};
use hyper::{
    Request, StatusCode,
    body::{Bytes, Incoming},
};
use serde::de::DeserializeOwned;
use std::time::Duration;

const BODY_TIMEOUT: Duration = Duration::from_secs(10);

pub fn invalid(message: &str) -> Refusal {
    Refusal::new(StatusCode::BAD_REQUEST, "invalid_request", message)
}

/// A value from the query string, as it was sent.
pub fn query<'a>(request: &'a Request<Incoming>, name: &str) -> Option<&'a str> {
    request
        .uri()
        .query()?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

/// The JSON of a request, up to `limit` bytes.
pub async fn body<T: DeserializeOwned>(
    request: Request<Incoming>,
    limit: usize,
) -> Result<T, Refusal> {
    let bytes = receive(request.into_body(), limit, BODY_TIMEOUT).await?;
    serde_json::from_slice(&bytes).map_err(|_| invalid("This request is not understood."))
}

async fn receive<B>(body: B, limit: usize, patience: Duration) -> Result<Bytes, Refusal>
where
    B: hyper::body::Body,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let received = tokio::time::timeout(patience, Limited::new(body, limit).collect())
        .await
        .map_err(|_| invalid("The request took too long to arrive."))?
        .map_err(|_| invalid("The request is too large or was cut short."))?;
    Ok(received.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use hyper::body::{Body, Frame};
    use std::{
        convert::Infallible,
        pin::Pin,
        task::{Context, Poll},
    };

    const LIMIT: usize = 100;

    /// A sender that never gets to the end.
    struct Unfinished;
    impl Body for Unfinished {
        type Data = Bytes;
        type Error = Infallible;
        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
            Poll::Pending
        }
    }

    #[tokio::test]
    async fn bodies_are_limited_in_size_and_time() {
        let sized = |bytes: usize| Full::new(Bytes::from(vec![b' '; bytes]));
        assert!(receive(sized(LIMIT), LIMIT, BODY_TIMEOUT).await.is_ok());
        assert!(
            receive(sized(LIMIT + 1), LIMIT, BODY_TIMEOUT)
                .await
                .is_err()
        );
        let moment = Duration::from_millis(10);
        assert!(receive(Unfinished, LIMIT, moment).await.is_err());
    }
}
