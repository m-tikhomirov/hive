//! Find the other product's page on this computer, so that the two can link to
//! each other. Nothing but its name is asked for, and no key is sent.
use serde::{Deserialize, Serialize};
use std::{io, net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};

/// The page of the other product, at its usual port.
pub struct Neighbour {
    pub name: &'static str,
    pub port: u16,
}

/// Where `GET` names the page that answers, for everybody.
pub(crate) const INTRODUCTION: &str = "page";

#[derive(Serialize, Deserialize)]
pub(crate) struct Introduction {
    pub page: String,
}

#[derive(Serialize)]
pub(crate) struct Found {
    name: &'static str,
    address: String,
}

const PATIENCE: Duration = Duration::from_millis(500);
/// More than an introduction with its headers needs.
const ANSWER_BYTES: u64 = 8 * 1024;

impl Neighbour {
    /// None while something else or nothing listens there.
    pub(crate) async fn find(&self) -> Option<Found> {
        let answer = tokio::time::timeout(PATIENCE, self.ask())
            .await
            .ok()?
            .ok()?;
        let body = answer.split_once("\r\n\r\n")?.1;
        let Introduction { page } = serde_json::from_str(body).ok()?;
        (page == self.name).then(|| Found {
            name: self.name,
            address: format!("http://127.0.0.1:{}", self.port),
        })
    }

    async fn ask(&self) -> io::Result<String> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?;
        let request = format!(
            "GET /api/{INTRODUCTION} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            self.port
        );
        stream.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        stream
            .take(ANSWER_BYTES)
            .read_to_string(&mut answer)
            .await?;
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// What is found when `answer` is all that the port says.
    async fn found(answer: &'static str) -> Option<String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Closing with an unread request would reset the connection.
            assert!(stream.read(&mut [0; 1024]).await.unwrap() > 0);
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        let neighbour = Neighbour { name: "Comb", port };
        let found = neighbour.find().await?;
        assert_eq!(found.address, format!("http://127.0.0.1:{port}"));
        Some(found.name.to_owned())
    }

    #[tokio::test]
    async fn only_the_page_itself_is_a_neighbour() {
        let page = found("HTTP/1.1 200 OK\r\ncontent-length: 15\r\n\r\n{\"page\":\"Comb\"}");
        assert_eq!(page.await.as_deref(), Some("Comb"));
        for answer in [
            "HTTP/1.1 200 OK\r\n\r\n{\"page\":\"Other\"}",
            "HTTP/1.1 404 Not Found\r\n\r\n",
            "SSH-2.0",
            "",
        ] {
            assert_eq!(found(answer).await, None, "{answer}");
        }
    }
}
