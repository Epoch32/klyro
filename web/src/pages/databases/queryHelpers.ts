export interface QuerySnippet {
  label: string;
  sql: string;
}

export interface ParsedTable {
  columns: string[];
  rows: string[][];
}

export interface HistoryEntry {
  id: string;
  sql: string;
  ok: boolean;
  duration_ms: number;
  at: number;
}

export function snippetsForEngine(engine?: string): QuerySnippet[] {
  if (engine === "valkey") {
    return [
      { label: "Ping", sql: "PING" },
      { label: "Server Info", sql: "INFO server" },
      { label: "Memory", sql: "INFO memory" },
      { label: "DB Size", sql: "DBSIZE" },
      { label: "Clients", sql: "CLIENT LIST" }
    ];
  }
  if (engine === "mariadb") {
    return [
      { label: "Version", sql: "SELECT VERSION();" },
      { label: "Databases", sql: "SHOW DATABASES;" },
      { label: "Tables", sql: "SHOW TABLES;" },
      { label: "Processes", sql: "SHOW FULL PROCESSLIST;" },
      {
        label: "Table Sizes",
        sql: "SELECT table_name, round((data_length + index_length) / 1024 / 1024, 2) AS size_mb FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY size_mb DESC;"
      }
    ];
  }
  return [
    { label: "Version", sql: "SELECT version(), current_database();" },
    { label: "Databases", sql: "SELECT datname, pg_size_pretty(pg_database_size(datname)) AS size FROM pg_database ORDER BY datname;" },
    { label: "Tables", sql: "SELECT schemaname, tablename, pg_size_pretty(pg_total_relation_size(schemaname || '.' || tablename)) AS size FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY tablename;" },
    { label: "Connections", sql: "SELECT count(*), state FROM pg_stat_activity GROUP BY state;" },
    { label: "Active Queries", sql: "SELECT pid, usename, state, query FROM pg_stat_activity WHERE state != 'idle' ORDER BY query_start;" }
  ];
}

export function parseQueryTable(output: string, engine?: string): ParsedTable | null {
  const rawLines = output
    .split(/\r?\n/)
    .map((l) => l.trimEnd())
    .filter((l) => l.trim().length > 0);
  if (rawLines.length < 2) return null;

  // PostgreSQL psql aligned format: header | rule (---+---) | rows | (N rows)
  const ruleIdx = rawLines.findIndex((l) => /^[\s\-+]+$/.test(l) && l.includes("-") && l.includes("+"));
  if (ruleIdx === 1) {
    const columns = rawLines[0].split("|").map((c) => c.trim());
    if (columns.length >= 1) {
      const rows: string[][] = [];
      for (const line of rawLines.slice(2)) {
        if (/^\(\d+\s+rows?\)$/.test(line.trim())) break;
        if (line.includes("|") || columns.length === 1) {
          rows.push(line.split("|").map((c) => c.trim()));
        }
      }
      if (rows.length > 0 || rawLines.some((l) => /^\(0\s+rows?\)$/.test(l.trim()))) {
        return { columns, rows };
      }
    }
  }

  // MariaDB ASCII box table: +---+---+ \n | col | col | \n +---+---+ \n | val | val |
  if (rawLines[0].startsWith("+") && rawLines[0].endsWith("+") && rawLines.length >= 3) {
    const contentLines = rawLines.filter((l) => l.startsWith("|") && l.endsWith("|"));
    if (contentLines.length >= 1) {
      const splitBox = (l: string) =>
        l
          .slice(1, -1)
          .split("|")
          .map((c) => c.trim());
      return {
        columns: splitBox(contentLines[0]),
        rows: contentLines.slice(1).map(splitBox)
      };
    }
  }

  // Valkey INFO key:value format
  if (engine === "valkey" && rawLines.some((l) => l.includes(":") && !l.startsWith("#"))) {
    const rows = rawLines
      .filter((l) => l.includes(":") && !l.startsWith("#"))
      .map((l) => {
        const idx = l.indexOf(":");
        return [l.slice(0, idx).trim(), l.slice(idx + 1).trim()];
      });
    if (rows.length > 0) {
      return { columns: ["Key", "Value"], rows };
    }
  }

  return null;
}

export function tableToCsv(table: ParsedTable): string {
  const esc = (v: string) => `"${v.replace(/"/g, '""')}"`;
  const lines = [table.columns.map(esc).join(",")];
  for (const r of table.rows) {
    lines.push(r.map(esc).join(","));
  }
  return lines.join("\n");
}
