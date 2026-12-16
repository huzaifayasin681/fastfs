import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Copy, File, FileDiff, Folder, HardDrive, Lock, Pencil, Trash2, Unlock, X } from "lucide-react";
import type { DiskUsageReport, DuplicateReport, FileEntry } from "./types";
import { formatBytes } from "./utils";

interface BatchRenameModalProps {
  entries: FileEntry[];
  onDone: (count: number) => void;
  onClose: () => void;
}

export function BatchRenameModal({ entries, onDone, onClose }: BatchRenameModalProps) {
  const [findText, setFindText] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [prefix, setPrefix] = useState("");
  const [suffix, setSuffix] = useState("");
  const [useNumbering, setUseNumbering] = useState(false);
  const [startNumber, setStartNumber] = useState(1);
  const [padDigits, setPadDigits] = useState(3);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const preview = useMemo(() => {
    return entries.map((entry, idx) => {
      const dot = !entry.is_dir ? entry.name.lastIndexOf(".") : -1;
      const stem = dot > 0 ? entry.name.slice(0, dot) : entry.name;
      const ext = dot > 0 ? entry.name.slice(dot) : "";

      let nextStem = stem;
      if (findText) {
        nextStem = nextStem.split(findText).join(replaceText);
      }
      if (prefix) {
        nextStem = prefix + nextStem;
      }
      if (suffix) {
        nextStem = nextStem + suffix;
      }
      if (useNumbering) {
        const num = String(startNumber + idx).padStart(padDigits, "0");
        nextStem = `${nextStem}_${num}`;
      }
      const nextName = `${nextStem}${ext}`;
      return {
        path: entry.path,
        oldName: entry.name,
        newName: nextName,
        changed: nextName !== entry.name,
      };
    });
  }, [entries, findText, padDigits, prefix, replaceText, startNumber, suffix, useNumbering]);

  const changedPairs = preview.filter((p) => p.changed);

  const handleApply = async () => {
    if (changedPairs.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const count = await invoke<number>("batch_rename_items", {
        renames: changedPairs.map((p) => [p.path, p.newName]),
      });
      onDone(count);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[620px] max-w-full max-h-[84vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Pencil className="w-4 h-4 text-neutral-400" />
            <h2 className="text-sm font-semibold text-neutral-100">
              Batch Rename ({entries.length} items)
            </h2>
          </div>
          <button onClick={onClose} className="text-neutral-400 hover:text-neutral-100 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-3 text-xs border-b border-[#333336]">
          <div className="grid grid-cols-2 gap-2.5">
            <label className="space-y-1">
              <span className="text-[11px] text-neutral-400">Find</span>
              <input
                type="text"
                value={findText}
                onChange={(e) => setFindText(e.target.value)}
                placeholder="Text to replace..."
                className="w-full h-8 px-2.5 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 outline-none focus:border-[#2563eb]"
              />
            </label>
            <label className="space-y-1">
              <span className="text-[11px] text-neutral-400">Replace with</span>
              <input
                type="text"
                value={replaceText}
                onChange={(e) => setReplaceText(e.target.value)}
                placeholder="Replacement..."
                className="w-full h-8 px-2.5 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 outline-none focus:border-[#2563eb]"
              />
            </label>
            <label className="space-y-1">
              <span className="text-[11px] text-neutral-400">Add Prefix</span>
              <input
                type="text"
                value={prefix}
                onChange={(e) => setPrefix(e.target.value)}
                placeholder="e.g. vacation_"
                className="w-full h-8 px-2.5 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 outline-none focus:border-[#2563eb]"
              />
            </label>
            <label className="space-y-1">
              <span className="text-[11px] text-neutral-400">Add Suffix (before ext)</span>
              <input
                type="text"
                value={suffix}
                onChange={(e) => setSuffix(e.target.value)}
                placeholder="e.g. _final"
                className="w-full h-8 px-2.5 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 outline-none focus:border-[#2563eb]"
              />
            </label>
          </div>

          <div className="flex items-center gap-4 pt-1">
            <label className="flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={useNumbering}
                onChange={(e) => setUseNumbering(e.target.checked)}
                className="accent-[#2563eb]"
              />
              <span>Append sequential numbers</span>
            </label>
            {useNumbering && (
              <div className="flex items-center gap-2">
                <span className="text-neutral-400">Start:</span>
                <input
                  type="number"
                  min={0}
                  value={startNumber}
                  onChange={(e) => setStartNumber(Number(e.target.value) || 0)}
                  className="w-16 h-7 px-2 rounded bg-[#1e1e1e] border border-[#3a3a3d] font-mono outline-none"
                />
                <span className="text-neutral-400">Digits:</span>
                <input
                  type="number"
                  min={1}
                  max={6}
                  value={padDigits}
                  onChange={(e) => setPadDigits(Math.max(1, Math.min(6, Number(e.target.value) || 1)))}
                  className="w-14 h-7 px-2 rounded bg-[#1e1e1e] border border-[#3a3a3d] font-mono outline-none"
                />
              </div>
            )}
          </div>
          {error && <div className="text-red-400 text-xs">{error}</div>}
        </div>

        <div className="flex-1 overflow-y-auto bg-[#181818] divide-y divide-[#262626] text-xs font-mono">
          {preview.map((row) => (
            <div key={row.path} className="px-4 py-1.5 grid grid-cols-[1fr_20px_1fr] items-center gap-2">
              <span className="truncate text-neutral-400" title={row.oldName}>
                {row.oldName}
              </span>
              <span className="text-neutral-600 text-center">→</span>
              <span
                className={`truncate ${row.changed ? "text-neutral-100 font-semibold" : "text-neutral-500"}`}
                title={row.newName}
              >
                {row.newName}
              </span>
            </div>
          ))}
        </div>

        <div className="px-4 py-3 border-t border-[#333336] bg-[#1e1e1e] flex items-center justify-between">
          <span className="text-[11px] text-neutral-500">
            {changedPairs.length} of {entries.length} item(s) will be renamed
          </span>
          <div className="flex items-center gap-2">
            <button
              onClick={onClose}
              className="h-8 px-3 rounded-md text-xs bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d] cursor-pointer"
            >
              Cancel
            </button>
            <button
              onClick={() => void handleApply()}
              disabled={busy || changedPairs.length === 0}
              className="h-8 px-3.5 rounded-md text-xs font-medium bg-[#2563eb] text-white hover:bg-[#1d4ed8] disabled:opacity-40 cursor-pointer"
            >
              {busy ? "Renaming..." : `Rename ${changedPairs.length} Item(s)`}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

interface DiskUsageModalProps {
  rootPath: string;
  onNavigate: (path: string) => void;
  onClose: () => void;
}

export function DiskUsageModal({ rootPath, onNavigate, onClose }: DiskUsageModalProps) {
  const [report, setReport] = useState<DiskUsageReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<"folders" | "files">("folders");

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    void invoke<DiskUsageReport>("analyze_disk_usage", { path: rootPath, topFiles: 20 })
      .then((res) => {
        if (active) setReport(res);
      })
      .catch((err) => {
        if (active) setError(String(err));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [rootPath]);

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[700px] max-w-full max-h-[84vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between">
          <div className="flex items-center gap-2 min-w-0">
            <HardDrive className="w-4 h-4 text-neutral-400 shrink-0" />
            <div className="min-w-0">
              <h2 className="text-sm font-semibold text-neutral-100">Disk Usage Analyzer</h2>
              <p className="text-[11px] font-mono text-neutral-400 truncate">{rootPath}</p>
            </div>
          </div>
          <button onClick={onClose} className="text-neutral-400 hover:text-neutral-100 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        {report && (
          <div className="px-4 py-2 bg-[#1e1e1e] border-b border-[#333336] flex items-center justify-between text-xs">
            <div className="flex items-center gap-3 font-mono text-neutral-300">
              <span>{formatBytes(report.total_bytes)}</span>
              <span className="text-neutral-600">|</span>
              <span>{report.total_files.toLocaleString()} files</span>
              <span className="text-neutral-600">|</span>
              <span className="text-neutral-400">{report.elapsed_ms.toFixed(1)} ms</span>
            </div>
            <div className="flex items-center gap-1">
              <button
                onClick={() => setTab("folders")}
                className={`px-2.5 py-1 rounded text-xs cursor-pointer ${
                  tab === "folders"
                    ? "bg-[#2563eb] text-white"
                    : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
                }`}
              >
                By Item ({report.children.length})
              </button>
              <button
                onClick={() => setTab("files")}
                className={`px-2.5 py-1 rounded text-xs cursor-pointer ${
                  tab === "files"
                    ? "bg-[#2563eb] text-white"
                    : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
                }`}
              >
                Top Largest Files
              </button>
            </div>
          </div>
        )}

        <div className="flex-1 overflow-y-auto p-3 bg-[#181818] space-y-1.5">
          {loading ? (
            <div className="text-xs text-neutral-400 text-center py-12">
              Scanning disk usage in parallel...
            </div>
          ) : error ? (
            <div className="text-xs text-red-400 text-center py-12">{error}</div>
          ) : !report ? null : tab === "folders" ? (
            report.children.map((item) => (
              <button
                key={item.path}
                onClick={() => {
                  if (item.is_dir) {
                    onNavigate(item.path);
                    onClose();
                  }
                }}
                className="w-full text-left p-2 rounded-lg bg-[#222224] hover:bg-[#2a2a2d] border border-[#2e2e30] space-y-1.5 cursor-pointer"
              >
                <div className="flex items-center justify-between gap-2 text-xs">
                  <div className="flex items-center gap-2 min-w-0">
                    {item.is_dir ? (
                      <Folder className="w-3.5 h-3.5 text-[#60a5fa] shrink-0" />
                    ) : (
                      <File className="w-3.5 h-3.5 text-neutral-400 shrink-0" />
                    )}
                    <span className="truncate font-medium text-neutral-100">{item.name}</span>
                    {item.is_dir && (
                      <span className="text-[10px] text-neutral-500">
                        {item.file_count.toLocaleString()} files
                      </span>
                    )}
                  </div>
                  <div className="font-mono text-[11px] text-neutral-300 shrink-0">
                    {formatBytes(item.size_bytes)}{" "}
                    <span className="text-neutral-500">({item.percent.toFixed(1)}%)</span>
                  </div>
                </div>
                <div className="w-full h-1.5 rounded-full bg-[#181818] overflow-hidden">
                  <div
                    className="h-full bg-[#2563eb] rounded-full"
                    style={{ width: `${Math.max(1, Math.min(100, item.percent))}%` }}
                  />
                </div>
              </button>
            ))
          ) : (
            report.largest_files.map((f) => (
              <div
                key={f.path}
                className="p-2 rounded-lg bg-[#222224] border border-[#2e2e30] flex items-center justify-between gap-3 text-xs"
              >
                <div className="min-w-0">
                  <div className="font-medium text-neutral-100 truncate">{f.name}</div>
                  <div className="text-[10px] font-mono text-neutral-500 truncate">{f.path}</div>
                </div>
                <span className="font-mono text-neutral-200 shrink-0">
                  {formatBytes(f.size_bytes)}
                </span>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}

interface DuplicateFinderModalProps {
  rootPath: string;
  onTrashed: (count: number) => void;
  onClose: () => void;
}

export function DuplicateFinderModal({
  rootPath,
  onTrashed,
  onClose,
}: DuplicateFinderModalProps) {
  const [report, setReport] = useState<DuplicateReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [trashing, setTrashing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    void invoke<DuplicateReport>("find_duplicate_files", {
      path: rootPath,
      minSizeBytes: 1024,
    })
      .then((res) => {
        if (active) setReport(res);
      })
      .catch((err) => {
        if (active) setError(String(err));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [rootPath]);

  const handleTrashAllExtras = async () => {
    if (!report || report.duplicate_groups.length === 0) return;
    const extras = report.duplicate_groups.flatMap((g) => g.paths.slice(1));
    if (extras.length === 0) return;
    setTrashing(true);
    try {
      const count = await invoke<number>("trash_items", { paths: extras });
      onTrashed(count);
    } catch (err) {
      setError(String(err));
    } finally {
      setTrashing(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[700px] max-w-full max-h-[84vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between">
          <div className="flex items-center gap-2 min-w-0">
            <Copy className="w-4 h-4 text-neutral-400 shrink-0" />
            <div className="min-w-0">
              <h2 className="text-sm font-semibold text-neutral-100">Duplicate File Finder</h2>
              <p className="text-[11px] font-mono text-neutral-400 truncate">{rootPath}</p>
            </div>
          </div>
          <button onClick={onClose} className="text-neutral-400 hover:text-neutral-100 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        {report && (
          <div className="px-4 py-2 bg-[#1e1e1e] border-b border-[#333336] flex items-center justify-between text-xs">
            <div className="flex items-center gap-3 font-mono text-neutral-300">
              <span>{report.duplicate_groups.length} groups</span>
              <span className="text-neutral-600">|</span>
              <span>{report.total_duplicate_files} extra copies</span>
              <span className="text-neutral-600">|</span>
              <span>Reclaimable: {formatBytes(report.total_wasted_bytes)}</span>
              <span className="text-neutral-600">|</span>
              <span className="text-neutral-400">{report.elapsed_ms.toFixed(1)} ms</span>
            </div>
            {report.total_duplicate_files > 0 && (
              <button
                onClick={() => void handleTrashAllExtras()}
                disabled={trashing}
                className="h-7 px-2.5 rounded-md text-xs flex items-center gap-1.5 bg-red-600/80 hover:bg-red-600 text-white cursor-pointer"
              >
                <Trash2 className="w-3.5 h-3.5" />
                <span>{trashing ? "Moving to Trash..." : "Trash Extras (Keep 1st)"}</span>
              </button>
            )}
          </div>
        )}

        <div className="flex-1 overflow-y-auto p-3 bg-[#181818] space-y-2.5">
          {loading ? (
            <div className="text-xs text-neutral-400 text-center py-12">
              Running 3-stage parallel SHA-256 duplicate scan...
            </div>
          ) : error ? (
            <div className="text-xs text-red-400 text-center py-12">{error}</div>
          ) : report && report.duplicate_groups.length === 0 ? (
            <div className="text-xs text-neutral-400 text-center py-12">
              No duplicate files found (scanned {report.scanned_files.toLocaleString()} files ≥ 1 KB
              in {report.elapsed_ms.toFixed(1)} ms).
            </div>
          ) : (
            report?.duplicate_groups.map((group) => (
              <div
                key={group.sha256}
                className="rounded-lg bg-[#222224] border border-[#2e2e30] overflow-hidden"
              >
                <div className="px-3 py-1.5 bg-[#1e1e1e] border-b border-[#2e2e30] flex items-center justify-between text-[11px] font-mono">
                  <span className="text-neutral-300">
                    {group.paths.length} identical copies × {formatBytes(group.size_bytes)}
                  </span>
                  <span className="text-neutral-500">SHA-256: {group.sha256.slice(0, 12)}…</span>
                </div>
                <div className="divide-y divide-[#2a2a2d] text-xs font-mono">
                  {group.paths.map((p, idx) => (
                    <div key={p} className="px-3 py-1.5 flex items-center justify-between gap-2">
                      <span className="truncate text-neutral-200" title={p}>
                        {p}
                      </span>
                      <span className="text-[10px] shrink-0 text-neutral-500">
                        {idx === 0 ? "KEEP" : "EXTRA"}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}

interface DiffLine {
  kind: "same" | "add" | "del";
  text: string;
}

function computeLineDiff(aText: string, bText: string): DiffLine[] {
  const a = aText.split("\n").slice(0, 1500);
  const b = bText.split("\n").slice(0, 1500);
  const n = a.length;
  const m = b.length;

  // Fast fallback for very large files to keep UI instant
  if (n * m > 400_000) {
    const out: DiffLine[] = [];
    const maxLen = Math.max(n, m);
    for (let i = 0; i < maxLen; i++) {
      if (i < n && i < m && a[i] === b[i]) {
        out.push({ kind: "same", text: a[i] });
      } else {
        if (i < n) out.push({ kind: "del", text: a[i] });
        if (i < m) out.push({ kind: "add", text: b[i] });
      }
    }
    return out;
  }

  const dp: Uint32Array[] = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }

  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ kind: "same", text: a[i] });
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.push({ kind: "del", text: a[i] });
      i++;
    } else {
      out.push({ kind: "add", text: b[j] });
      j++;
    }
  }
  while (i < n) out.push({ kind: "del", text: a[i++] });
  while (j < m) out.push({ kind: "add", text: b[j++] });
  return out;
}

interface DiffModalProps {
  fileA: FileEntry;
  fileB: FileEntry;
  onClose: () => void;
}

export function DiffModal({ fileA, fileB, onClose }: DiffModalProps) {
  const [lines, setLines] = useState<DiffLine[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    void invoke<[string, string]>("read_files_for_diff", {
      pathA: fileA.path,
      pathB: fileB.path,
    })
      .then(([a, b]) => {
        if (active) setLines(computeLineDiff(a, b));
      })
      .catch((err) => {
        if (active) setError(String(err));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [fileA.path, fileB.path]);

  const added = lines.filter((l) => l.kind === "add").length;
  const removed = lines.filter((l) => l.kind === "del").length;

  return (
    <div
      className="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-5"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[880px] max-w-full h-[84vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between gap-3">
          <div className="flex items-center gap-2 min-w-0">
            <FileDiff className="w-4 h-4 text-neutral-400 shrink-0" />
            <div className="min-w-0">
              <h2 className="text-sm font-semibold text-neutral-100 truncate">
                {fileA.name} ↔ {fileB.name}
              </h2>
              {!loading && !error && (
                <p className="text-[11px] font-mono text-neutral-400">
                  <span className="text-emerald-400">+{added}</span>{" "}
                  <span className="text-red-400">-{removed}</span>{" "}
                  {added === 0 && removed === 0 ? "• Identical files" : ""}
                </p>
              )}
            </div>
          </div>
          <button onClick={onClose} className="text-neutral-400 hover:text-neutral-100 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex-1 overflow-auto bg-[#181818] font-mono text-xs leading-relaxed">
          {loading ? (
            <div className="text-neutral-400 text-center py-12">Computing diff...</div>
          ) : error ? (
            <div className="text-red-400 text-center py-12">{error}</div>
          ) : (
            lines.map((line, idx) => (
              <div
                key={idx}
                className={`px-4 py-0.5 whitespace-pre-wrap break-words ${
                  line.kind === "add"
                    ? "bg-emerald-500/15 text-emerald-200"
                    : line.kind === "del"
                      ? "bg-red-500/15 text-red-200"
                      : "text-neutral-400"
                }`}
              >
                <span className="inline-block w-5 select-none opacity-70">
                  {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                </span>
                {line.text}
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}

interface CryptoModalProps {
  mode: "encrypt" | "decrypt";
  entry: FileEntry;
  onDone: (outPath: string) => void;
  onClose: () => void;
}

export function CryptoModal({ mode, entry, onDone, onClose }: CryptoModalProps) {
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!password) return;
    setBusy(true);
    setError(null);
    try {
      const cmd = mode === "encrypt" ? "encrypt_file_cmd" : "decrypt_file_cmd";
      const outPath = await invoke<string>(cmd, { path: entry.path, password });
      onDone(outPath);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <form
        onSubmit={(e) => void handleSubmit(e)}
        onClick={(e) => e.stopPropagation()}
        className="w-[400px] max-w-full rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl p-4 space-y-3 text-neutral-200"
      >
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2 text-sm font-semibold text-neutral-100">
            {mode === "encrypt" ? (
              <Lock className="w-4 h-4 text-neutral-400" />
            ) : (
              <Unlock className="w-4 h-4 text-neutral-400" />
            )}
            <span>{mode === "encrypt" ? "Encrypt File (AES-256-GCM)" : "Decrypt File"}</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="text-neutral-400 hover:text-neutral-100 cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <p className="text-xs text-neutral-400 truncate" title={entry.name}>
          {entry.name}
        </p>

        <input
          type="password"
          autoFocus
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder={mode === "encrypt" ? "Choose a strong password..." : "Enter password..."}
          className="w-full h-9 px-3 rounded-md bg-[#1e1e1e] border border-[#3a3a3d] text-sm text-neutral-100 outline-none focus:border-[#2563eb]"
        />

        {error && <div className="text-xs text-red-400">{error}</div>}

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            onClick={onClose}
            className="h-8 px-3 rounded-md text-xs bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d] cursor-pointer"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={busy || !password}
            className="h-8 px-3.5 rounded-md text-xs font-medium bg-[#2563eb] text-white hover:bg-[#1d4ed8] disabled:opacity-40 cursor-pointer"
          >
            {busy ? "Processing..." : mode === "encrypt" ? "Encrypt" : "Decrypt"}
          </button>
        </div>
      </form>
    </div>
  );
}
