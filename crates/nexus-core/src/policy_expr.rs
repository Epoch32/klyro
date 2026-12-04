use crate::error::NexusError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKey {
    LocalCpuUtil,
    LocalRamUtil,
    LocalGpuUtil,
    LocalGpuVram,
    LocalGpuSessions,
    LocalDiskUtil,
    LocalWanTxMbps,
    LocalWanRxMbps,
    BackendRttMs,
    BudgetUsedPct,
}

const METRIC_SPECS: &[(&str, MetricKey, bool)] = &[
    ("local.cpu.util", MetricKey::LocalCpuUtil, true),
    ("local.ram.util", MetricKey::LocalRamUtil, true),
    ("local.gpu.util", MetricKey::LocalGpuUtil, true),
    ("local.gpu.vram", MetricKey::LocalGpuVram, true),
    ("local.gpu.sessions", MetricKey::LocalGpuSessions, false),
    ("local.disk.util", MetricKey::LocalDiskUtil, true),
    ("local.wan.tx_mbps", MetricKey::LocalWanTxMbps, false),
    ("local.wan.rx_mbps", MetricKey::LocalWanRxMbps, false),
    ("backend.rtt_ms", MetricKey::BackendRttMs, false),
    ("budget.used_pct", MetricKey::BudgetUsedPct, true),
];

impl MetricKey {
    pub fn parse(ident: &str) -> Option<(Self, bool)> {
        METRIC_SPECS
            .iter()
            .find(|(name, _, _)| *name == ident)
            .map(|(_, key, is_pct)| (*key, *is_pct))
    }
}

#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub local_cpu_util: f64,
    pub local_ram_util: f64,
    pub local_gpu_util: f64,
    pub local_gpu_vram: f64,
    pub local_gpu_sessions: f64,
    pub local_disk_util: f64,
    pub local_wan_tx_mbps: f64,
    pub local_wan_rx_mbps: f64,
    pub backend_rtt_ms: f64,
    pub budget_used_pct: f64,
}

impl TelemetrySnapshot {
    pub fn get(&self, key: MetricKey) -> f64 {
        match key {
            MetricKey::LocalCpuUtil => self.local_cpu_util,
            MetricKey::LocalRamUtil => self.local_ram_util,
            MetricKey::LocalGpuUtil => self.local_gpu_util,
            MetricKey::LocalGpuVram => self.local_gpu_vram,
            MetricKey::LocalGpuSessions => self.local_gpu_sessions,
            MetricKey::LocalDiskUtil => self.local_disk_util,
            MetricKey::LocalWanTxMbps => self.local_wan_tx_mbps,
            MetricKey::LocalWanRxMbps => self.local_wan_rx_mbps,
            MetricKey::BackendRttMs => self.backend_rtt_ms,
            MetricKey::BudgetUsedPct => self.budget_used_pct,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Neq,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Compare { metric: MetricKey, op: CmpOp, value: f64 },
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

impl Expr {
    pub fn eval(&self, snap: &TelemetrySnapshot) -> bool {
        match self {
            Self::Compare { metric, op, value } => {
                let lhs = snap.get(*metric);
                match op {
                    CmpOp::Gt => lhs > *value,
                    CmpOp::Gte => lhs >= *value,
                    CmpOp::Lt => lhs < *value,
                    CmpOp::Lte => lhs <= *value,
                    CmpOp::Eq => (lhs - *value).abs() < f64::EPSILON,
                    CmpOp::Neq => (lhs - *value).abs() >= f64::EPSILON,
                }
            }
            Self::Not(inner) => !inner.eval(snap),
            Self::And(a, b) => a.eval(snap) && b.eval(snap),
            Self::Or(a, b) => a.eval(snap) || b.eval(snap),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Number { value: f64, is_percent: bool },
    Op(CmpOp),
    And,
    Or,
    Not,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Result<Vec<Token>, NexusError> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let next = bytes.get(i + 1).copied();
        match (bytes[i], next) {
            (b, _) if b.is_ascii_whitespace() => i += 1,
            (b'(', _) => {
                tokens.push(Token::LParen);
                i += 1;
            }
            (b')', _) => {
                tokens.push(Token::RParen);
                i += 1;
            }
            (b'&', Some(b'&')) => {
                tokens.push(Token::And);
                i += 2;
            }
            (b'|', Some(b'|')) => {
                tokens.push(Token::Or);
                i += 2;
            }
            (b'=', Some(b'=')) => {
                tokens.push(Token::Op(CmpOp::Eq));
                i += 2;
            }
            (b'!', Some(b'=')) => {
                tokens.push(Token::Op(CmpOp::Neq));
                i += 2;
            }
            (b'!', _) => {
                tokens.push(Token::Not);
                i += 1;
            }
            (b'>', Some(b'=')) => {
                tokens.push(Token::Op(CmpOp::Gte));
                i += 2;
            }
            (b'>', _) => {
                tokens.push(Token::Op(CmpOp::Gt));
                i += 1;
            }
            (b'<', Some(b'=')) => {
                tokens.push(Token::Op(CmpOp::Lte));
                i += 2;
            }
            (b'<', _) => {
                tokens.push(Token::Op(CmpOp::Lt));
                i += 1;
            }
            (c, _) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while bytes
                    .get(i)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
                {
                    i += 1;
                }
                tokens.push(Token::Ident(input[start..i].to_string()));
            }
            (c, _) if c.is_ascii_digit() => {
                let start = i;
                let mut seen_dot = false;
                while let Some(&b) = bytes.get(i) {
                    if b.is_ascii_digit() {
                        i += 1;
                    } else if b == b'.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let value: f64 = input[start..i].parse().map_err(|_| {
                    NexusError::PolicyExpr(format!("invalid number '{}' at offset {start}", &input[start..i]))
                })?;
                let is_percent = bytes.get(i) == Some(&b'%');
                if is_percent {
                    i += 1;
                }
                tokens.push(Token::Number { value, is_percent });
            }
            _ => {
                return Err(NexusError::PolicyExpr(format!(
                    "unexpected character '{}' at offset {i}",
                    input[i..].chars().next().unwrap_or('?')
                )));
            }
        }
    }

    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned()?;
        self.pos += 1;
        Some(tok)
    }

    fn consume_if(&mut self, expected: &Token) -> bool {
        if self.tokens.get(self.pos) == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_or(&mut self) -> Result<Expr, NexusError> {
        let mut lhs = self.parse_and()?;
        while self.consume_if(&Token::Or) {
            lhs = Expr::Or(Box::new(lhs), Box::new(self.parse_and()?));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, NexusError> {
        let mut lhs = self.parse_unary()?;
        while self.consume_if(&Token::And) {
            lhs = Expr::And(Box::new(lhs), Box::new(self.parse_unary()?));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, NexusError> {
        if self.consume_if(&Token::Not) {
            return Ok(Expr::Not(Box::new(self.parse_unary()?)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, NexusError> {
        match self.next() {
            Some(Token::LParen) => {
                let expr = self.parse_or()?;
                if !self.consume_if(&Token::RParen) {
                    return Err(NexusError::PolicyExpr("missing closing ')'".to_string()));
                }
                Ok(expr)
            }
            Some(Token::Ident(name)) => {
                let (metric, is_pct_metric) = MetricKey::parse(&name).ok_or_else(|| {
                    let known: Vec<&str> = METRIC_SPECS.iter().map(|(n, _, _)| *n).collect();
                    NexusError::PolicyExpr(format!("unknown metric '{name}' (known: {})", known.join(", ")))
                })?;
                let Some(Token::Op(op)) = self.next() else {
                    return Err(NexusError::PolicyExpr(format!("expected comparison operator after '{name}'")));
                };
                let Some(Token::Number { value, is_percent }) = self.next() else {
                    return Err(NexusError::PolicyExpr(format!("expected numeric threshold after '{name}'")));
                };
                if is_percent && !is_pct_metric {
                    return Err(NexusError::PolicyExpr(format!(
                        "metric '{name}' is not a percentage and cannot use '%'"
                    )));
                }
                if is_percent && !(0.0..=100.0).contains(&value) {
                    return Err(NexusError::PolicyExpr(format!(
                        "percentage threshold {value}% for '{name}' must be within 0..=100"
                    )));
                }
                Ok(Expr::Compare { metric, op, value })
            }
            other => Err(NexusError::PolicyExpr(format!(
                "expected metric identifier or '(', got {other:?}"
            ))),
        }
    }
}

pub fn parse_policy_expr(input: &str) -> Result<Expr, NexusError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(NexusError::PolicyExpr("expression cannot be empty".to_string()));
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.parse_or()?;
    if let Some(trailing) = parser.tokens.get(parser.pos) {
        return Err(NexusError::PolicyExpr(format!("unexpected trailing token {trailing:?}")));
    }
    Ok(expr)
}
