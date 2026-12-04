use crate::error::NexusError;

/// Known host/router telemetry metrics addressable inside `spillover_when` expressions.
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

impl MetricKey {
    pub fn parse(ident: &str) -> Option<Self> {
        match ident {
            "local.cpu.util" => Some(Self::LocalCpuUtil),
            "local.ram.util" => Some(Self::LocalRamUtil),
            "local.gpu.util" => Some(Self::LocalGpuUtil),
            "local.gpu.vram" => Some(Self::LocalGpuVram),
            "local.gpu.sessions" => Some(Self::LocalGpuSessions),
            "local.disk.util" => Some(Self::LocalDiskUtil),
            "local.wan.tx_mbps" => Some(Self::LocalWanTxMbps),
            "local.wan.rx_mbps" => Some(Self::LocalWanRxMbps),
            "backend.rtt_ms" => Some(Self::BackendRttMs),
            "budget.used_pct" => Some(Self::BudgetUsedPct),
            _ => None,
        }
    }

    pub fn is_percentage(&self) -> bool {
        matches!(
            self,
            Self::LocalCpuUtil
                | Self::LocalRamUtil
                | Self::LocalGpuUtil
                | Self::LocalGpuVram
                | Self::LocalDiskUtil
                | Self::BudgetUsedPct
        )
    }

    pub fn all_names() -> &'static [&'static str] {
        &[
            "local.cpu.util",
            "local.ram.util",
            "local.gpu.util",
            "local.gpu.vram",
            "local.gpu.sessions",
            "local.disk.util",
            "local.wan.tx_mbps",
            "local.wan.rx_mbps",
            "backend.rtt_ms",
            "budget.used_pct",
        ]
    }
}

/// Real-time telemetry snapshot used to evaluate [`Expr`] predicates.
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

/// Parsed boolean AST for a `spillover_when` policy predicate.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Compare {
        metric: MetricKey,
        op: CmpOp,
        value: f64,
    },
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
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'&' if i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                tokens.push(Token::And);
                i += 2;
            }
            b'|' if i + 1 < bytes.len() && bytes[i + 1] == b'|' => {
                tokens.push(Token::Or);
                i += 2;
            }
            b'!' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Op(CmpOp::Neq));
                    i += 2;
                } else {
                    tokens.push(Token::Not);
                    i += 1;
                }
            }
            b'=' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => {
                tokens.push(Token::Op(CmpOp::Eq));
                i += 2;
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Op(CmpOp::Gte));
                    i += 2;
                } else {
                    tokens.push(Token::Op(CmpOp::Gt));
                    i += 1;
                }
            }
            b'<' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Op(CmpOp::Lte));
                    i += 2;
                } else {
                    tokens.push(Token::Op(CmpOp::Lt));
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
                {
                    i += 1;
                }
                tokens.push(Token::Ident(input[start..i].to_string()));
            }
            c if c.is_ascii_digit() => {
                let start = i;
                let mut seen_dot = false;
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit() || (bytes[i] == b'.' && !seen_dot))
                {
                    if bytes[i] == b'.' {
                        seen_dot = true;
                    }
                    i += 1;
                }
                let num_str = &input[start..i];
                let value: f64 = num_str.parse().map_err(|_| {
                    NexusError::PolicyExpr(format!("invalid number '{num_str}' at offset {start}"))
                })?;
                let is_percent = if i < bytes.len() && bytes[i] == b'%' {
                    i += 1;
                    true
                } else {
                    false
                };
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
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_or(&mut self) -> Result<Expr, NexusError> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = Expr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, NexusError> {
        let mut lhs = self.parse_unary()?;
        while matches!(self.peek(), Some(Token::And)) {
            self.next();
            let rhs = self.parse_unary()?;
            lhs = Expr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, NexusError> {
        if matches!(self.peek(), Some(Token::Not)) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, NexusError> {
        match self.next() {
            Some(Token::LParen) => {
                let expr = self.parse_or()?;
                match self.next() {
                    Some(Token::RParen) => Ok(expr),
                    _ => Err(NexusError::PolicyExpr("missing closing ')'".to_string())),
                }
            }
            Some(Token::Ident(name)) => {
                let metric = MetricKey::parse(&name).ok_or_else(|| {
                    NexusError::PolicyExpr(format!(
                        "unknown metric '{name}' (known: {})",
                        MetricKey::all_names().join(", ")
                    ))
                })?;
                let op = match self.next() {
                    Some(Token::Op(op)) => op,
                    other => {
                        return Err(NexusError::PolicyExpr(format!(
                            "expected comparison operator after '{name}', got {other:?}"
                        )));
                    }
                };
                let (value, is_percent) = match self.next() {
                    Some(Token::Number { value, is_percent }) => (value, is_percent),
                    other => {
                        return Err(NexusError::PolicyExpr(format!(
                            "expected numeric threshold after '{name}', got {other:?}"
                        )));
                    }
                };
                if is_percent && !metric.is_percentage() {
                    return Err(NexusError::PolicyExpr(format!(
                        "metric '{name}' is not a percentage and cannot be compared with '%'"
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

/// Parses and type-checks a `spillover_when` policy expression.
pub fn parse_policy_expr(input: &str) -> Result<Expr, NexusError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(NexusError::PolicyExpr("expression cannot be empty".to_string()));
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.parse_or()?;
    if parser.pos < parser.tokens.len() {
        return Err(NexusError::PolicyExpr(format!(
            "unexpected trailing token {:?}",
            parser.tokens[parser.pos]
        )));
    }
    Ok(expr)
}
