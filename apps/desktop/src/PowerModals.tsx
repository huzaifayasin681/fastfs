import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ChevronLeft,
  ChevronRight,
  Code,
  ExternalLink,
  Eye,
  File,
  Folder,
  Hash,
  Image as ImageIcon,
  RefreshCw,
  RotateCw,
  Search,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type {
  ConflictPolicy,
  ContentSearchResponse,
  FileEntry,
  FilePreview,
  IndexStats,
  SearchResponse,
} from "./types";
import { formatBytes, formatEntryType, formatModified } from "./utils";

const LazyMarkdownView = lazy(() => import("./MarkdownView"));
const LazyPdfViewer = lazy(() => import("./PdfViewer"));
const LazyCodeHighlightView = lazy(() => import("./CodeHighlightView"));

const CODE_EXTS = new Set([
  "rs",
  "ts",
  "tsx",
  "js",
  "jsx",
  "py",
  "json",
  "toml",
  "yaml",
  "yml",
  "sh",
  "css",
  "html",
  "go",
  "c",
  "h",
  "cpp",
  "java",
  "sql",
]);

interface QuickPreviewModalProps {
  entry: FileEntry;
  siblings?: FileEntry[];
  onSelectEntry?: (entry: FileEntry) => void;
  onConvertImage?: (path: string) => void;
  onOpenExternal: (path: string) => void;
  onClose: () => void;
}

export function QuickPreviewModal({
  entry,
  siblings = [],
  onSelectEntry,
  onConvertImage,
  onOpenExternal,
  onClose,
}: QuickPreviewModalProps) {
  const [preview, setPreview] = useState<FilePreview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [sha256, setSha256] = useState<string | null>(null);
  const [hashing, setHashing] = useState(false);
  const imgContainerRef = useRef<HTMLDivElement>(null);
  const [imgZoom, setImgZoom] = useState(1);
  const [imgRotate, setImgRotate] = useState(0);
  const [imgPan, setImgPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [dragOrigin, setDragOrigin] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [mdRaw, setMdRaw] = useState(false);

  const fileSiblings = siblings.filter((e) => !e.is_dir);
  const currentIdx = fileSiblings.findIndex((e) => e.path === entry.path);
  const canPrev = Boolean(onSelectEntry && currentIdx > 0);
  const canNext = Boolean(onSelectEntry && currentIdx >= 0 && currentIdx < fileSiblings.length - 1);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    setSha256(null);
    setImgZoom(1);
    setImgRotate(0);
    setImgPan({ x: 0, y: 0 });
    setMdRaw(false);

    void invoke<FilePreview>("read_file_preview", { path: entry.path })
      .then((res) => {
        if (active) setPreview(res);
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
  }, [entry.path]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "ArrowLeft" && preview?.kind !== "pdf" && canPrev && onSelectEntry) {
        e.preventDefault();
        onSelectEntry(fileSiblings[currentIdx - 1]);
      } else if (e.key === "ArrowRight" && preview?.kind !== "pdf" && canNext && onSelectEntry) {
        e.preventDefault();
        onSelectEntry(fileSiblings[currentIdx + 1]);
      } else if (preview?.kind === "image") {
        if (e.key === "+" || e.key === "=") {
          setImgZoom((z) => Math.min(5, Number((z + 0.25).toFixed(2))));
        } else if (e.key === "-") {
          setImgZoom((z) => {
            const next = Math.max(0.25, Number((z - 0.25).toFixed(2)));
            if (next <= 1) setImgPan({ x: 0, y: 0 });
            return next;
          });
        } else if (e.key === "0") {
          setImgZoom(1);
          setImgRotate(0);
          setImgPan({ x: 0, y: 0 });
        } else if (e.key === "r" || e.key === "R") {
          setImgRotate((r) => (r + 90) % 360);
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [canNext, canPrev, currentIdx, fileSiblings, onClose, onSelectEntry, preview?.kind]);

  // Non-passive wheel listener so touchpad two-finger pinch zooms ONLY the image, not the app.
  useEffect(() => {
    if (preview?.kind !== "image") return;
    const el = imgContainerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        e.stopPropagation();
        const factor = e.deltaY < 0 ? 1.08 : 0.92;
        setImgZoom((z) => {
          const next = Math.max(0.25, Math.min(5, Number((z * factor).toFixed(3))));
          if (next <= 1) setImgPan({ x: 0, y: 0 });
          return next;
        });
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    let unlistenPinch: (() => void) | null = null;
    void listen<number>("native-pinch-zoom", (event) => {
      const ratio = event.payload;
      if (Number.isFinite(ratio) && ratio > 0) {
        setImgZoom((z) => {
          const next = Math.max(0.25, Math.min(5, Number((z * ratio).toFixed(3))));
          if (next <= 1) setImgPan({ x: 0, y: 0 });
          return next;
        });
      }
    }).then((fn) => {
      unlistenPinch = fn;
    });
    return () => {
      el.removeEventListener("wheel", onWheel);
      if (unlistenPinch) unlistenPinch();
    };
  }, [preview?.kind]);

  const handleHash = async () => {
    setHashing(true);
    try {
      const h = await invoke<string>("compute_file_sha256", { path: entry.path });
      setSha256(h);
    } catch (err) {
      setError(String(err));
    } finally {
      setHashing(false);
    }
  };

  const mediaUrl =
    preview && ["image", "pdf", "video", "audio"].includes(preview.kind)
      ? convertFileSrc(entry.path)
      : "";

  return (
    <div
      className="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-5"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[920px] max-w-full h-[86vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden"
      >
        <div className="px-4 py-2.5 border-b border-[#333336] flex items-center justify-between gap-3">
          <div className="flex items-center gap-2 min-w-0">
            {onSelectEntry && fileSiblings.length > 1 && (
              <div className="flex items-center gap-0.5 shrink-0 mr-1">
                <button
                  onClick={() => canPrev && onSelectEntry(fileSiblings[currentIdx - 1])}
                  disabled={!canPrev}
                  className="p-1 rounded hover:bg-[#323235] text-neutral-300 disabled:opacity-30 cursor-pointer"
                  title="Previous file (←)"
                >
                  <ChevronLeft className="w-4 h-4" />
                </button>
                <button
                  onClick={() => canNext && onSelectEntry(fileSiblings[currentIdx + 1])}
                  disabled={!canNext}
                  className="p-1 rounded hover:bg-[#323235] text-neutral-300 disabled:opacity-30 cursor-pointer"
                  title="Next file (→)"
                >
                  <ChevronRight className="w-4 h-4" />
                </button>
              </div>
            )}
            <div className="min-w-0">
              <h2 className="text-sm font-semibold text-neutral-100 truncate">{entry.name}</h2>
              <p className="text-[11px] font-mono text-neutral-400">
                {formatEntryType(entry)}
                {preview?.width && preview?.height ? ` • ${preview.width} × ${preview.height}` : ""}
                {" • "}
                {formatBytes(entry.size_bytes)} • {formatModified(entry.modified_unix_secs)}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {preview?.kind === "image" && (
              <>
                <button
                  onClick={() => setImgZoom((z) => Math.max(0.25, Number((z - 0.25).toFixed(2))))}
                  className="h-7 px-2 rounded-md text-xs bg-[#1e1e1e] border border-[#333336] text-neutral-300 hover:bg-[#323235] cursor-pointer"
                  title="Zoom Out (-)"
                >
                  <ZoomOut className="w-3.5 h-3.5" />
                </button>
                <button
                  onClick={() => {
                    setImgZoom(1);
                    setImgRotate(0);
                    setImgPan({ x: 0, y: 0 });
                  }}
                  className="h-7 px-2 rounded-md text-[11px] font-mono bg-[#1e1e1e] border border-[#333336] text-neutral-300 hover:bg-[#323235] cursor-pointer"
                  title="Reset Zoom (0)"
                >
                  {Math.round(imgZoom * 100)}%
                </button>
                <button
                  onClick={() => setImgZoom((z) => Math.min(5, Number((z + 0.25).toFixed(2))))}
                  className="h-7 px-2 rounded-md text-xs bg-[#1e1e1e] border border-[#333336] text-neutral-300 hover:bg-[#323235] cursor-pointer"
                  title="Zoom In (+)"
                >
                  <ZoomIn className="w-3.5 h-3.5" />
                </button>
                <button
                  onClick={() => setImgRotate((r) => (r + 90) % 360)}
                  className="h-7 px-2 rounded-md text-xs bg-[#1e1e1e] border border-[#333336] text-neutral-300 hover:bg-[#323235] cursor-pointer"
                  title="Rotate 90° (R)"
                >
                  <RotateCw className="w-3.5 h-3.5" />
                </button>
                {onConvertImage && (
                  <button
                    onClick={() => onConvertImage(entry.path)}
                    className="h-7 px-2.5 rounded-md text-xs flex items-center gap-1.5 bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-200 hover:bg-[#323235] cursor-pointer"
                  >
                    <ImageIcon className="w-3.5 h-3.5 text-neutral-400" />
                    <span>Convert</span>
                  </button>
                )}
              </>
            )}

            {preview?.kind === "markdown" && (
              <button
                onClick={() => setMdRaw((v) => !v)}
                className="h-7 px-2.5 rounded-md text-xs flex items-center gap-1.5 bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-200 hover:bg-[#323235] cursor-pointer"
              >
                {mdRaw ? <Eye className="w-3.5 h-3.5" /> : <Code className="w-3.5 h-3.5" />}
                <span>{mdRaw ? "Rendered" : "Raw"}</span>
              </button>
            )}

            <button
              onClick={() => void handleHash()}
              disabled={hashing}
              className="h-7 px-2.5 rounded-md text-xs flex items-center gap-1 bg-[#1e1e1e] border border-[#333336] text-neutral-200 hover:bg-[#323235] cursor-pointer"
            >
              <Hash className="w-3.5 h-3.5 text-neutral-400" />
              <span>{hashing ? "Hashing..." : "SHA-256"}</span>
            </button>
            <button
              onClick={() => onOpenExternal(entry.path)}
              className="h-7 px-2.5 rounded-md text-xs flex items-center gap-1 bg-[#2563eb] text-white hover:bg-[#1d4ed8] cursor-pointer"
            >
              <ExternalLink className="w-3.5 h-3.5" />
              <span>Open</span>
            </button>
            <button
              onClick={onClose}
              className="p-1 text-neutral-400 hover:text-neutral-100 cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {sha256 && (
          <div className="px-4 py-1.5 bg-[#1e1e1e] border-b border-[#333336] text-[11px] font-mono text-neutral-300 break-all">
            SHA-256: {sha256}
          </div>
        )}

        <div className="flex-1 overflow-auto p-4 bg-[#181818]">
          {loading ? (
            <div className="text-xs text-neutral-400 text-center py-12">Loading preview...</div>
          ) : error ? (
            <div className="text-xs text-red-400 text-center py-12">{error}</div>
          ) : preview?.kind === "image" ? (
            <div
              ref={imgContainerRef}
              className={`w-full h-full flex items-center justify-center overflow-hidden ${
                imgZoom > 1 ? (dragging ? "cursor-grabbing" : "cursor-grab") : "cursor-default"
              }`}
              onPointerDown={(e) => {
                if (imgZoom <= 1) return;
                setDragging(true);
                setDragOrigin({ x: e.clientX - imgPan.x, y: e.clientY - imgPan.y });
              }}
              onPointerMove={(e) => {
                if (!dragging) return;
                setImgPan({ x: e.clientX - dragOrigin.x, y: e.clientY - dragOrigin.y });
              }}
              onPointerUp={() => setDragging(false)}
              onPointerLeave={() => setDragging(false)}
            >
              <img
                src={mediaUrl}
                alt={entry.name}
                style={{
                  transform: `translate(${imgPan.x}px, ${imgPan.y}px) scale(${imgZoom}) rotate(${imgRotate}deg)`,
                  transition: dragging ? "none" : "transform 120ms ease-out",
                }}
                className="max-h-full max-w-full rounded border border-[#2e2e2e] object-contain select-none"
                draggable={false}
              />
            </div>
          ) : preview?.kind === "pdf" ? (
            <Suspense
              fallback={
                <div className="text-xs text-neutral-400 text-center py-12">
                  Loading PDF engine...
                </div>
              }
            >
              <LazyPdfViewer src={mediaUrl} />
            </Suspense>
          ) : preview?.kind === "markdown" ? (
            mdRaw ? (
              <pre className="text-xs font-mono text-neutral-200 whitespace-pre-wrap break-words leading-relaxed">
                {preview.content}
                {preview.truncated && "\n\n--- Preview truncated at 512 KB ---"}
              </pre>
            ) : (
              <Suspense
                fallback={
                  <div className="text-xs text-neutral-400 text-center py-12">
                    Rendering Markdown...
                  </div>
                }
              >
                <LazyMarkdownView source={preview.content} />
              </Suspense>
            )
          ) : preview?.kind === "video" ? (
            <div className="w-full h-full flex items-center justify-center">
              <video
                src={mediaUrl}
                controls
                className="max-h-full max-w-full rounded-lg border border-[#2e2e2e] bg-black"
              />
            </div>
          ) : preview?.kind === "audio" ? (
            <div className="w-full h-full flex flex-col items-center justify-center gap-3">
              <div className="text-sm font-medium text-neutral-200">{entry.name}</div>
              <audio src={mediaUrl} controls className="w-96 max-w-full" />
            </div>
          ) : preview?.kind === "text" ? (
            CODE_EXTS.has(entry.name.split(".").pop()?.toLowerCase() ?? "") ? (
              <Suspense
                fallback={
                  <pre className="text-xs font-mono text-neutral-200 whitespace-pre-wrap break-words leading-relaxed">
                    {preview.content}
                  </pre>
                }
              >
                <LazyCodeHighlightView
                  code={preview.content}
                  filename={entry.name}
                  truncated={preview.truncated}
                />
              </Suspense>
            ) : (
              <pre className="text-xs font-mono text-neutral-200 whitespace-pre-wrap break-words leading-relaxed">
                {preview.content}
                {preview.truncated && "\n\n--- Preview truncated at 512 KB ---"}
              </pre>
            )
          ) : (
            <div className="text-xs text-neutral-400 text-center py-12">
              {preview?.content ?? "No preview available."}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

interface GlobalSearchModalProps {
  rootPath: string;
  onJumpToEntry: (entry: FileEntry) => void;
  onClose: () => void;
}

export function GlobalSearchModal({
  rootPath,
  onJumpToEntry,
  onClose,
}: GlobalSearchModalProps) {
  const [mode, setMode] = useState<"name" | "content">("name");
  const [query, setQuery] = useState("");
  const [indexing, setIndexing] = useState(false);
  const [searchingContent, setSearchingContent] = useState(false);
  const [stats, setStats] = useState<IndexStats | null>(null);
  const [result, setResult] = useState<SearchResponse | null>(null);
  const [contentResult, setContentResult] = useState<ContentSearchResponse | null>(null);

  const rebuildIndex = async () => {
    setIndexing(true);
    try {
      const s = await invoke<IndexStats>("build_search_index", {
        root: rootPath,
        respectGitignore: true,
      });
      setStats(s);
    } finally {
      setIndexing(false);
    }
  };

  useEffect(() => {
    void rebuildIndex();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rootPath]);

  useEffect(() => {
    if (!query.trim()) {
      setResult(null);
      setContentResult(null);
      return;
    }
    let active = true;
    if (mode === "name") {
      void invoke<SearchResponse>("query_search_index", { query, limit: 50 }).then((res) => {
        if (active) setResult(res);
      });
    } else {
      const timer = setTimeout(() => {
        setSearchingContent(true);
        void invoke<ContentSearchResponse>("search_file_contents", {
          root: rootPath,
          query,
          limit: 60,
        })
          .then((res) => {
            if (active) setContentResult(res);
          })
          .finally(() => {
            if (active) setSearchingContent(false);
          });
      }, 180);
      return () => {
        active = false;
        clearTimeout(timer);
      };
    }
    return () => {
      active = false;
    };
  }, [mode, query, rootPath, stats]);

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-start justify-center pt-16 p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[620px] max-w-full rounded-xl bg-[#18181b] border border-zinc-700 shadow-2xl overflow-hidden"
      >
        <div className="px-3.5 py-2.5 border-b border-[#333336] flex items-center gap-2">
          <Search className="w-4 h-4 text-neutral-400 shrink-0" />
          <input
            type="text"
            autoFocus
            placeholder={
              mode === "name"
                ? `Search filenames in ${rootPath}...`
                : `Search text inside files in ${rootPath}...`
            }
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") onClose();
              if (e.key === "Enter" && mode === "name" && result?.matches[0]) {
                onJumpToEntry(result.matches[0]);
                onClose();
              }
            }}
            className="flex-1 bg-transparent text-sm text-neutral-100 placeholder-neutral-500 outline-none"
          />
          <div className="flex items-center gap-1 shrink-0 bg-[#1e1e1e] p-0.5 rounded-md border border-[#333336]">
            <button
              onClick={() => setMode("name")}
              className={`px-2 py-0.5 rounded text-[11px] cursor-pointer ${
                mode === "name" ? "bg-[#2563eb] text-white" : "text-neutral-400 hover:text-neutral-200"
              }`}
            >
              Names
            </button>
            <button
              onClick={() => setMode("content")}
              className={`px-2 py-0.5 rounded text-[11px] cursor-pointer ${
                mode === "content" ? "bg-[#2563eb] text-white" : "text-neutral-400 hover:text-neutral-200"
              }`}
            >
              Inside Files
            </button>
          </div>
          <button
            onClick={() => void rebuildIndex()}
            disabled={indexing}
            title="Re-index folder"
            className="p-1 rounded text-neutral-400 hover:text-neutral-100 hover:bg-[#323235] cursor-pointer"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${indexing ? "animate-spin" : ""}`} />
          </button>
          <button onClick={onClose} className="text-neutral-500 hover:text-neutral-200 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="px-3.5 py-1.5 bg-[#1e1e1e] border-b border-[#333336] flex items-center justify-between text-[11px] font-mono text-neutral-400">
          <span>
            {mode === "content"
              ? searchingContent
                ? "Searching file contents in parallel..."
                : contentResult
                  ? `Searched ${contentResult.files_searched.toLocaleString()} files in ${contentResult.elapsed_ms.toFixed(1)} ms`
                  : "Parallel grep (respects .gitignore)"
              : indexing
                ? "Building parallel Rust search index..."
                : stats
                  ? `Indexed ${stats.total_entries.toLocaleString()} items in ${stats.build_ms.toFixed(1)} ms`
                  : "Ready"}
          </span>
          {mode === "name" && result && (
            <span className="text-neutral-300">
              {result.matches.length} hits in {result.elapsed_ms.toFixed(2)} ms
            </span>
          )}
          {mode === "content" && contentResult && (
            <span className="text-neutral-300">{contentResult.matches.length} line hits</span>
          )}
        </div>

        <div className="max-h-96 overflow-y-auto divide-y divide-[#2a2a2d]">
          {!query.trim() ? (
            <div className="p-6 text-center text-xs text-neutral-500">
              {mode === "name"
                ? 'Type any filename or multi-word path query (e.g. "components tsx")'
                : 'Type any text or code snippet to search inside files (e.g. "copy_file_range")'}
            </div>
          ) : mode === "content" ? (
            contentResult && contentResult.matches.length === 0 ? (
              <div className="p-6 text-center text-xs text-neutral-500">No text matches found</div>
            ) : (
              contentResult?.matches.map((hit, idx) => (
                <button
                  key={`${hit.path}:${hit.line_number}:${idx}`}
                  onClick={() => {
                    onJumpToEntry({
                      path: hit.path,
                      name: hit.file_name,
                      is_dir: false,
                      is_symlink: false,
                      size_bytes: 0,
                      modified_unix_secs: null,
                      is_hidden: false,
                    });
                    onClose();
                  }}
                  className="w-full px-3.5 py-2 text-left hover:bg-[#2a2d34] cursor-pointer space-y-0.5"
                >
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="font-medium text-neutral-100 truncate">{hit.file_name}</span>
                    <span className="font-mono text-[10px] text-neutral-400 shrink-0">
                      Line {hit.line_number}
                    </span>
                  </div>
                  <div className="text-[11px] font-mono text-neutral-300 truncate">
                    {hit.line_text}
                  </div>
                  <div className="text-[10px] font-mono text-neutral-500 truncate">{hit.path}</div>
                </button>
              ))
            )
          ) : result && result.matches.length === 0 ? (
            <div className="p-6 text-center text-xs text-neutral-500">No matches found</div>
          ) : (
            result?.matches.map((entry) => (
              <button
                key={entry.path}
                onClick={() => {
                  onJumpToEntry(entry);
                  onClose();
                }}
                className="w-full px-3.5 py-2 flex items-center gap-2.5 text-left hover:bg-[#2a2d34] cursor-pointer"
              >
                {entry.is_dir ? (
                  <Folder className="w-4 h-4 text-[#5b9bd5] shrink-0" />
                ) : (
                  <File className="w-4 h-4 text-neutral-400 shrink-0" />
                )}
                <div className="min-w-0 flex-1">
                  <div className="text-xs font-medium text-neutral-100 truncate">{entry.name}</div>
                  <div className="text-[10px] font-mono text-neutral-500 truncate">{entry.path}</div>
                </div>
                {!entry.is_dir && (
                  <span className="text-[10px] font-mono text-neutral-400 shrink-0">
                    {formatBytes(entry.size_bytes)}
                  </span>
                )}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}

interface ConflictModalProps {
  conflicts: string[];
  onChoose: (policy: ConflictPolicy) => void;
  onCancel: () => void;
}

export function ConflictResolutionModal({
  conflicts,
  onChoose,
  onCancel,
}: ConflictModalProps) {
  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onCancel}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[420px] rounded-xl bg-[#18181b] border border-amber-500/40 shadow-2xl p-4 space-y-3.5"
      >
        <div className="flex items-center gap-2 text-sm font-semibold text-zinc-100">
          <AlertTriangle className="w-4 h-4 text-amber-400" />
          <span>File Conflict Detected</span>
        </div>
        <p className="text-xs text-zinc-300 leading-relaxed">
          <span className="font-semibold text-amber-300">{conflicts.length} item(s)</span> already
          exist in this folder:
        </p>
        <div className="max-h-24 overflow-y-auto rounded-md bg-[#09090b] border border-zinc-800 p-2 space-y-1">
          {conflicts.slice(0, 6).map((name) => (
            <div key={name} className="text-xs font-mono text-zinc-300 truncate">
              • {name}
            </div>
          ))}
          {conflicts.length > 6 && (
            <div className="text-[11px] text-zinc-500">+{conflicts.length - 6} more</div>
          )}
        </div>
        <div className="flex justify-end gap-2 pt-1">
          <button
            onClick={onCancel}
            className="h-8 px-2.5 rounded-md text-xs bg-zinc-800 text-zinc-300 hover:bg-zinc-700 cursor-pointer"
          >
            Cancel
          </button>
          <button
            onClick={() => onChoose("skip")}
            className="h-8 px-2.5 rounded-md text-xs bg-zinc-800 text-sky-300 hover:bg-zinc-700 cursor-pointer"
          >
            Skip
          </button>
          <button
            onClick={() => onChoose("keep_both")}
            className="h-8 px-2.5 rounded-md text-xs bg-emerald-600 text-white hover:bg-emerald-500 cursor-pointer"
          >
            Keep Both
          </button>
          <button
            onClick={() => onChoose("overwrite")}
            className="h-8 px-2.5 rounded-md text-xs bg-amber-600 text-white hover:bg-amber-500 cursor-pointer"
          >
            Replace
          </button>
        </div>
      </div>
    </div>
  );
}
