//! Open the page in a browser. Every user of this computer can read command
//! lines, so the link's key never appears in one.
use std::{
    fs::Permissions,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;

/// The page that leads to the link.
const DETOUR: &str = "open.html";

/// Best effort: the printed link works without it. Ends once nothing is left
/// behind, at the latest when the link has expired after `lifetime`.
pub(crate) async fn open(name: &str, link: &str, lifetime: Duration) {
    if let Err(error) = hand_over(name, link, lifetime).await {
        tracing::info!(name: "web.browser_not_opened",
             error = &error as &(dyn std::error::Error + 'static));
    }
}

async fn hand_over(name: &str, link: &str, lifetime: Duration) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        let script = format!("open location \"{link}\"\n");
        return start(&mut Command::new("/usr/bin/osascript"), script);
    }
    let directory = detour(name, link)?;
    let page = directory.path().join(DETOUR);
    start(Command::new("xdg-open").arg(page), String::new())?;
    tokio::time::sleep(lifetime).await;
    directory.close()
}

/// A file only this user can read, which sends the browser on to `link`.
fn detour(name: &str, link: &str) -> io::Result<TempDir> {
    let directory = tempfile::Builder::new()
        .prefix("hive-web-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let page = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<title>{name}</title>\n\
         <meta http-equiv=\"refresh\" content=\"0; url={link}\">\n\
         <a href=\"{link}\">Open {name}</a>\n"
    );
    let options = atomic_fs::Options::new()
        .with_mode(0o600)
        .with_durability(atomic_fs::Durability::AtomicVisible);
    let published = atomic_fs::PreparedCreate::new(directory.path().join(DETOUR), options)
        .and_then(|prepared| prepared.publish(page.as_bytes()));
    match published {
        Ok(()) => Ok(directory),
        Err(error) => {
            if error.retained().is_some() {
                // Somebody replaced the file, and what is there now is not ours to remove.
                let _ = directory.keep();
            }
            Err(io::Error::other(error))
        }
    }
}

/// Run a command with `input`, without waiting for it.
#[expect(
    clippy::disallowed_methods,
    reason = "This writes to the pipe of a child process, never to a file"
)]
fn start(command: &mut Command, input: String) -> io::Result<()> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        child.wait()
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_detour_is_private_and_leads_to_the_link() {
        let link = "http://127.0.0.1:4483/#key=abc-1_2";
        let directory = detour("Hive", link).unwrap();
        let page = directory.path().join(DETOUR);
        for (path, expected) in [(directory.path(), 0o700), (page.as_path(), 0o600)] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, expected, "{}", path.display());
        }
        let text = std::fs::read_to_string(&page).unwrap();
        assert!(
            text.contains(&format!("content=\"0; url={link}\"")),
            "{text}"
        );
    }
}
