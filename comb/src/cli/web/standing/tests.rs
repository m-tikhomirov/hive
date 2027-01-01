use super::*;
use comb::{Comb, Error};

const TEXT: &str = "---\ntitle: Payments\ntype: component\n---\n\nIt charges.\n";

fn listed(slug: &str, content: &str) -> Summary {
    Summary {
        slug: slug.parse().unwrap(),
        title: "Payments".into(),
        kind: "component".into(),
        hash: ContentHash::digest(content),
        unverified: false,
    }
}

fn list(standings: &mut Standings, page: &Summary) -> Value {
    standings.list(vec![page.clone()]).unwrap()
}

/// What Comb answers about a page that somebody edited by hand, so that nobody reviewed it.
fn edited(slug: &str) -> Value {
    let root = tempfile::tempdir().unwrap();
    let mut comb = Comb::init(root.path()).unwrap();
    let file = root.path().join(format!("{slug}.md"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, TEXT).unwrap();
    comb.sync().unwrap();
    value(comb.get(&slug.parse().unwrap()).unwrap()).unwrap()
}

#[test]
fn a_page_that_was_not_read_yet_is_not_called_reviewed() {
    // Its summary is reviewed, but nobody has looked at its evidence yet.
    let page = listed("components/a", "a");
    assert!(!page.unverified);
    let reply = list(&mut Standings::default(), &page);
    assert_eq!(reply[0]["known"], false);
    assert_eq!(reply[0]["reviewed"], false);
}

#[test]
fn a_page_that_cannot_be_read_waits_and_is_tried_again_after_the_others() {
    let mut standings = Standings::default();
    let (broken, other) = (listed("components/a", "a"), listed("components/b", "b"));
    standings.learn(broken.clone(), Err(Error::internal_serialization()));
    let reply = list(&mut standings, &broken);
    assert_eq!(reply[0]["known"], true);
    assert_eq!(
        (&reply[0]["reviewed"], &reply[0]["waits"]),
        (&false.into(), &true.into())
    );
    let unread = standings.unread(&[broken, other]);
    let slugs: Vec<_> = unread.iter().map(|page| page.slug.as_str()).collect();
    assert_eq!(slugs, ["components/b", "components/a"]);
}

#[test]
fn a_page_that_is_gone_is_not_listed_until_it_is_back() {
    let mut standings = Standings::default();
    let before = listed("components/a", "a");
    standings.learn(before.clone(), Err(Error::not_found()));
    assert_eq!(list(&mut standings, &before), serde_json::json!([]));
    let again = listed("components/a", "b");
    assert_eq!(list(&mut standings, &again)[0]["known"], false);
}

#[test]
fn a_page_that_changes_after_it_was_listed_is_what_it_says_now() {
    let slug = "components/payments";
    let mut standings = Standings::default();
    let found = edited(slug);
    let before = listed(slug, "before");
    let now = Summary {
        hash: found["hash"].as_str().unwrap().parse().unwrap(),
        ..before.clone()
    };
    standings.learn(before.clone(), Ok(found));
    for page in [&before, &now] {
        let reply = list(&mut standings, page);
        assert_eq!(reply[0]["hash"], value(&now.hash).unwrap());
        assert_eq!(
            (&reply[0]["reviewed"], &reply[0]["waits"]),
            (&false.into(), &true.into())
        );
    }
    // Only the content that Comb lists by now is settled.
    assert_eq!(standings.unread(&[before]).len(), 1);
    assert!(standings.unread(&[now]).is_empty());
}
