import { useMemo } from "react";

interface CodeHighlightViewProps {
  code: string;
  filename: string;
  truncated?: boolean;
}

const KEYWORDS = new Set([
  "fn",
  "let",
  "mut",
  "pub",
  "use",
  "mod",
  "struct",
  "enum",
  "impl",
  "trait",
  "match",
  "if",
  "else",
  "for",
  "while",
  "loop",
  "return",
  "async",
  "await",
  "const",
  "static",
  "type",
  "where",
  "crate",
  "self",
  "Self",
  "true",
  "false",
  "null",
  "undefined",
  "function",
  "class",
  "interface",
  "import",
  "export",
  "from",
  "default",
  "new",
  "try",
  "catch",
  "finally",
  "throw",
  "def",
  "elif",
  "None",
  "True",
  "False",
  "in",
  "as",
  "is",
  "not",
  "and",
  "or",
  "var",
]);

type TokenKind = "plain" | "comment" | "string" | "number" | "keyword";

interface Token {
  kind: TokenKind;
  text: string;
}

const TOKEN_RE =
  /(\/\/[^\n]*|#[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|\b\d+(?:\.\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b)/g;

function tokenizeLine(line: string, hashComment: boolean): Token[] {
  const out: Token[] = [];
  let last = 0;
  TOKEN_RE.lastIndex = 0;
  let m: RegExpExecArray | null;

  while ((m = TOKEN_RE.exec(line)) !== null) {
    if (m.index > last) {
      out.push({ kind: "plain", text: line.slice(last, m.index) });
    }
    const tok = m[0];
    let kind: TokenKind = "plain";
    if (tok.startsWith("//") || tok.startsWith("/*") || (hashComment && tok.startsWith("#"))) {
      kind = "comment";
    } else if (tok.startsWith('"') || tok.startsWith("'") || tok.startsWith("`")) {
      kind = "string";
    } else if (/^\d/.test(tok)) {
      kind = "number";
    } else if (KEYWORDS.has(tok)) {
      kind = "keyword";
    }
    out.push({ kind, text: tok });
    last = m.index + tok.length;
  }

  if (last < line.length) {
    out.push({ kind: "plain", text: line.slice(last) });
  }
  return out;
}

const KIND_CLASS: Record<TokenKind, string> = {
  plain: "text-neutral-200",
  comment: "text-neutral-500 italic",
  string: "text-[#86efac]",
  number: "text-[#fcd34d]",
  keyword: "text-[#93c5fd]",
};

export default function CodeHighlightView({
  code,
  filename,
  truncated = false,
}: CodeHighlightViewProps) {
  const ext = filename.split(".").pop()?.toLowerCase() ?? "";
  const hashComment = ["py", "sh", "yaml", "yml", "toml", "rb", "conf"].includes(ext);

  const lines = useMemo(() => {
    const rawLines = code.split("\n");
    return rawLines.map((line) => tokenizeLine(line, hashComment));
  }, [code, hashComment]);

  return (
    <div className="font-mono text-xs leading-relaxed">
      <div className="table w-full">
        {lines.map((tokens, idx) => (
          <div key={idx} className="table-row hover:bg-[#222224]">
            <span className="table-cell select-none pr-4 text-right text-[11px] text-neutral-600 w-10">
              {idx + 1}
            </span>
            <span className="table-cell whitespace-pre-wrap break-words">
              {tokens.length === 0
                ? "\n"
                : tokens.map((t, i) => (
                    <span key={i} className={KIND_CLASS[t.kind]}>
                      {t.text}
                    </span>
                  ))}
            </span>
          </div>
        ))}
      </div>
      {truncated && (
        <div className="mt-3 pt-2 border-t border-[#2e2e2e] text-[11px] text-neutral-500">
          --- Preview truncated at 512 KB ---
        </div>
      )}
    </div>
  );
}
