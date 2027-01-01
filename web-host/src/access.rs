//! Who may use the page: whoever holds the key from the printed link.
//!
//! The key travels in the link's fragment, which browsers never send, and then
//! in an `Authorization` header. A cookie would reach every other local port.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::header::{AUTHORIZATION, HOST, HeaderMap};
use sha2::{Digest, Sha256};
use std::{
    io,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

const KEY_BYTES: usize = 32;
/// The link passed to the browser goes through other programs, so it carries
/// its own key, which works once and only for this long.
const OPENING_LIFETIME: Duration = Duration::from_secs(60);

pub(crate) struct Access {
    /// What follows the name in an address. Browsers leave out port 80.
    port: String,
    key: String,
    opening: Mutex<Option<Opening>>,
}

struct Opening {
    key: String,
    until: Instant,
}

impl Access {
    pub(crate) fn new(port: u16) -> io::Result<Self> {
        Ok(Self {
            port: if port == 80 {
                String::new()
            } else {
                format!(":{port}")
            },
            key: random_key()?,
            opening: Mutex::new(None),
        })
    }

    pub(crate) fn link(&self) -> String {
        self.link_with(&self.key)
    }

    /// A link for opening the browser, good for one use, and how long it works.
    pub(crate) fn opening_link(&self) -> io::Result<(String, Duration)> {
        let key = random_key()?;
        let link = self.link_with(&key);
        *self.opening() = Some(Opening {
            key,
            until: Instant::now() + OPENING_LIFETIME,
        });
        Ok((link, OPENING_LIFETIME))
    }

    fn link_with(&self, key: &str) -> String {
        format!("http://127.0.0.1{}/#key={key}", self.port)
    }

    /// A page elsewhere can point its own host name at this address; only the
    /// names people use for this computer are served.
    pub(crate) fn host_allowed(&self, headers: &HeaderMap) -> bool {
        headers
            .get(HOST)
            .and_then(|host| host.to_str().ok())
            .and_then(|host| {
                host.strip_prefix("127.0.0.1")
                    .or_else(|| host.strip_prefix("localhost"))
            })
            .is_some_and(|port| port == self.port)
    }

    pub(crate) fn signed_in(&self, headers: &HeaderMap) -> bool {
        headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|offered| same(offered, &self.key))
    }

    /// Exchange a link's key for the key requests carry.
    pub(crate) fn sign_in(&self, offered: &str) -> Option<&str> {
        let accepted = same(offered, &self.key) || self.use_opening(offered);
        accepted.then_some(self.key.as_str())
    }

    fn use_opening(&self, offered: &str) -> bool {
        self.opening()
            .take_if(|opening| same(offered, &opening.key))
            .is_some_and(|opening| Instant::now() < opening.until)
    }

    fn opening(&self) -> std::sync::MutexGuard<'_, Option<Opening>> {
        self.opening.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn expire_opening(&self) {
        if let Some(opening) = self.opening().as_mut() {
            opening.until = Instant::now();
        }
    }
}

fn random_key() -> io::Result<String> {
    let mut bytes = [0; KEY_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Compare digests, so timing says nothing about the key itself.
fn same(offered: &str, key: &str) -> bool {
    Sha256::digest(offered) == Sha256::digest(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::{HeaderName, HeaderValue};

    fn with(name: HeaderName, value: &str) -> HeaderMap {
        HeaderMap::from_iter([(name, HeaderValue::from_str(value).unwrap())])
    }

    fn key_of(link: &str) -> &str {
        link.split_once("#key=").unwrap().1
    }

    #[test]
    fn only_local_names_with_this_port_are_served() {
        let access = Access::new(4483).unwrap();
        for host in ["127.0.0.1:4483", "localhost:4483"] {
            assert!(access.host_allowed(&with(HOST, host)), "{host}");
        }
        for host in [
            "127.0.0.1",
            "127.0.0.1:80",
            "evil.test:4483",
            "localhost.evil.test:4483",
            "",
        ] {
            assert!(!access.host_allowed(&with(HOST, host)), "{host}");
        }
        assert!(!access.host_allowed(&HeaderMap::new()));
        let plain = Access::new(80).unwrap();
        assert!(plain.link().starts_with("http://127.0.0.1/#key="));
        assert!(plain.host_allowed(&with(HOST, "localhost")));
        assert!(!plain.host_allowed(&with(HOST, "localhost:4483")));
    }

    #[test]
    fn requests_need_the_exact_key() {
        let access = Access::new(1).unwrap();
        let key = key_of(&access.link()).to_owned();
        assert!(access.signed_in(&with(AUTHORIZATION, &format!("Bearer {key}"))));
        for value in [
            key.clone(),
            format!("Basic {key}"),
            format!("Bearer {key}x"),
            "Bearer ".into(),
        ] {
            assert!(!access.signed_in(&with(AUTHORIZATION, &value)), "{value}");
        }
        assert!(!access.signed_in(&HeaderMap::new()));
    }

    #[test]
    fn the_printed_link_is_reusable_and_the_opening_link_is_not() {
        let access = Access::new(1).unwrap();
        let (printed, opening) = (access.link(), access.opening_link().unwrap().0);
        assert_ne!(printed, opening);
        assert_eq!(access.sign_in("wrong"), None);
        for _ in 0..2 {
            assert_eq!(access.sign_in(key_of(&printed)), Some(key_of(&printed)));
        }
        assert_eq!(access.sign_in(key_of(&opening)), Some(key_of(&printed)));
        assert_eq!(access.sign_in(key_of(&opening)), None);
    }

    #[test]
    fn the_opening_link_expires() {
        let access = Access::new(1).unwrap();
        let (opening, _) = access.opening_link().unwrap();
        access.expire_opening();
        assert_eq!(access.sign_in(key_of(&opening)), None);
    }
}
