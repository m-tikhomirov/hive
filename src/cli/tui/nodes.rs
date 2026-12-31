//! The same reachability and capabilities as the CLI and hosted directory.
use super::{Block, Clear, Frame, Paragraph, Rect, Value};
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("-")
}
fn list(v: &Value) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .map(text)
        .collect::<Vec<_>>()
        .join(", ")
}
pub(super) fn lines(tree: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for node in tree["nodes"].as_array().into_iter().flatten() {
        let status = if node["local"] == true {
            "local"
        } else if node["online"] == true {
            "online"
        } else {
            "offline (cached)"
        };
        let seen = node["observed_at"]
            .as_u64()
            .map_or_else(String::new, |time| format!("  last seen {time}"));
        lines.push(format!("{}  {status}{seen}", text(&node["alias"])));
        if !node["operations"].is_array() {
            lines.push("  No inventory received".into());
            continue;
        }
        lines.push(format!("  Operations  {}", list(&node["operations"])));
        if let Some(projects) = node["projects"].as_object() {
            for (name, p) in projects {
                lines.push(format!(
                    "  Project {name}  [{}]  {}",
                    text(&p["sandbox"]),
                    list(&p["roles"])
                ));
            }
        }
        for store in node["combs"].as_array().into_iter().flatten() {
            lines.push(format!(
                "  Comb {}  {}",
                text(&store["name"]),
                text(&store["id"])
            ));
        }
    }
    for line in &mut lines {
        line.retain(|c| !c.is_control());
    }
    lines
}
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    lines: &[String],
    scroll: &mut usize,
    connected: bool,
) {
    let title = if connected {
        " Nodes • ↑ ↓ scroll • Esc close "
    } else {
        " Nodes • daemon disconnected • cached • Esc close "
    };
    let block = Block::bordered().title(title);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let width = usize::from(inner.width.max(1));
    let mut rows = Vec::new();
    for line in lines {
        for chunk in line.chars().collect::<Vec<_>>().chunks(width) {
            rows.push(chunk.iter().collect::<String>());
        }
    }
    if rows.is_empty() {
        rows.push("No mesh nodes to show.".to_owned());
    }
    let height = usize::from(inner.height);
    *scroll = (*scroll).min(rows.len().saturating_sub(height));
    frame.render_widget(Paragraph::new(rows[*scroll..].join("\n")), inner);
}
