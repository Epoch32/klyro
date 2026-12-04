mod config;
mod probe;

use anyhow::Result;
use clap::Parser;
use config::{ClusterMode, SetupAnswers, StorageBackend, write_setup_output};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use probe::HardwareSummary;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::io;
use std::path::PathBuf;

// Muted pastel palette — calm, low-glare, readable on dark terminals and Linux VT.
const C_ACCENT: Color = Color::Rgb(142, 174, 224); // soft periwinkle
const C_SAGE: Color = Color::Rgb(152, 195, 165); // muted sage
const C_SAND: Color = Color::Rgb(218, 190, 148); // warm sand
const C_ROSE: Color = Color::Rgb(214, 146, 156); // muted rose
const C_TEXT: Color = Color::Rgb(220, 226, 236); // soft alabaster
const C_MUTED: Color = Color::Rgb(142, 152, 170); // cool slate gray
const C_DIM: Color = Color::Rgb(86, 94, 112); // quiet hairline / inactive
const C_SURFACE: Color = Color::Rgb(42, 48, 60); // subtle focused surface

#[derive(Debug, Parser)]
#[command(name = "nexus-setup", version, about = "Nexus first-boot TUI setup wizard")]
struct Args {
    /// Directory to write Nexus configuration manifests.
    #[arg(long, default_value = "/etc/nexus")]
    etc_dir: PathBuf,

    /// Directory for Nexus daemon state and `.setup-complete` marker.
    #[arg(long, default_value = "/var/lib/nexus")]
    state_dir: PathBuf,

    /// Write default configuration non-interactively (useful for automated tests/preseed).
    #[arg(long)]
    non_interactive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Preflight,
    Cluster,
    Storage,
    CloudOffload,
    Review,
    Done,
}

const ALL_STEPS: &[(Step, &str, &str)] = &[
    (Step::Preflight, "Welcome", "Overview & preflight"),
    (Step::Cluster, "Cluster", "Node identity & Raft"),
    (Step::Storage, "Storage", "Local pool & NVMe cache"),
    (Step::CloudOffload, "Cloud S3", "Optional cold tier"),
    (Step::Review, "Review", "Validate & apply"),
    (Step::Done, "Complete", "Endpoints & summary"),
];

impl Step {
    fn index(self) -> usize {
        ALL_STEPS
            .iter()
            .position(|(s, _, _)| *s == self)
            .unwrap_or(0)
    }

    fn next(self) -> Self {
        match self {
            Self::Preflight => Self::Cluster,
            Self::Cluster => Self::Storage,
            Self::Storage => Self::CloudOffload,
            Self::CloudOffload => Self::Review,
            Self::Review => Self::Done,
            Self::Done => Self::Done,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Preflight => Self::Preflight,
            Self::Cluster => Self::Preflight,
            Self::Storage => Self::Cluster,
            Self::CloudOffload => Self::Storage,
            Self::Review => Self::CloudOffload,
            Self::Done => Self::Review,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveFieldKind {
    None,
    Text,
    Toggle,
}

struct WizardApp {
    step: Step,
    hw: HardwareSummary,
    ans: SetupAnswers,
    etc_dir: PathBuf,
    state_dir: PathBuf,
    field_idx: usize,
    written_files: Vec<String>,
    error_msg: Option<String>,
}

impl WizardApp {
    fn new(hw: HardwareSummary, etc_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            step: Step::Preflight,
            hw,
            ans: SetupAnswers::default(),
            etc_dir,
            state_dir,
            field_idx: 0,
            written_files: Vec::new(),
            error_msg: None,
        }
    }

    fn active_field_kind(&self) -> ActiveFieldKind {
        match (self.step, self.field_idx) {
            (Step::Cluster, 0) | (Step::Storage, 1 | 2) => ActiveFieldKind::Text,
            (Step::Cluster, 2) if self.ans.cluster_mode == ClusterMode::JoinExisting => {
                ActiveFieldKind::Text
            }
            (Step::CloudOffload, 1 | 2) if self.ans.enable_s3_offload => ActiveFieldKind::Text,
            (Step::Cluster, 1) | (Step::Storage, 0) | (Step::CloudOffload, 0) => {
                ActiveFieldKind::Toggle
            }
            _ => ActiveFieldKind::None,
        }
    }

    fn active_text_mut(&mut self) -> Option<&mut String> {
        match (self.step, self.field_idx) {
            (Step::Cluster, 0) => Some(&mut self.ans.hostname),
            (Step::Cluster, 2) if self.ans.cluster_mode == ClusterMode::JoinExisting => {
                Some(&mut self.ans.seed_url)
            }
            (Step::Storage, 1) => Some(&mut self.ans.local_pool),
            (Step::Storage, 2) => Some(&mut self.ans.cache_size),
            (Step::CloudOffload, 1) if self.ans.enable_s3_offload => Some(&mut self.ans.s3_endpoint),
            (Step::CloudOffload, 2) if self.ans.enable_s3_offload => Some(&mut self.ans.s3_bucket),
            _ => None,
        }
    }

    fn field_count(&self) -> usize {
        match self.step {
            Step::Cluster => {
                if self.ans.cluster_mode == ClusterMode::JoinExisting {
                    3
                } else {
                    2
                }
            }
            Step::Storage => 3,
            Step::CloudOffload => {
                if self.ans.enable_s3_offload {
                    3
                } else {
                    1
                }
            }
            _ => 0,
        }
    }

    fn cycle_toggle(&mut self, forward: bool) {
        match (self.step, self.field_idx) {
            (Step::Cluster, 1) => {
                self.ans.cluster_mode = match self.ans.cluster_mode {
                    ClusterMode::BootstrapNew => ClusterMode::JoinExisting,
                    ClusterMode::JoinExisting => ClusterMode::BootstrapNew,
                };
            }
            (Step::Storage, 0) => {
                self.ans.storage_backend = if forward {
                    self.ans.storage_backend.next()
                } else {
                    self.ans.storage_backend.prev()
                };
            }
            (Step::CloudOffload, 0) => {
                self.ans.enable_s3_offload = !self.ans.enable_s3_offload;
            }
            _ => {}
        }
    }
}

fn card_block(title: &'static str) -> Block<'static> {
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

fn kv_dot_row(ready: bool, label: &str, value: String) -> Line<'static> {
    let (dot, dot_color) = if ready { ("●", C_SAGE) } else { ("○", C_SAND) };
    Line::from(vec![
        Span::styled(format!("{dot}  "), Style::default().fg(dot_color)),
        Span::styled(format!("{label:<14}"), Style::default().fg(C_MUTED)),
        Span::styled(value, Style::default().fg(C_TEXT)),
    ])
}

fn kv_row(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<16}"), Style::default().fg(C_MUTED)),
        Span::styled(value, Style::default().fg(C_TEXT)),
    ])
}

fn push_text_field(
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

fn push_selector_field(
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

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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

fn render_sidebar(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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

fn render_compact_stepper(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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

fn render_step_title(frame: &mut Frame<'_>, area: Rect, title: &'static str, subtitle: &'static str) {
    let lines = vec![
        Line::styled(
            title,
            Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(subtitle, Style::default().fg(C_MUTED)),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn numbered_step_row(num: &'static str, title: &'static str, detail: &'static str) -> Vec<Line<'static>> {
    vec![
        Line::from(vec![
            Span::styled(format!("{num}  "), Style::default().fg(C_ACCENT)),
            Span::styled(title, Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD)),
        ]),
        Line::styled(format!("   {detail}"), Style::default().fg(C_MUTED)),
    ]
}

fn render_preflight_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(12),
            Constraint::Length(3),
        ])
        .split(area);

    render_step_title(
        frame,
        rows[0],
        "Welcome to Nexus",
        "Guided first-boot appliance setup. Nothing is written to disk until you confirm on the Review step.",
    );

    let mut overview_lines = vec![
        Line::styled("WHAT THIS SETUP WILL DO", Style::default().fg(C_DIM)),
        Line::raw(""),
    ];
    overview_lines.extend(numbered_step_row(
        "1.",
        "Node Identity & Raft Cluster",
        "Set your hostname and bootstrap a new HA cluster or join an existing leader.",
    ));
    overview_lines.push(Line::raw(""));
    overview_lines.extend(numbered_step_row(
        "2.",
        "Local Storage & Hot NVMe Cache",
        "Choose ZFS, LVM-thin, or Directory storage and set your local cache cap.",
    ));
    overview_lines.push(Line::raw(""));
    overview_lines.extend(numbered_step_row(
        "3.",
        "Optional Cloud S3 Offload",
        "Connect Cloudflare R2, Backblaze B2, or AWS S3 with a monthly spend guardrail.",
    ));
    overview_lines.push(Line::raw(""));
    overview_lines.extend(numbered_step_row(
        "4.",
        "Validate, Write & Launch",
        "Schema-check generated TOML with nexus-core, write configs, and start nexusd.",
    ));
    overview_lines.push(Line::raw(""));
    overview_lines.push(Line::styled("WHAT TO HAVE READY", Style::default().fg(C_DIM)));
    overview_lines.push(Line::raw(""));
    overview_lines.push(Line::from(vec![
        Span::styled("·  ", Style::default().fg(C_ACCENT)),
        Span::styled(
            "A hostname for this node (and seed leader URL if joining an existing cluster).",
            Style::default().fg(C_MUTED),
        ),
    ]));
    overview_lines.push(Line::from(vec![
        Span::styled("·  ", Style::default().fg(C_ACCENT)),
        Span::styled(
            "Your local storage backend preference and pool name.",
            Style::default().fg(C_MUTED),
        ),
    ]));
    overview_lines.push(Line::from(vec![
        Span::styled("·  ", Style::default().fg(C_ACCENT)),
        Span::styled(
            "(Optional) S3 endpoint URL & bucket — safe to skip and configure later.",
            Style::default().fg(C_MUTED),
        ),
    ]));

    let host_lines = vec![
        Line::styled("DETECTED HARDWARE", Style::default().fg(C_DIM)),
        Line::raw(""),
        kv_dot_row(true, "Primary IP", app.hw.primary_ip.clone()),
        Line::raw(""),
        kv_dot_row(true, "CPU Cores", format!("{} logical threads", app.hw.cpu_cores)),
        Line::raw(""),
        kv_dot_row(true, "Memory", format!("{} GiB RAM", app.hw.total_ram_gib)),
        Line::raw(""),
        kv_dot_row(
            app.hw.kvm_available,
            "KVM",
            if app.hw.kvm_available {
                "Ready (Cloud Hypervisor & QEMU)".into()
            } else {
                "Unavailable (LXC & OCI only)".into()
            },
        ),
        Line::raw(""),
        kv_dot_row(
            app.hw.gpu_detected,
            "Local GPU",
            if app.hw.gpu_detected {
                "Detected (/dev/dri or NVIDIA)".into()
            } else {
                "None (cloud GPU spillover ready)".into()
            },
        ),
        Line::raw(""),
        kv_dot_row(
            !app.hw.disks.is_empty(),
            "Block Disks",
            if app.hw.disks.is_empty() {
                "None detected".into()
            } else {
                app.hw.disks.join(", ")
            },
        ),
        Line::raw(""),
        Line::styled("TARGET PATHS", Style::default().fg(C_DIM)),
        Line::raw(""),
        kv_row("Config Dir", app.etc_dir.display().to_string()),
        kv_row("State Dir", app.state_dir.display().to_string()),
    ];

    if rows[1].width >= 82 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .spacing(2)
            .split(rows[1]);
        frame.render_widget(
            Paragraph::new(overview_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Setup Overview & Checklist")),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(host_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Host Preflight (Read-Only)")),
            cols[1],
        );
    } else {
        let mut combined = overview_lines;
        combined.push(Line::raw(""));
        combined.extend(host_lines);
        frame.render_widget(
            Paragraph::new(combined)
                .wrap(Wrap { trim: false })
                .block(card_block("Setup Overview & Host Preflight")),
            rows[1],
        );
    }

    let cta = Paragraph::new(vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  Nothing to edit on this screen.  Press ", Style::default().fg(C_MUTED)),
            Span::styled(
                "Enter",
                Style::default().fg(C_ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" when ready to begin →", Style::default().fg(C_MUTED)),
        ]),
    ]);
    frame.render_widget(cta, rows[2]);
}

fn render_form_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(10)])
        .split(area);

    let input_w = (area.width as usize).saturating_sub(14).clamp(28, 62);
    let mut form_lines: Vec<Line<'static>> = Vec::new();

    match app.step {
        Step::Cluster => {
            render_step_title(
                frame,
                rows[0],
                "Node Identity & Cluster",
                "Assign this node's hostname and choose whether to bootstrap a new Raft cluster or join an existing one.",
            );
            push_text_field(
                &mut form_lines,
                app.field_idx == 0,
                "Hostname or Domain",
                "Sets your HTTPS URL via Caddy + mDNS (e.g. 'nexus' -> https://nexus.local, or enter a full FQDN for Let's Encrypt).",
                &app.ans.hostname,
                input_w,
            );
            push_selector_field(
                &mut form_lines,
                app.field_idx == 1,
                "Cluster Mode",
                "Use ← / → or Space to choose whether this is Node 1 or a joining peer.",
                &[
                    (
                        "Bootstrap New HA Cluster",
                        app.ans.cluster_mode == ClusterMode::BootstrapNew,
                    ),
                    (
                        "Join Existing Cluster",
                        app.ans.cluster_mode == ClusterMode::JoinExisting,
                    ),
                ],
            );
            if app.ans.cluster_mode == ClusterMode::JoinExisting {
                push_text_field(
                    &mut form_lines,
                    app.field_idx == 2,
                    "Seed Leader URL",
                    "mTLS gRPC endpoint of an existing Nexus Raft leader (port 50051).",
                    &app.ans.seed_url,
                    input_w,
                );
            }
        }
        Step::Storage => {
            render_step_title(
                frame,
                rows[0],
                "Local Storage & Hot Cache",
                "Select the local volume backend for VMs/containers and set the NVMe cache limit for tiered cloud objects.",
            );
            push_selector_field(
                &mut form_lines,
                app.field_idx == 0,
                "Storage Backend",
                "Use ← / → or Space to choose your local storage driver.",
                &[
                    ("ZFS Pool", app.ans.storage_backend == StorageBackend::Zfs),
                    ("LVM-thin", app.ans.storage_backend == StorageBackend::LvmThin),
                    (
                        "Directory / NVMe",
                        app.ans.storage_backend == StorageBackend::Directory,
                    ),
                ],
            );
            push_text_field(
                &mut form_lines,
                app.field_idx == 1,
                "Local Pool Name",
                "Name of the primary local storage pool or volume group.",
                &app.ans.local_pool,
                input_w,
            );
            push_text_field(
                &mut form_lines,
                app.field_idx == 2,
                "Hot NVMe Cache Limit",
                "Maximum local cache capacity before LRU eviction tiers cold data to cloud (e.g. 250GiB, 1TiB).",
                &app.ans.cache_size,
                input_w,
            );
        }
        Step::CloudOffload => {
            render_step_title(
                frame,
                rows[0],
                "Cloud S3 Offload",
                "Optional. Connect an S3-compatible provider (Cloudflare R2, Backblaze B2, AWS S3) for transparent tiering.",
            );
            push_selector_field(
                &mut form_lines,
                app.field_idx == 0,
                "S3 Offload Route",
                "You can skip this now and add providers anytime via /etc/nexus/providers.toml.",
                &[
                    ("Skip for now", !app.ans.enable_s3_offload),
                    ("Configure S3 Provider", app.ans.enable_s3_offload),
                ],
            );
            if app.ans.enable_s3_offload {
                push_text_field(
                    &mut form_lines,
                    app.field_idx == 1,
                    "S3 Endpoint URL",
                    "HTTPS endpoint of your S3-compatible object store.",
                    &app.ans.s3_endpoint,
                    input_w,
                );
                push_text_field(
                    &mut form_lines,
                    app.field_idx == 2,
                    "Bucket Name",
                    "Target bucket for client-side encrypted cold chunks ($10/mo default guardrail).",
                    &app.ans.s3_bucket,
                    input_w,
                );
            }
        }
        _ => {}
    }

    let form_card = Paragraph::new(form_lines)
        .wrap(Wrap { trim: false })
        .block(card_block("Configuration"));
    frame.render_widget(form_card, rows[1]);
}

fn render_review_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(10),
            Constraint::Length(4),
        ])
        .split(area);

    render_step_title(
        frame,
        rows[0],
        "Review & Apply",
        "Verify your settings. Generated TOML manifests are validated with nexus-core before touching disk.",
    );

    let domain = nexus_auth::normalize_appliance_domain(&app.ans.hostname);
    let left_lines = vec![
        kv_row("Hostname", app.ans.hostname.clone()),
        Line::raw(""),
        kv_row("HTTPS Web UI", format!("https://{domain}")),
        Line::raw(""),
        kv_row(
            "Cluster Mode",
            match app.ans.cluster_mode {
                ClusterMode::BootstrapNew => "Bootstrap New HA Cluster".into(),
                ClusterMode::JoinExisting => format!("Join {}", app.ans.seed_url),
            },
        ),
        Line::raw(""),
        kv_row("Storage", app.ans.storage_backend.label().into()),
        Line::raw(""),
        kv_row("Local Pool", format!("{} ({} cache)", app.ans.local_pool, app.ans.cache_size)),
    ];

    let mut right_lines = vec![
        kv_row(
            "Cloud S3",
            if app.ans.enable_s3_offload {
                "Enabled ($10/mo guardrail)".into()
            } else {
                "Skipped (local-only)".into()
            },
        ),
        Line::raw(""),
    ];
    if app.ans.enable_s3_offload {
        right_lines.push(kv_row("Endpoint", app.ans.s3_endpoint.clone()));
        right_lines.push(Line::raw(""));
        right_lines.push(kv_row("Bucket", app.ans.s3_bucket.clone()));
        right_lines.push(Line::raw(""));
    }
    right_lines.push(Line::styled("Files to write:", Style::default().fg(C_MUTED)));
    right_lines.push(Line::styled(
        format!("  · {}/nexusd.env", app.etc_dir.display()),
        Style::default().fg(C_DIM),
    ));
    if app.ans.enable_s3_offload {
        right_lines.push(Line::styled(
            format!("  · {}/providers.toml", app.etc_dir.display()),
            Style::default().fg(C_DIM),
        ));
        right_lines.push(Line::styled(
            format!("  · {}/offloads.toml", app.etc_dir.display()),
            Style::default().fg(C_DIM),
        ));
    }
    right_lines.push(Line::styled(
        format!("  · {}/.setup-complete", app.state_dir.display()),
        Style::default().fg(C_DIM),
    ));

    if rows[1].width >= 76 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .spacing(2)
            .split(rows[1]);
        frame.render_widget(
            Paragraph::new(left_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Node & Storage")),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(right_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Offload & Output")),
            cols[1],
        );
    } else {
        let mut combined = left_lines;
        combined.push(Line::raw(""));
        combined.extend(right_lines);
        frame.render_widget(
            Paragraph::new(combined)
                .wrap(Wrap { trim: false })
                .block(card_block("Summary")),
            rows[1],
        );
    }

    let mut bottom_lines = vec![Line::raw("")];
    if let Some(err) = &app.error_msg {
        bottom_lines.push(Line::styled(
            format!("  Validation error: {err}"),
            Style::default().fg(C_ROSE),
        ));
    } else {
        bottom_lines.push(Line::from(vec![
            Span::styled("  Press ", Style::default().fg(C_MUTED)),
            Span::styled("Enter", Style::default().fg(C_SAGE).add_modifier(Modifier::BOLD)),
            Span::styled(
                " to validate and write configuration manifests →",
                Style::default().fg(C_MUTED),
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(bottom_lines), rows[2]);
}

fn render_done_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(area);

    render_step_title(
        frame,
        rows[0],
        "Setup Complete",
        "All manifests passed schema validation and were written cleanly. Ready to start nexusd.",
    );

    let domain = nexus_auth::normalize_appliance_domain(&app.ans.hostname);
    let endpoints = vec![
        kv_dot_row(true, "Web UI (HTTPS)", format!("https://{domain}")),
        Line::raw(""),
        kv_dot_row(true, "Auth / 2FA", format!("https://{domain}/authelia")),
        Line::raw(""),
        kv_dot_row(
            true,
            "gRPC Control",
            format!("https://{}:50051 (mTLS)", app.hw.primary_ip),
        ),
        Line::raw(""),
        kv_dot_row(true, "S3 Gateway", format!("http://{}:9000", app.hw.primary_ip)),
        Line::raw(""),
        Line::styled("Quick commands:", Style::default().fg(C_MUTED)),
        Line::styled("  nexusctl status", Style::default().fg(C_ACCENT)),
        Line::styled("  nexusctl workload list", Style::default().fg(C_ACCENT)),
    ];

    let mut files = vec![Line::styled("Written files:", Style::default().fg(C_MUTED)), Line::raw("")];
    for f in &app.written_files {
        files.push(Line::from(vec![
            Span::styled("✓  ", Style::default().fg(C_SAGE)),
            Span::styled(f.clone(), Style::default().fg(C_TEXT)),
        ]));
    }

    if rows[1].width >= 76 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .spacing(2)
            .split(rows[1]);
        frame.render_widget(
            Paragraph::new(endpoints)
                .wrap(Wrap { trim: false })
                .block(card_block("Appliance Endpoints")),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(files)
                .wrap(Wrap { trim: false })
                .block(card_block("Written Manifests")),
            cols[1],
        );
    } else {
        let mut combined = endpoints;
        combined.push(Line::raw(""));
        combined.extend(files);
        frame.render_widget(
            Paragraph::new(combined)
                .wrap(Wrap { trim: false })
                .block(card_block("Complete")),
            rows[1],
        );
    }

    let cta = Paragraph::new(vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  Press ", Style::default().fg(C_MUTED)),
            Span::styled("Enter", Style::default().fg(C_ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" or ", Style::default().fg(C_MUTED)),
            Span::styled("q", Style::default().fg(C_ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" to exit and launch nexusd.", Style::default().fg(C_MUTED)),
        ]),
    ]);
    frame.render_widget(cta, rows[2]);
}

fn build_footer_line(pairs: &[(&'static str, &'static str)]) -> Line<'static> {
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

fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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

fn render_ui(frame: &mut Frame<'_>, app: &WizardApp) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(14),
            Constraint::Length(2),
        ])
        .split(frame.area());

    render_header(frame, root[0], app);
    render_footer(frame, root[2], app);

    let main_area = if root[1].width >= 96 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(30), Constraint::Min(60)])
            .split(root[1]);
        render_sidebar(frame, cols[0], app);
        Block::default()
            .padding(Padding::new(4, 4, 2, 1))
            .inner(cols[1])
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Min(10)])
            .split(root[1]);
        render_compact_stepper(frame, rows[0], app);
        Block::default()
            .padding(Padding::new(2, 2, 1, 1))
            .inner(rows[1])
    };

    match app.step {
        Step::Preflight => render_preflight_pane(frame, main_area, app),
        Step::Cluster | Step::Storage | Step::CloudOffload => {
            render_form_pane(frame, main_area, app)
        }
        Step::Review => render_review_pane(frame, main_area, app),
        Step::Done => render_done_pane(frame, main_area, app),
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let hw = HardwareSummary::probe();

    if args.non_interactive {
        let written = write_setup_output(&args.etc_dir, &args.state_dir, &SetupAnswers::default())?;
        for f in written {
            println!("Wrote {f}");
        }
        return Ok(());
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = WizardApp::new(hw, args.etc_dir.clone(), args.state_dir.clone());

    let res = loop {
        terminal.draw(|f| render_ui(f, &app))?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            break Ok(());
        }

        match key.code {
            KeyCode::Char('q') if app.step == Step::Done || app.step == Step::Preflight => {
                break Ok(());
            }
            KeyCode::Esc => {
                app.step = app.step.prev();
                app.field_idx = 0;
                app.error_msg = None;
            }
            KeyCode::Up | KeyCode::BackTab => {
                let count = app.field_count();
                if count > 0 {
                    app.field_idx = if app.field_idx == 0 {
                        count - 1
                    } else {
                        app.field_idx - 1
                    };
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                let count = app.field_count();
                if count > 0 {
                    app.field_idx = (app.field_idx + 1) % count;
                }
            }
            KeyCode::Char(' ') | KeyCode::Right
                if app.active_field_kind() == ActiveFieldKind::Toggle =>
            {
                app.cycle_toggle(true);
            }
            KeyCode::Left if app.active_field_kind() == ActiveFieldKind::Toggle => {
                app.cycle_toggle(false);
            }
            KeyCode::Backspace => {
                if let Some(s) = app.active_text_mut() {
                    s.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(s) = app.active_text_mut() {
                    s.push(c);
                }
            }
            KeyCode::Enter => match app.step {
                Step::Review => match write_setup_output(&args.etc_dir, &args.state_dir, &app.ans) {
                    Ok(files) => {
                        app.written_files = files;
                        app.error_msg = None;
                        app.step = Step::Done;
                    }
                    Err(e) => app.error_msg = Some(e.to_string()),
                },
                Step::Done => break Ok(()),
                _ => {
                    app.step = app.step.next();
                    app.field_idx = 0;
                }
            },
            _ => {}
        }
    };

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_interactive_setup_writes_valid_nexus_configs_and_sentinel() {
        let root = std::env::temp_dir().join("nexus_setup_wizard_test");
        let _ = std::fs::remove_dir_all(&root);
        let etc_dir = root.join("etc");
        let state_dir = root.join("state");

        let ans = SetupAnswers {
            enable_s3_offload: true,
            s3_endpoint: "https://r2.example.com".into(),
            s3_bucket: "homelab-media".into(),
            ..Default::default()
        };

        let written = write_setup_output(&etc_dir, &state_dir, &ans).unwrap();
        assert_eq!(written.len(), 8);
        assert!(etc_dir.join("nexusd.env").exists());
        assert!(etc_dir.join("oidc.env").exists());
        assert!(etc_dir.join("caddy/Caddyfile").exists());
        assert!(etc_dir.join("authelia/configuration.yml").exists());
        assert!(etc_dir.join("authelia/users_database.yml").exists());
        assert!(etc_dir.join("providers.toml").exists());
        assert!(etc_dir.join("offloads.toml").exists());
        assert!(state_dir.join(".setup-complete").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
