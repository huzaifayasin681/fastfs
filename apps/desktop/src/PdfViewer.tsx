import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as pdfjsLib from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { ChevronLeft, ChevronRight, ZoomIn, ZoomOut } from "lucide-react";

pdfjsLib.GlobalWorkerOptions.workerSrc = workerUrl;

interface PdfViewerProps {
  src: string;
}

export default function PdfViewer({ src }: PdfViewerProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [pdfDoc, setPdfDoc] = useState<pdfjsLib.PDFDocumentProxy | null>(null);
  const [pageNum, setPageNum] = useState(1);
  const [pageDraft, setPageDraft] = useState("1");
  const [numPages, setNumPages] = useState(0);
  const [scale, setScale] = useState(1.25);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setPageDraft(String(pageNum));
  }, [pageNum]);

  useEffect(() => {
    if (!numPages) return;
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.tagName === "INPUT") return;
      if (e.key === "ArrowLeft" || e.key === "PageUp") {
        e.preventDefault();
        e.stopPropagation();
        setPageNum((p) => Math.max(1, p - 1));
      } else if (e.key === "ArrowRight" || e.key === "PageDown") {
        e.preventDefault();
        e.stopPropagation();
        setPageNum((p) => Math.min(numPages, p + 1));
      } else if (e.key === "+" || e.key === "=") {
        setScale((s) => Math.min(3, Number((s + 0.25).toFixed(2))));
      } else if (e.key === "-") {
        setScale((s) => Math.max(0.5, Number((s - 0.25).toFixed(2))));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [numPages]);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setPageNum(1);

    const loadingTask = pdfjsLib.getDocument({ url: src });
    loadingTask.promise
      .then((doc) => {
        if (cancelled) {
          return;
        }
        setPdfDoc(doc);
        setNumPages(doc.numPages);
        setLoading(false);
      })
      .catch((err) => {
        if (!cancelled) {
          setError(`Failed to load PDF: ${String(err)}`);
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
      void loadingTask.destroy();
      setPdfDoc(null);
    };
  }, [src]);

  useEffect(() => {
    if (!pdfDoc || !canvasRef.current) return;
    let cancelled = false;
    let renderTask: pdfjsLib.RenderTask | null = null;

    void pdfDoc.getPage(pageNum).then((page) => {
      if (cancelled || !canvasRef.current) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const viewport = page.getViewport({ scale: scale * dpr });
      const canvas = canvasRef.current;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;

      canvas.width = Math.floor(viewport.width);
      canvas.height = Math.floor(viewport.height);
      canvas.style.width = `${Math.floor(viewport.width / dpr)}px`;
      canvas.style.height = `${Math.floor(viewport.height / dpr)}px`;

      renderTask = page.render({ canvasContext: ctx, viewport, canvas });
      renderTask.promise.catch(() => {
        // Ignore cancellation errors when switching pages/zoom quickly.
      });
    });

    return () => {
      cancelled = true;
      if (renderTask) {
        renderTask.cancel();
      }
    };
  }, [pdfDoc, pageNum, scale]);

  // Intercept two-finger touchpad pinch (ctrl+wheel) with { passive: false } so it zooms ONLY the PDF.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        e.stopPropagation();
        const factor = e.deltaY < 0 ? 1.08 : 0.92;
        setScale((s) => Math.max(0.5, Math.min(3.5, Number((s * factor).toFixed(3)))));
      }
    };
    const blockGesture = (e: Event) => {
      e.preventDefault();
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    el.addEventListener("gesturestart", blockGesture, { passive: false });
    el.addEventListener("gesturechange", blockGesture, { passive: false });

    let unlistenPinch: (() => void) | null = null;
    void listen<number>("native-pinch-zoom", (event) => {
      const ratio = event.payload;
      if (Number.isFinite(ratio) && ratio > 0) {
        setScale((s) => Math.max(0.5, Math.min(3.5, Number((s * ratio).toFixed(3)))));
      }
    }).then((fn) => {
      unlistenPinch = fn;
    });

    return () => {
      el.removeEventListener("wheel", onWheel);
      el.removeEventListener("gesturestart", blockGesture);
      el.removeEventListener("gesturechange", blockGesture);
      if (unlistenPinch) unlistenPinch();
    };
  }, [loading, error]);

  if (loading) {
    return <div className="text-xs text-neutral-400 text-center py-12">Loading PDF...</div>;
  }
  if (error) {
    return <div className="text-xs text-red-400 text-center py-12">{error}</div>;
  }

  return (
    <div ref={containerRef} className="flex flex-col items-center gap-3 min-h-full">
      <div className="sticky top-0 z-10 flex items-center gap-2 px-3 py-1.5 rounded-lg bg-[#252526]/95 border border-[#3a3a3d] text-xs text-neutral-200 shadow-lg">
        <button
          onClick={() => setPageNum((p) => Math.max(1, p - 1))}
          disabled={pageNum <= 1}
          className="p-1 rounded hover:bg-[#323235] disabled:opacity-35 cursor-pointer"
          title="Previous Page"
        >
          <ChevronLeft className="w-3.5 h-3.5" />
        </button>
        <span className="font-mono text-[11px] flex items-center gap-1">
          Page
          <input
            type="text"
            inputMode="numeric"
            value={pageDraft}
            onChange={(e) => setPageDraft(e.target.value)}
            onBlur={() => {
              const parsed = parseInt(pageDraft, 10);
              if (Number.isFinite(parsed) && parsed >= 1 && parsed <= numPages) {
                setPageNum(parsed);
              } else {
                setPageDraft(String(pageNum));
              }
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                const parsed = parseInt(pageDraft, 10);
                if (Number.isFinite(parsed) && parsed >= 1 && parsed <= numPages) {
                  setPageNum(parsed);
                } else {
                  setPageDraft(String(pageNum));
                }
                (e.target as HTMLInputElement).blur();
              }
            }}
            className="w-10 h-5 px-1 text-center rounded bg-[#181818] border border-[#3a3a3d] text-neutral-100 outline-none focus:border-[#2563eb]"
          />
          / {numPages}
        </span>
        <button
          onClick={() => setPageNum((p) => Math.min(numPages, p + 1))}
          disabled={pageNum >= numPages}
          className="p-1 rounded hover:bg-[#323235] disabled:opacity-35 cursor-pointer"
          title="Next Page"
        >
          <ChevronRight className="w-3.5 h-3.5" />
        </button>
        <div className="w-px h-4 bg-[#3a3a3d] mx-1" />
        <button
          onClick={() => setScale((s) => Math.max(0.5, Number((s - 0.25).toFixed(2))))}
          className="p-1 rounded hover:bg-[#323235] cursor-pointer"
          title="Zoom Out"
        >
          <ZoomOut className="w-3.5 h-3.5" />
        </button>
        <span className="font-mono text-[11px] w-11 text-center">{Math.round(scale * 100)}%</span>
        <button
          onClick={() => setScale((s) => Math.min(3, Number((s + 0.25).toFixed(2))))}
          className="p-1 rounded hover:bg-[#323235] cursor-pointer"
          title="Zoom In"
        >
          <ZoomIn className="w-3.5 h-3.5" />
        </button>
      </div>
      <div className="rounded-lg overflow-hidden shadow-2xl border border-[#2e2e2e] bg-white">
        <canvas ref={canvasRef} className="block" />
      </div>
    </div>
  );
}
