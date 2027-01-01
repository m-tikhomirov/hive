//! A built page, embedded so that the binary needs no files beside it.
use crate::reply::{self, Body, Refusal, Reply};
use http_body_util::{BodyExt as _, Full};
use hyper::{
    Response, StatusCode,
    body::Bytes,
    header::{self, HeaderMap, HeaderValue},
};
use sha2::{Digest, Sha256};

/// A file of the built page.
pub struct Asset {
    /// Where the browser finds it, such as `/assets/app.js`.
    pub path: &'static str,
    /// Its content type.
    pub kind: &'static str,
    pub body: &'static [u8],
}

/// The built files under a directory of the calling package, with their types.
#[macro_export]
macro_rules! assets {
    ($directory:literal: $($path:literal => $kind:literal),+ $(,)?) => {
        &[$($crate::Asset {
            path: $path,
            kind: $kind,
            body: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), $directory, $path)),
        }),+]
    };
}

const PAGE: &str = "/index.html";

pub(crate) struct Assets(Vec<(&'static Asset, HeaderValue)>);

impl Assets {
    pub(crate) fn new(assets: &'static [Asset]) -> Self {
        let tagged = assets.iter().map(|asset| {
            let tag = format!("\"{:x}\"", Sha256::digest(asset.body));
            #[expect(clippy::expect_used, reason = "Hexadecimal digits are a valid header.")]
            let tag = HeaderValue::try_from(tag).expect("valid entity tag");
            (asset, tag)
        });
        Self(tagged.collect())
    }

    /// A built file, or the page itself for every address the page handles.
    pub(crate) fn get(&self, path: &str, headers: &HeaderMap) -> Reply {
        let wanted = if path.starts_with("/assets/") {
            path
        } else {
            PAGE
        };
        let (asset, tag) = self
            .0
            .iter()
            .find(|(asset, _)| asset.path == wanted)
            .ok_or_else(Refusal::not_found)?;
        let unchanged = headers.get(header::IF_NONE_MATCH) == Some(tag);
        let mut response = Response::new(body(if unchanged { &[] } else { asset.body }));
        if unchanged {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
        }
        reply::set(&mut response, header::CONTENT_TYPE, asset.kind);
        // Names are stable, so browsers check the tag before reusing a copy.
        reply::set(&mut response, header::CACHE_CONTROL, "no-cache");
        response.headers_mut().insert(header::ETAG, tag.clone());
        Ok(response)
    }
}

fn body(bytes: &'static [u8]) -> Body {
    Full::new(Bytes::from_static(bytes)).boxed_unsync()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT: &[Asset] = &[
        Asset {
            path: PAGE,
            kind: "text/html; charset=utf-8",
            body: b"<!doctype html>",
        },
        Asset {
            path: "/assets/app.js",
            kind: "text/javascript; charset=utf-8",
            body: b"start()",
        },
        Asset {
            path: "/assets/app.css",
            kind: "text/css; charset=utf-8",
            body: b"body {}",
        },
    ];

    #[test]
    fn page_addresses_serve_the_page_and_unknown_files_do_not() {
        let assets = Assets::new(BUILT);
        for path in ["/", "/agents/dh1.aa.2.b.1", "/needs-you"] {
            let response = assets.get(path, &HeaderMap::new()).unwrap();
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/html; charset=utf-8"
            );
        }
        assert!(assets.get("/assets/missing.js", &HeaderMap::new()).is_err());
        assert!(assets.get("/assets/../secret", &HeaderMap::new()).is_err());
    }

    #[test]
    fn an_unchanged_file_is_not_sent_again() {
        let assets = Assets::new(BUILT);
        let first = assets.get("/assets/app.js", &HeaderMap::new()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, first.headers()[header::ETAG].clone());
        let second = assets.get("/assets/app.js", &headers).unwrap();
        assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
        let other = assets.get("/assets/app.css", &headers).unwrap();
        assert_eq!(other.status(), StatusCode::OK);
    }
}
