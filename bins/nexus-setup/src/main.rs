mod config;
mod panes;
mod probe;
mod widgets;

use anyhow::Result;
use clap::Parser;
use config::{ClusterMode, SetupAnswers, write_setup_output};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use panes::render_ui;
use probe::HardwareSummary;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::path::PathBuf;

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
pub(crate) enum Step {
    Preflight,
    Cluster,
    Storage,
    CloudOffload,
    Review,
    Done,
}

pub(crate) const ALL_STEPS: &[(Step, &str, &str)] = &[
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
pub(crate) enum ActiveFieldKind {
    None,
    Text,
    Toggle,
}

pub(crate) struct WizardApp {
    pub(crate) step: Step,
    pub(crate) hw: HardwareSummary,
    pub(crate) ans: SetupAnswers,
    pub(crate) etc_dir: PathBuf,
    pub(crate) state_dir: PathBuf,
    pub(crate) field_idx: usize,
    pub(crate) written_files: Vec<String>,
    pub(crate) error_msg: Option<String>,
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

    pub(crate) fn active_field_kind(&self) -> ActiveFieldKind {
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
