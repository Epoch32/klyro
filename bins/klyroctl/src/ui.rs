use clap::builder::styling::{AnsiColor, Effects, Styles};
use comfy_table::{Cell, CellAlignment, ContentArrangement, Table, presets::UTF8_HORIZONTAL_ONLY};
use owo_colors::{OwoColorize, Stream, Style};
use serde::Serialize;

pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Magenta.on_default() | Effects::BOLD)
        .usage(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .literal(AnsiColor::BrightCyan.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::BrightBlack.on_default())
        .valid(AnsiColor::Green.on_default())
        .invalid(AnsiColor::Red.on_default() | Effects::BOLD)
        .error(AnsiColor::Red.on_default() | Effects::BOLD)
}

pub fn accent(text: &str) -> String {
    format!(
        "{}",
        text.if_supports_color(Stream::Stdout, |s| s.style(Style::new().magenta().bold()))
    )
}

pub fn bold(text: &str) -> String {
    format!("{}", text.if_supports_color(Stream::Stdout, |s| s.bold()))
}

pub fn dim(text: &str) -> String {
    format!(
        "{}",
        text.if_supports_color(Stream::Stdout, |s| s.bright_black())
    )
}

pub fn ok(text: &str) -> String {
    format!("{}", text.if_supports_color(Stream::Stdout, |s| s.green()))
}

pub fn warn(text: &str) -> String {
    format!("{}", text.if_supports_color(Stream::Stdout, |s| s.yellow()))
}

pub fn err(text: &str) -> String {
    format!(
        "{}",
        text.if_supports_color(Stream::Stderr, |s| s.style(Style::new().red().bold()))
    )
}

pub fn state_badge(state: &str) -> String {
    match state.to_ascii_lowercase().as_str() {
        "running" | "active" | "healthy" | "leader" | "ok" | "online" => {
            format!("{} {}", ok("●"), ok(state))
        }
        "starting" | "reloading" | "activating" | "pending" | "voter" | "bootstrap" => {
            format!("{} {}", warn("●"), warn(state))
        }
        "failed" | "error" | "inactive" | "down" | "missing" => {
            format!(
                "{} {}",
                "●".if_supports_color(Stream::Stdout, |s| s.red()),
                state.if_supports_color(Stream::Stdout, |s| s.red())
            )
        }
        _ => format!("{} {}", dim("○"), dim(state)),
    }
}

pub fn header_line(title: &str) {
    println!("{} {}", accent("◆"), bold(title));
}

pub fn print_kv(rows: &[(&str, String)]) {
    let width = rows.iter().map(|(k, _)| k.len()).max().unwrap_or(8) + 2;
    for (k, v) in rows {
        let padded = format!("{k:<width$}");
        println!("  {} {}", dim(&padded), v);
    }
}

pub fn new_table(headers: &[&str]) -> Table {
    let mut table = Table::new();
    table
        .load_preset(UTF8_HORIZONTAL_ONLY)
        .set_content_arrangement(ContentArrangement::Dynamic);
    let cells: Vec<Cell> = headers
        .iter()
        .map(|h| Cell::new(dim(h)).set_alignment(CellAlignment::Left))
        .collect();
    table.set_header(cells);
    table
}

pub fn print_json<T: Serialize>(value: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
