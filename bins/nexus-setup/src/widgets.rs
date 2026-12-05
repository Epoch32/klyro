use crate::{ALL_STEPS, ActiveFieldKind, Step, WizardApp};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap};
use ratatui::Frame;

// Muted pastel palette — calm, low-glare, readable on dark terminals and Linux VT.
pub(crate) const C_ACCENT: Color = Color::Rgb(142, 174, 224); // soft periwinkle
pub(crate) const C_SAGE: Color = Color::Rgb(152, 195, 165); // muted sage
pub(crate) const C_SAND: Color = Color::Rgb(218, 190, 148); // warm sand
pub(crate) const C_ROSE: Color = Color::Rgb(214, 146, 156); // muted rose
pub(crate) const C_TEXT: Color = Color::Rgb(220, 226, 236); // soft alabaster
pub(crate) const C_MUTED: Color = Color::Rgb(142, 152, 170); // cool slate gray
pub(crate) const C_DIM: Color = Color::Rgb(86, 94, 112); // quiet hairline / inactive
pub(crate) const C_SURFACE: Color = Color::Rgb(42, 48, 60); // subtle focused surface


pub(crate) fn card_block(title: &'static str) -> Block<'static> {
    Block::default()
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(C_MUTED),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(C_DIM))
        .padding(Padding::new(2, 2, 1, 1))
}

pub(crate) fn kv_dot_row(ready: bool, label: &str, value: String) -> Line<'static> {
    let (dot, dot_color) = if ready { ("●", C_SAGE) } else { ("○", C_SAND) };
    Line::from(vec![
        Span::styled(format!("{dot}  "), Style::default().fg(dot_color)),
        Span::styled(format!("{label:<14}"), Style::default().fg(C_MUTED)),
        Span::styled(value, Style::default().fg(C_TEXT)),
    ])
}

pub(crate) fn kv_row(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<16}"), Style::default().fg(C_MUTED)),
        Span::styled(value, Style::default().fg(C_TEXT)),
    ])
}

pub(crate) fn push_text_field(
    lines: &mut Vec<Line<'static>>,
    selected: bool,
    label: &'static str,
    help: &'static str,
    value: &str,
    input_width: usize,
) {
    let prefix = if selected {
        Span::styled("▍ ", Style::default().fg(C_ACCENT))
    } else {
        Span::raw("  ")
    };
    let label_style = if selected {
        Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_MUTED)
    };
    lines.push(Line::from(vec![prefix, Span::styled(label, label_style)]));

    if selected {
        let trailing = " ".repeat(input_width.saturating_sub(value.chars().count()).max(1));
        lines.push(Line::from(vec![
            Span::styled("▍ ", Style::default().fg(C_ACCENT)),
            Span::styled(format!(" {value}"), Style::default().fg(C_TEXT).bg(C_SURFACE)),
            Span::styled("▎", Style::default().fg(C_ACCENT).bg(C_SURFACE)),
            Span::styled(trailing, Style::default().bg(C_SURFACE)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("▍ ", Style::default().fg(C_DIM)),
            Span::styled(help, Style::default().fg(C_MUTED)),
        ]));
    } else {
        let (display, style) = if value.is_empty() {
            (" (empty)".to_string(), Style::default().fg(C_DIM))
        } else {
            (format!(" {value}"), Style::default().fg(C_TEXT))
        };
        lines.push(Line::from(vec![Span::raw("  "), Span::styled(display, style)]));
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(help, Style::default().fg(C_DIM)),
        ]));
    }
    lines.push(Line::raw(""));
}

pub(crate) fn push_selector_field(
    lines: &mut Vec<Line<'static>>,
    selected: bool,
    label: &'static str,
    help: &'static str,
    options: &[(&'static str, bool)],
) {
    let prefix = if selected {
        Span::styled("▍ ", Style::default().fg(C_ACCENT))
    } else {
        Span::raw("  ")
    };
    let label_style = if selected {
        Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_MUTED)
    };
    lines.push(Line::from(vec![prefix, Span::styled(label, label_style)]));

    let mut row = vec![if selected {
        Span::styled("▍ ", Style::default().fg(C_ACCENT))
    } else {
        Span::raw("  ")
    }];

    for (idx, (opt_label, is_active)) in options.iter().enumerate() {
        if idx > 0 {
            row.push(Span::raw("  "));
        }
        if *is_active && selected {
            row.push(Span::styled(" ● ", Style::default().fg(C_ACCENT).bg(C_SURFACE)));
            row.push(Span::styled(
                format!("{opt_label} "),
                Style::default()
                    .fg(C_TEXT)
                    .bg(C_SURFACE)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if *is_active {
            row.push(Span::styled(" ● ", Style::default().fg(C_SAGE)));
            row.push(Span::styled(
                format!("{opt_label} "),
                Style::default().fg(C_TEXT),
            ));
        } else {
            row.push(Span::styled(" ○ ", Style::default().fg(C_DIM)));
            row.push(Span::styled(
                format!("{opt_label} "),
                Style::default().fg(C_MUTED),
            ));
        }
    }
    lines.push(Line::from(row));

    let help_prefix = if selected {
        Span::styled("▍ ", Style::default().fg(C_DIM))
    } else {
        Span::raw("  ")
    };
    let help_color = if selected { C_MUTED } else { C_DIM };
    lines.push(Line::from(vec![
        help_prefix,
        Span::styled(help, Style::default().fg(help_color)),
    ]));
    lines.push(Line::raw(""));
}

pub(crate) fn render_header(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let bar = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(C_DIM))
        .padding(Padding::new(2, 2, 0, 0));
    let inner = bar.inner(area);
    frame.render_widget(bar, area);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(inner);

    let left = Paragraph::new(Line::from(vec![
        Span::styled("◆ NEXUS", Style::default().fg(C_ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled("   Appliance First-Boot Setup", Style::default().fg(C_MUTED)),
    ]));
    let right = Paragraph::new(Line::from(vec![
        Span::styled(&app.hw.primary_ip, Style::default().fg(C_MUTED)),
        Span::styled("   ·   ", Style::default().fg(C_DIM)),
        Span::styled(
            format!("Step {} of {}", app.step.index() + 1, ALL_STEPS.len()),
            Style::default().fg(C_TEXT),
        ),
    ]))
    .alignment(Alignment::Right);

    frame.render_widget(left, cols[0]);
    frame.render_widget(right, cols[1]);
}

pub(crate) fn render_sidebar(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rail = Block::default()
        .borders(Borders::RIGHT)
        .border_style(Style::default().fg(C_DIM))
        .padding(Padding::new(2, 2, 1, 1));
    let inner = rail.inner(area);
    frame.render_widget(rail, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(14), Constraint::Length(8)])
        .split(inner);

    let active_idx = app.step.index();
    let mut step_lines = vec![
        Line::styled("SETUP STEPS", Style::default().fg(C_DIM)),
        Line::raw(""),
    ];
    for (i, (_, title, subtitle)) in ALL_STEPS.iter().enumerate() {
        if i < active_idx {
            step_lines.push(Line::from(vec![
                Span::styled("  ✓  ", Style::default().fg(C_SAGE)),
                Span::styled(*title, Style::default().fg(C_MUTED)),
            ]));
            step_lines.push(Line::styled(
                format!("     {subtitle}"),
                Style::default().fg(C_DIM),
            ));
        } else if i == active_idx {
            let pad = " ".repeat(18usize.saturating_sub(title.len()));
            step_lines.push(Line::from(vec![
                Span::styled("▍ ", Style::default().fg(C_ACCENT)),
                Span::styled(" ● ", Style::default().fg(C_ACCENT).bg(C_SURFACE)),
                Span::styled(
                    format!("{title}{pad}"),
                    Style::default()
                        .fg(C_TEXT)
                        .bg(C_SURFACE)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            step_lines.push(Line::from(vec![
                Span::styled("▍ ", Style::default().fg(C_DIM)),
                Span::styled(format!("   {subtitle}"), Style::default().fg(C_MUTED)),
            ]));
        } else {
            step_lines.push(Line::from(vec![
                Span::styled("  ○  ", Style::default().fg(C_DIM)),
                Span::styled(*title, Style::default().fg(C_DIM)),
            ]));
            step_lines.push(Line::styled(
                format!("     {subtitle}"),
                Style::default().fg(C_DIM),
            ));
        }
        step_lines.push(Line::raw(""));
    }
    frame.render_widget(Paragraph::new(step_lines), sections[0]);

    let host_snapshot = vec![
        Line::styled("HOST SNAPSHOT", Style::default().fg(C_DIM)),
        Line::raw(""),
        Line::from(vec![
            Span::styled("CPU  ", Style::default().fg(C_DIM)),
            Span::styled(
                format!("{} cores  ·  {} GiB", app.hw.cpu_cores, app.hw.total_ram_gib),
                Style::default().fg(C_MUTED),
            ),
        ]),
        Line::from(vec![
            Span::styled("KVM  ", Style::default().fg(C_DIM)),
            Span::styled(
                if app.hw.kvm_available { "Ready" } else { "Containers only" },
                Style::default().fg(if app.hw.kvm_available { C_SAGE } else { C_SAND }),
            ),
        ]),
        Line::from(vec![
            Span::styled("GPU  ", Style::default().fg(C_DIM)),
            Span::styled(
                if app.hw.gpu_detected { "Local GPU" } else { "Cloud spillover" },
                Style::default().fg(if app.hw.gpu_detected { C_SAGE } else { C_MUTED }),
            ),
        ]),
        Line::from(vec![
            Span::styled("IP   ", Style::default().fg(C_DIM)),
            Span::styled(&app.hw.primary_ip, Style::default().fg(C_MUTED)),
        ]),
    ];
    let snapshot_block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(C_DIM))
        .padding(Padding::new(0, 0, 1, 0));
    frame.render_widget(Paragraph::new(host_snapshot).block(snapshot_block), sections[1]);
}

pub(crate) fn render_compact_stepper(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let active_idx = app.step.index();
    let mut spans = vec![Span::raw("  ")];
    for (i, (_, label, _)) in ALL_STEPS.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(C_DIM)));
        }
        if i < active_idx {
            spans.push(Span::styled("✓ ", Style::default().fg(C_SAGE)));
            spans.push(Span::styled(*label, Style::default().fg(C_MUTED)));
        } else if i == active_idx {
            spans.push(Span::styled("● ", Style::default().fg(C_ACCENT)));
            spans.push(Span::styled(
                *label,
                Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(*label, Style::default().fg(C_DIM)));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

pub(crate) fn render_step_title(frame: &mut Frame<'_>, area: Rect, title: &'static str, subtitle: &'static str) {
    let lines = vec![
        Line::styled(
            title,
            Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(subtitle, Style::default().fg(C_MUTED)),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

pub(crate) fn numbered_step_row(num: &'static str, title: &'static str, detail: &'static str) -> Vec<Line<'static>> {
    vec![
        Line::from(vec![
            Span::styled(format!("{num}  "), Style::default().fg(C_ACCENT)),
            Span::styled(title, Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD)),
        ]),
        Line::styled(format!("   {detail}"), Style::default().fg(C_MUTED)),
    ]
}


pub(crate) fn build_footer_line(pairs: &[(&'static str, &'static str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (idx, (k, d)) in pairs.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled("   ·   ", Style::default().fg(C_DIM)));
        }
        spans.push(Span::styled(*k, Style::default().fg(C_ACCENT)));
        spans.push(Span::styled(format!(" {d}"), Style::default().fg(C_MUTED)));
    }
    Line::from(spans)
}

pub(crate) fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let bar = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(C_DIM))
        .padding(Padding::new(2, 2, 0, 0));
    let inner = bar.inner(area);
    frame.render_widget(bar, area);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(30), Constraint::Length(16)])
        .split(inner);

    let left_line = match app.step {
        Step::Preflight => build_footer_line(&[("Enter", "Continue"), ("q", "Quit")]),
        Step::Review => build_footer_line(&[("Enter", "Validate & Write"), ("Esc", "Back")]),
        Step::Done => build_footer_line(&[("Enter / q", "Finish & Exit")]),
        _ => match app.active_field_kind() {
            ActiveFieldKind::Toggle => build_footer_line(&[
                ("←/→ / Space", "Switch"),
                ("↑/↓ / Tab", "Move"),
                ("Enter", "Next Step"),
                ("Esc", "Back"),
            ]),
            ActiveFieldKind::Text => build_footer_line(&[
                ("Type", "Edit"),
                ("↑/↓ / Tab", "Move"),
                ("Enter", "Next Step"),
                ("Esc", "Back"),
            ]),
            ActiveFieldKind::None => build_footer_line(&[("Enter", "Next Step"), ("Esc", "Back")]),
        },
    };
    let right_line = build_footer_line(&[("Ctrl+C", "Quit")]);

    frame.render_widget(Paragraph::new(left_line), cols[0]);
    frame.render_widget(Paragraph::new(right_line).alignment(Alignment::Right), cols[1]);
}

