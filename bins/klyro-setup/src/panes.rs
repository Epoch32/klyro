use crate::config::{ClusterMode, StorageBackend};
use crate::widgets::{
    C_ACCENT, C_DIM, C_MUTED, C_ROSE, C_SAGE, C_TEXT, card_block, kv_dot_row, kv_row,
    numbered_step_row, push_selector_field, push_text_field, render_compact_stepper,
    render_footer, render_header, render_sidebar, render_step_title,
};
use crate::{Step, WizardApp};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph, Wrap};
use ratatui::Frame;

pub(crate) fn render_preflight_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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
        "Welcome to Klyro",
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
        "Schema-check generated TOML with klyro-core, write configs, and start klyrod.",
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

pub(crate) fn render_form_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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
                "Sets your HTTPS URL via Caddy + mDNS (e.g. 'klyro' -> https://klyro.local, or enter a full FQDN for Let's Encrypt).",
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
                    "mTLS gRPC endpoint of an existing Klyro Raft leader (port 50051).",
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
                "You can skip this now and add providers anytime via /etc/klyro/providers.toml.",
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

pub(crate) fn render_review_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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
        "Verify your settings. Generated TOML manifests are validated with klyro-core before touching disk.",
    );

    let domain = klyro_auth::normalize_appliance_domain(&app.ans.hostname);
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
        format!("  · {}/klyrod.env", app.etc_dir.display()),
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

pub(crate) fn render_done_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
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
        "All manifests passed schema validation and were written cleanly. Ready to start klyrod.",
    );

    let domain = klyro_auth::normalize_appliance_domain(&app.ans.hostname);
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
        Line::styled("  klyroctl status", Style::default().fg(C_ACCENT)),
        Line::styled("  klyroctl workload list", Style::default().fg(C_ACCENT)),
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
            Span::styled(" to exit and launch klyrod.", Style::default().fg(C_MUTED)),
        ]),
    ]);
    frame.render_widget(cta, rows[2]);
}


pub(crate) fn render_ui(frame: &mut Frame<'_>, app: &WizardApp) {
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

