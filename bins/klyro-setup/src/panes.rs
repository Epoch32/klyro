use crate::config::{ClusterMode, StorageBackend};
use crate::widgets::{
    C_ACCENT, C_DIM, C_MUTED, C_ROSE, C_SAGE, C_TEXT, card_block, kv_dot_row, kv_row,
    push_selector_field, push_text_field, render_compact_stepper, render_footer, render_header,
    render_sidebar, render_step_title,
};
use crate::{Step, WizardApp};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph, Wrap};

pub(crate) fn render_preflight_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(12),
            Constraint::Length(3),
        ])
        .split(area);

    render_step_title(frame, rows[0], "Host Preflight");

    let host_lines = vec![
        kv_dot_row(true, "Primary IP", app.hw.primary_ip.clone()),
        Line::raw(""),
        kv_dot_row(true, "CPU Cores", format!("{} threads", app.hw.cpu_cores)),
        Line::raw(""),
        kv_dot_row(true, "Memory", format!("{} GiB RAM", app.hw.total_ram_gib)),
        Line::raw(""),
        kv_dot_row(
            app.hw.kvm_available,
            "KVM",
            if app.hw.kvm_available {
                "Ready".into()
            } else {
                "Unavailable (containers only)".into()
            },
        ),
        Line::raw(""),
        kv_dot_row(
            app.hw.gpu_detected,
            "GPU",
            if app.hw.gpu_detected {
                "Detected".into()
            } else {
                "None".into()
            },
        ),
        Line::raw(""),
        kv_dot_row(
            !app.hw.disks.is_empty(),
            "Disks",
            if app.hw.disks.is_empty() {
                "None detected".into()
            } else {
                app.hw.disks.join(", ")
            },
        ),
    ];

    let path_lines = vec![
        kv_row("Config Dir", app.etc_dir.display().to_string()),
        Line::raw(""),
        kv_row("State Dir", app.state_dir.display().to_string()),
    ];

    if rows[1].width >= 82 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .spacing(2)
            .split(rows[1]);
        frame.render_widget(
            Paragraph::new(host_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Hardware")),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(path_lines)
                .wrap(Wrap { trim: false })
                .block(card_block("Target Paths")),
            cols[1],
        );
    } else {
        let mut combined = host_lines;
        combined.push(Line::raw(""));
        combined.extend(path_lines);
        frame.render_widget(
            Paragraph::new(combined)
                .wrap(Wrap { trim: false })
                .block(card_block("Hardware & Paths")),
            rows[1],
        );
    }

    let cta = Paragraph::new(vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  Press ", Style::default().fg(C_MUTED)),
            Span::styled(
                "Enter",
                Style::default().fg(C_ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" to continue →", Style::default().fg(C_MUTED)),
        ]),
    ]);
    frame.render_widget(cta, rows[2]);
}

pub(crate) fn render_form_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(10)])
        .split(area);

    let input_w = (area.width as usize).saturating_sub(14).clamp(28, 62);
    let mut form_lines: Vec<Line<'static>> = Vec::new();

    match app.step {
        Step::Cluster => {
            render_step_title(frame, rows[0], "Node Identity & Cluster");
            push_text_field(
                &mut form_lines,
                app.field_idx == 0,
                "Hostname or Domain",
                Some("e.g. klyro (.local) or FQDN for Let's Encrypt"),
                &app.ans.hostname,
                input_w,
            );
            push_selector_field(
                &mut form_lines,
                app.field_idx == 1,
                "Cluster Mode",
                None,
                &[
                    (
                        "Bootstrap New Cluster",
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
                    Some("Leader gRPC endpoint (:50051)"),
                    &app.ans.seed_url,
                    input_w,
                );
            }
        }
        Step::Storage => {
            render_step_title(frame, rows[0], "Local Storage & Cache");
            push_selector_field(
                &mut form_lines,
                app.field_idx == 0,
                "Storage Backend",
                None,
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
                None,
                &app.ans.local_pool,
                input_w,
            );
            push_text_field(
                &mut form_lines,
                app.field_idx == 2,
                "Hot NVMe Cache Limit",
                Some("e.g. 250GiB, 1TiB"),
                &app.ans.cache_size,
                input_w,
            );
        }
        Step::CloudOffload => {
            render_step_title(frame, rows[0], "Cloud S3 Offload (Optional)");
            push_selector_field(
                &mut form_lines,
                app.field_idx == 0,
                "S3 Offload Route",
                None,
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
                    None,
                    &app.ans.s3_endpoint,
                    input_w,
                );
                push_text_field(
                    &mut form_lines,
                    app.field_idx == 2,
                    "Bucket Name",
                    Some("$10/mo default guardrail"),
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
            Constraint::Length(2),
            Constraint::Min(10),
            Constraint::Length(4),
        ])
        .split(area);

    render_step_title(frame, rows[0], "Review & Apply");

    let domain = klyro_auth::normalize_appliance_domain(&app.ans.hostname);
    let left_lines = vec![
        kv_row("Hostname", app.ans.hostname.clone()),
        Line::raw(""),
        kv_row("HTTPS Web UI", format!("https://{domain}")),
        Line::raw(""),
        kv_row(
            "Cluster Mode",
            match app.ans.cluster_mode {
                ClusterMode::BootstrapNew => "Bootstrap New Cluster".into(),
                ClusterMode::JoinExisting => format!("Join {}", app.ans.seed_url),
            },
        ),
        Line::raw(""),
        kv_row("Storage", app.ans.storage_backend.label().into()),
        Line::raw(""),
        kv_row(
            "Local Pool",
            format!("{} ({} cache)", app.ans.local_pool, app.ans.cache_size),
        ),
    ];

    let mut right_lines = vec![
        kv_row(
            "Cloud S3",
            if app.ans.enable_s3_offload {
                "Enabled ($10/mo cap)".into()
            } else {
                "Skipped".into()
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
            format!("  Error: {err}"),
            Style::default().fg(C_ROSE),
        ));
    } else {
        bottom_lines.push(Line::from(vec![
            Span::styled("  Press ", Style::default().fg(C_MUTED)),
            Span::styled("Enter", Style::default().fg(C_SAGE).add_modifier(Modifier::BOLD)),
            Span::styled(" to apply →", Style::default().fg(C_MUTED)),
        ]));
    }
    frame.render_widget(Paragraph::new(bottom_lines), rows[2]);
}

pub(crate) fn render_done_pane(frame: &mut Frame<'_>, area: Rect, app: &WizardApp) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(area);

    render_step_title(frame, rows[0], "Setup Complete");

    let domain = klyro_auth::normalize_appliance_domain(&app.ans.hostname);
    let ip = &app.hw.primary_ip;
    let next_steps = vec![
        kv_dot_row(true, "Local UI", "http://127.0.0.1:8080 (loopback)".into()),
        Line::raw(""),
        Line::styled("Remote host? Forward via SSH tunnel:", Style::default().fg(C_MUTED)),
        Line::styled(
            format!("  ssh -L 8080:127.0.0.1:8080 root@{ip}"),
            Style::default().fg(C_ACCENT),
        ),
        Line::styled("  then open http://localhost:8080", Style::default().fg(C_DIM)),
        Line::raw(""),
        Line::styled(
            format!("Enable HTTPS (https://{domain}):"),
            Style::default().fg(C_MUTED),
        ),
        Line::styled(
            "  1. Settings -> Appliance Stack -> Install All (or Caddy + Authelia)",
            Style::default().fg(C_TEXT),
        ),
        Line::styled(
            format!("  2. Click Configure & Start HTTPS + SSO ({domain})"),
            Style::default().fg(C_TEXT),
        ),
        Line::styled(
            "  3. Ensure TCP 80/443 reach this host (pause CF proxy for 1st cert)",
            Style::default().fg(C_DIM),
        ),
    ];

    let mut files = vec![
        kv_dot_row(false, "HTTPS UI", format!("https://{domain} (after step 2)")),
        kv_dot_row(true, "gRPC", format!("https://{ip}:50051")),
        kv_dot_row(true, "S3 Gateway", format!("http://{ip}:9000")),
        Line::raw(""),
    ];
    for f in &app.written_files {
        files.push(Line::from(vec![
            Span::styled("✓  ", Style::default().fg(C_SAGE)),
            Span::styled(f.clone(), Style::default().fg(C_TEXT)),
        ]));
    }

    if rows[1].width >= 76 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .spacing(2)
            .split(rows[1]);
        frame.render_widget(
            Paragraph::new(next_steps)
                .wrap(Wrap { trim: false })
                .block(card_block("Next Steps")),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(files)
                .wrap(Wrap { trim: false })
                .block(card_block("Endpoints & Written Files")),
            cols[1],
        );
    } else {
        let mut combined = next_steps;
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
            Span::styled(" to exit.", Style::default().fg(C_MUTED)),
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
            .constraints([Constraint::Length(26), Constraint::Min(60)])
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
