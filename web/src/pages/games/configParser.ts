/**
 * Zero-dependency parser & round-trip updater for common dedicated game server config files:
 * - Palworld `OptionSettings=(Key=Val,Key2="Str",...)`
 * - INI / CFG / Unreal Engine / Properties / `.env` (line-preserving)
 * - XML leaf tags (e.g. Space Engineers `SpaceEngineers-Dedicated.cfg`)
 * - JSON (flat & nested primitive fields)
 */

export type ConfigFieldKind = "bool" | "number" | "text";

export interface ParsedConfigField {
  id: string;
  section: string;
  key: string;
  value: string;
  kind: ConfigFieldKind;
  format: "palworld" | "ini" | "xml" | "json";
  lineIndex?: number;
  quoted?: boolean;
  boolStyle?: "title" | "lower";
  jsonPath?: string[];
}

function inferKind(raw: string): { kind: ConfigFieldKind; boolStyle?: "title" | "lower" } {
  const t = raw.trim();
  if (t === "True" || t === "False") return { kind: "bool", boolStyle: "title" };
  if (t === "true" || t === "false") return { kind: "bool", boolStyle: "lower" };
  if (t !== "" && /^-?\d+(\.\d+)?$/.test(t)) return { kind: "number" };
  return { kind: "text" };
}

function splitTopLevelCommas(body: string): string[] {
  const out: string[] = [];
  let cur = "";
  let inQuotes = false;
  let depth = 0;
  for (let i = 0; i < body.length; i++) {
    const ch = body[i];
    if (ch === '"' && body[i - 1] !== "\\") inQuotes = !inQuotes;
    else if (!inQuotes && ch === "(") depth++;
    else if (!inQuotes && ch === ")" && depth > 0) depth--;
    else if (!inQuotes && depth === 0 && ch === ",") {
      out.push(cur);
      cur = "";
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) out.push(cur);
  return out;
}

function parsePalworldOptions(raw: string): ParsedConfigField[] | null {
  const m = raw.match(/OptionSettings=\(([^\r\n]*)\)/);
  if (!m) return null;
  const parts = splitTopLevelCommas(m[1]);
  const fields: ParsedConfigField[] = [];
  for (const part of parts) {
    const eq = part.indexOf("=");
    if (eq <= 0) continue;
    const key = part.slice(0, eq).trim();
    const valRaw = part.slice(eq + 1).trim();
    const quoted = valRaw.startsWith('"') && valRaw.endsWith('"') && valRaw.length >= 2;
    const unquoted = quoted ? valRaw.slice(1, -1) : valRaw;
    const { kind, boolStyle } = quoted ? { kind: "text" as const } : inferKind(unquoted);
    fields.push({
      id: `pal:${key}`,
      section: "PalWorldSettings",
      key,
      value: unquoted,
      kind,
      format: "palworld",
      quoted,
      boolStyle
    });
  }
  return fields.length > 0 ? fields : null;
}

function parseJsonFields(raw: string): ParsedConfigField[] | null {
  try {
    const obj = JSON.parse(raw);
    if (!obj || typeof obj !== "object" || Array.isArray(obj)) return null;
    const out: ParsedConfigField[] = [];
    const walk = (node: Record<string, any>, path: string[]) => {
      for (const [k, v] of Object.entries(node)) {
        const nextPath = [...path, k];
        if (v !== null && typeof v === "object" && !Array.isArray(v)) {
          walk(v, nextPath);
        } else if (typeof v === "boolean" || typeof v === "number" || typeof v === "string") {
          const section = path.length > 0 ? path.join(" / ") : "General";
          out.push({
            id: `json:${nextPath.join(".")}`,
            section,
            key: k,
            value: String(v),
            kind: typeof v === "boolean" ? "bool" : typeof v === "number" ? "number" : "text",
            format: "json",
            boolStyle: "lower",
            jsonPath: nextPath
          });
        }
      }
    };
    walk(obj, []);
    return out.length > 0 ? out : null;
  } catch {
    return null;
  }
}

function parseXmlLeafFields(raw: string): ParsedConfigField[] | null {
  const lines = raw.split(/\r?\n/);
  const out: ParsedConfigField[] = [];
  const stack: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line || line.startsWith("<?") || line.startsWith("<!--")) continue;
    const leaf = line.match(/^<([A-Za-z0-9_.-]+)>([^<>]*)<\/\1>$/);
    if (leaf) {
      const key = leaf[1];
      const val = leaf[2];
      const { kind, boolStyle } = inferKind(val);
      const section = stack[stack.length - 1] || "Configuration";
      out.push({
        id: `xml:${i}:${key}`,
        section,
        key,
        value: val,
        kind,
        format: "xml",
        lineIndex: i,
        boolStyle
      });
      continue;
    }
    const open = line.match(/^<([A-Za-z0-9_.-]+)(?:\s[^>]*)?>$/);
    if (open && !line.endsWith("/>")) {
      stack.push(open[1]);
      continue;
    }
    const close = line.match(/^<\/([A-Za-z0-9_.-]+)>$/);
    if (close && stack.length > 0) {
      stack.pop();
    }
  }
  return out.length > 0 ? out : null;
}

function parseIniFields(raw: string): ParsedConfigField[] {
  const lines = raw.split(/\r?\n/);
  const out: ParsedConfigField[] = [];
  let section = "General";
  for (let i = 0; i < lines.length; i++) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith(";") || trimmed.startsWith("//")) {
      continue;
    }
    if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
      section = trimmed.slice(1, -1).trim() || "General";
      continue;
    }
    const eq = trimmed.indexOf("=");
    if (eq <= 0) continue;
    const key = trimmed.slice(0, eq).trim();
    if (!/^[A-Za-z0-9_.-]+$/.test(key)) continue;
    const valRaw = trimmed.slice(eq + 1).trim();
    const quoted = valRaw.startsWith('"') && valRaw.endsWith('"') && valRaw.length >= 2;
    const unquoted = quoted ? valRaw.slice(1, -1) : valRaw;
    const { kind, boolStyle } = quoted ? { kind: "text" as const } : inferKind(unquoted);
    out.push({
      id: `ini:${i}:${key}`,
      section,
      key,
      value: unquoted,
      kind,
      format: "ini",
      lineIndex: i,
      quoted,
      boolStyle
    });
  }
  return out;
}

export function parseConfigContent(filePath: string, raw: string): ParsedConfigField[] {
  const lower = filePath.toLowerCase();
  if (raw.includes("OptionSettings=(")) {
    const pal = parsePalworldOptions(raw);
    if (pal) return pal;
  }
  if (lower.endsWith(".json") || raw.trimStart().startsWith("{")) {
    const js = parseJsonFields(raw);
    if (js) return js;
  }
  if (lower.endsWith(".xml") || lower.endsWith(".cfg") && raw.trimStart().startsWith("<")) {
    const xml = parseXmlLeafFields(raw);
    if (xml) return xml;
  }
  return parseIniFields(raw);
}

function formatBool(val: string, style?: "title" | "lower"): string {
  const truthy = val.toLowerCase() === "true";
  if (style === "title") return truthy ? "True" : "False";
  return truthy ? "true" : "false";
}

export function applyConfigFieldEdit(
  raw: string,
  field: ParsedConfigField,
  nextValue: string
): string {
  const valStr = field.kind === "bool" ? formatBool(nextValue, field.boolStyle) : nextValue;

  if (field.format === "palworld") {
    return raw.replace(/OptionSettings=\(([^\r\n]*)\)/, (_all, body: string) => {
      const parts = splitTopLevelCommas(body).map((part) => {
        const eq = part.indexOf("=");
        if (eq <= 0) return part;
        const k = part.slice(0, eq).trim();
        if (k !== field.key) return part;
        const encoded = field.quoted ? `"${valStr.replace(/"/g, "")}"` : valStr;
        return `${k}=${encoded}`;
      });
      return `OptionSettings=(${parts.join(",")})`;
    });
  }

  if (field.format === "json" && field.jsonPath) {
    try {
      const obj = JSON.parse(raw);
      let cursor = obj;
      for (let i = 0; i < field.jsonPath.length - 1; i++) {
        cursor = cursor[field.jsonPath[i]];
      }
      const leafKey = field.jsonPath[field.jsonPath.length - 1];
      if (field.kind === "bool") cursor[leafKey] = valStr === "true";
      else if (field.kind === "number" && valStr.trim() !== "" && !Number.isNaN(Number(valStr))) {
        cursor[leafKey] = Number(valStr);
      } else {
        cursor[leafKey] = valStr;
      }
      return JSON.stringify(obj, null, 2) + "\n";
    } catch {
      return raw;
    }
  }

  if (field.format === "xml" && typeof field.lineIndex === "number") {
    const lines = raw.split(/\r?\n/);
    const orig = lines[field.lineIndex] ?? "";
    const indent = orig.match(/^\s*/)?.[0] ?? "";
    const safe = valStr.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    lines[field.lineIndex] = `${indent}<${field.key}>${safe}</${field.key}>`;
    return lines.join("\n");
  }

  if (field.format === "ini" && typeof field.lineIndex === "number") {
    const lines = raw.split(/\r?\n/);
    const encoded = field.quoted ? `"${valStr}"` : valStr;
    lines[field.lineIndex] = `${field.key}=${encoded}`;
    return lines.join("\n");
  }

  return raw;
}
