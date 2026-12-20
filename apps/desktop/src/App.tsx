import React, {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  BarChart3,
  ChevronDown,
  ChevronUp,
  ClipboardPaste,
  Columns2,
  Copy,
  Cpu,
  Download,
  Eye,
  EyeOff,
  FileText,
  Folder,
  FolderPlus,
  GitBranch,
  HardDrive,
  Home,
  LayoutGrid,
  List,
  Monitor,
  PanelRight,
  Pencil,
  Pin,
  Plus,
  QrCode,
  Radio,
  Redo2,
  Scissors,
  Search,
  Send,
  Smartphone,
  Sparkles,
  Trash2,
  Undo2,
  Wifi,
  X,
} from "lucide-react";
import { FileTypeIcon } from "./FileIcon";
import {
  IncomingAirDropModal,
  IncomingProgressCard,
  QrWebDropModal,
  SendAirDropModal,
  type UploadedFeedItem,
} from "./AirDropModals";
import {
  ConflictResolutionModal,
  GlobalSearchModal,
  QuickPreviewModal,
} from "./PowerModals";
import { ImageConverterModal, type ImageConvertRequest } from "./ImageConverterModal";
import type {
  ArchiveReport,
  BookmarkItem,
  ConflictPolicy,
  ConvertReport,
  CopyReport,
  DirectoryListing,
  DiskSpaceInfo,
  EngineInfo,
  FileEntry,
  FolderSummary,
  GitRepoStatus,
  LocalNetworkInfo,
  PeerEvent,
  PeerInfo,
  SystemLocations,
  TransferOffer,
  TransferProgress,
  TransferSummary,
  UserConfig,
  WebDropEvent,
  WebDropInfo,
} from "./types";

const LazyBatchRenameModal = lazy(() =>
  import("./ToolsModals").then((m) => ({ default: m.BatchRenameModal })),
);
const LazyDiskUsageModal = lazy(() =>
  import("./ToolsModals").then((m) => ({ default: m.DiskUsageModal })),
);
const LazyDuplicateFinderModal = lazy(() =>
  import("./ToolsModals").then((m) => ({ default: m.DuplicateFinderModal })),
);
const LazyDiffModal = lazy(() =>
  import("./ToolsModals").then((m) => ({ default: m.DiffModal })),
);
const LazyCryptoModal = lazy(() =>
  import("./ToolsModals").then((m) => ({ default: m.CryptoModal })),
);
const LazyPixelHubModal = lazy(() => import("./PixelHubModal"));
import {
  buildBreadcrumbs,
  formatBytes,
  formatEntryType,
  formatModified,
  getParentPath,
} from "./utils";

const ROW_HEIGHT = 36;

const CONVERTIBLE_IMAGE_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "webp",
  "bmp",
  "ico",
  "gif",
  "tif",
  "tiff",
]);

const BUILTIN_VIEWER_EXTS = new Set([
  ...CONVERTIBLE_IMAGE_EXTS,
  "svg",
  "avif",
  "pdf",
  "md",
  "markdown",
  "mdx",
  "txt",
  "json",
  "toml",
  "yaml",
  "yml",
  "rs",
  "ts",
  "tsx",
  "js",
  "jsx",
  "py",
  "css",
  "html",
  "sh",
  "log",
  "csv",
  "mp4",
  "webm",
  "mov",
  "mp3",
  "wav",
  "ogg",
  "flac",
  "m4a",
]);

function getFileExt(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
}

interface ClipboardState {
  mode: "copy" | "cut";
  paths: string[];
  hasDir: boolean;
}

interface ContextMenuState {
  x: number;
  y: number;
  entry: FileEntry | null;
}

interface ModalDialogState {
  kind: "new-folder" | "rename" | "confirm-delete";
  value?: string;
  targetPath?: string;
  paths?: string[];
}

export default function App() {
  const [locations, setLocations] = useState<SystemLocations | null>(null);
  const [engineInfo, setEngineInfo] = useState<EngineInfo | null>(null);

  const [currentPath, setCurrentPath] = useState<string>("/");
  const [history, setHistory] = useState<string[]>([]);
  const [historyIdx, setHistoryIdx] = useState<number>(-1);

  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [listMs, setListMs] = useState<number>(0);
  const [loading, setLoading] = useState<boolean>(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [toastMsg, setToastMsg] = useState<string | null>(null);

  const [includeHidden, setIncludeHidden] = useState<boolean>(false);
  const [searchQuery, setSearchQuery] = useState<string>("");
  const [editingPath, setEditingPath] = useState<boolean>(false);
  const [pathDraft, setPathDraft] = useState<string>("");

  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [lastSelectedIdx, setLastSelectedIdx] = useState<number | null>(null);

  const [clipboard, setClipboard] = useState<ClipboardState | null>(null);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const [contextMenuPos, setContextMenuPos] = useState<{ x: number; y: number } | null>(null);
  const contextMenuRef = useRef<HTMLDivElement>(null);
  const [modal, setModal] = useState<ModalDialogState | null>(null);

  const [folderSummary, setFolderSummary] = useState<FolderSummary | null>(null);

  const [transferActive, setTransferActive] = useState<boolean>(false);
  const [transferLabel, setTransferLabel] = useState<string>("Copying...");
  const [transferProgress, setTransferProgress] = useState<TransferProgress | null>(null);

  const [localNet, setLocalNet] = useState<LocalNetworkInfo | null>(null);
  const [nearbyPeers, setNearbyPeers] = useState<PeerInfo[]>([]);
  const [sendTargetPeer, setSendTargetPeer] = useState<PeerInfo | null>(null);
  const [sendRespectGitignore, setSendRespectGitignore] = useState<boolean>(false);
  const [incomingOffer, setIncomingOffer] = useState<TransferOffer | null>(null);
  const [rxSenderName, setRxSenderName] = useState<string | null>(null);
  const [rxProgress, setRxProgress] = useState<TransferProgress | null>(null);
  const [rxCompleted, setRxCompleted] = useState<TransferSummary | null>(null);

  const [webDropInfo, setWebDropInfo] = useState<WebDropInfo | null>(null);
  const [webDropModalOpen, setWebDropModalOpen] = useState<boolean>(false);
  const [webDropUploads, setWebDropUploads] = useState<UploadedFeedItem[]>([]);
  const [webDropTexts, setWebDropTexts] = useState<string[]>([]);
  const [webDropRequirePin, setWebDropRequirePin] = useState<boolean>(false);

  // Phase 11 Power Features: Tabs, Split Pane, Sorting, Grid/List, Preview, Global Search, Conflicts, Inline Rename, Disk Space
  const [tabs, setTabs] = useState<Array<{ id: string; path: string }>>([{ id: "tab-1", path: "/" }]);
  const [activeTabId, setActiveTabId] = useState<string>("tab-1");
  const [splitPaneOpen, setSplitPaneOpen] = useState<boolean>(false);
  const [splitPath, setSplitPath] = useState<string>("/");
  const [splitEntries, setSplitEntries] = useState<FileEntry[]>([]);
  const [sortBy, setSortBy] = useState<"name" | "size" | "modified" | "type">("name");
  const [sortAsc, setSortAsc] = useState<boolean>(true);
  const [viewMode, setViewMode] = useState<"list" | "grid">("list");
  const [previewEntry, setPreviewEntry] = useState<FileEntry | null>(null);
  const [convertSources, setConvertSources] = useState<string[] | null>(null);
  const [batchRenameOpen, setBatchRenameOpen] = useState<boolean>(false);
  const [diskUsageOpen, setDiskUsageOpen] = useState<boolean>(false);
  const [duplicatesOpen, setDuplicatesOpen] = useState<boolean>(false);
  const [pixelHubOpen, setPixelHubOpen] = useState<boolean>(false);
  const [daemonPairedCount, setDaemonPairedCount] = useState<number>(0);
  const [pixelOnline, setPixelOnline] = useState<boolean>(false);
  const [diffPair, setDiffPair] = useState<[FileEntry, FileEntry] | null>(null);
  const [cryptoModal, setCryptoModal] = useState<{
    mode: "encrypt" | "decrypt";
    entry: FileEntry;
  } | null>(null);
  const [gitStatus, setGitStatus] = useState<GitRepoStatus | null>(null);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[]>([]);
  const [dragOverPath, setDragOverPath] = useState<string | null>(null);
  const configLoadedRef = useRef<boolean>(false);
  const [globalSearchOpen, setGlobalSearchOpen] = useState<boolean>(false);
  const [pendingConflicts, setPendingConflicts] = useState<{
    conflicts: string[];
    respectGitignore: boolean;
  } | null>(null);
  const [inlineRenamePath, setInlineRenamePath] = useState<string | null>(null);
  const [inlineRenameDraft, setInlineRenameDraft] = useState<string>("");
  const [diskSpaceInfo, setDiskSpaceInfo] = useState<DiskSpaceInfo | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState<boolean>(false);
  const [itemZoom, setItemZoom] = useState<number>(1);
  const previewEntryRef = useRef<FileEntry | null>(null);
  previewEntryRef.current = previewEntry;
  const [marqueeBox, setMarqueeBox] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);
  const justFinishedMarqueeRef = useRef<boolean>(false);

  const parentRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const pathInputRef = useRef<HTMLInputElement>(null);
  const currentPathRef = useRef<string>(currentPath);
  const includeHiddenRef = useRef<boolean>(includeHidden);

  currentPathRef.current = currentPath;
  includeHiddenRef.current = includeHidden;

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    setTimeout(() => {
      setToastMsg((prev) => (prev === msg ? null : prev));
    }, 3500);
  }, []);

  const loadDirectory = useCallback(
    async (
      targetPath: string,
      hiddenFlag: boolean,
      pushHistory: boolean,
      preserveScroll = false,
    ) => {
      const savedScrollTop = preserveScroll ? (parentRef.current?.scrollTop ?? 0) : 0;
      if (!preserveScroll) {
        setLoading(true);
        setFolderSummary(null);
      }
      setErrorMsg(null);
      try {
        const listing = await invoke<DirectoryListing>("list_directory", {
          path: targetPath,
          includeHidden: hiddenFlag,
        });
        setCurrentPath(listing.path);
        setEntries(listing.entries);
        setListMs(listing.elapsed_ms);
        setTabs((prev) =>
          prev.map((t) => (t.id === activeTabId ? { ...t, path: listing.path } : t)),
        );
        void invoke<DiskSpaceInfo>("get_disk_space", { path: listing.path })
          .then(setDiskSpaceInfo)
          .catch(() => {});
        void invoke<GitRepoStatus | null>("get_git_status", { path: listing.path })
          .then(setGitStatus)
          .catch(() => setGitStatus(null));

        if (!preserveScroll) {
          setSelectedPaths(new Set());
          setLastSelectedIdx(null);
          setSearchQuery("");
        } else if (parentRef.current) {
          requestAnimationFrame(() => {
            if (parentRef.current) parentRef.current.scrollTop = savedScrollTop;
          });
        }

        if (pushHistory) {
          setHistory((prev) => {
            const next = prev.slice(0, historyIdx + 1);
            if (next[next.length - 1] !== listing.path) {
              next.push(listing.path);
            }
            setHistoryIdx(next.length - 1);
            return next;
          });
        }
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setLoading(false);
      }
    },
    [historyIdx],
  );

  // Poll mounted drives & USB/MTP phones every 4s so hot-plugged devices appear live.
  useEffect(() => {
    const timer = window.setInterval(async () => {
      try {
        const fresh = await invoke<SystemLocations>("get_system_locations");
        setLocations((prev) => {
          if (!prev) return fresh;
          const prevKey = prev.drives.map((d) => `${d.path}|${d.name}`).join(";");
          const nextKey = fresh.drives.map((d) => `${d.path}|${d.name}`).join(";");
          return prevKey === nextKey ? prev : fresh;
        });
      } catch {
        // Ignore transient mount read errors.
      }
    }, 4000);
    return () => window.clearInterval(timer);
  }, []);

  // Initial bootstrap: fetch OS locations, engine info, and open Home (or root).
  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const [locs, info, netInfo, peers, cliStartPath, userCfg] = await Promise.all([
          invoke<SystemLocations>("get_system_locations"),
          invoke<EngineInfo>("get_engine_info"),
          invoke<LocalNetworkInfo>("get_local_network_info").catch(() => null),
          invoke<PeerInfo[]>("get_nearby_peers").catch(() => []),
          invoke<string | null>("get_initial_path").catch(() => null),
          invoke<UserConfig>("load_user_config").catch(() => null),
        ]);
        if (!active) return;
        setLocations(locs);
        setEngineInfo(info);
        if (netInfo) setLocalNet(netInfo);
        setNearbyPeers(peers);
        let initialHidden = false;
        if (userCfg) {
          setBookmarks(userCfg.bookmarks ?? []);
          if (userCfg.view_mode === "grid" || userCfg.view_mode === "list") {
            setViewMode(userCfg.view_mode);
          }
          initialHidden = Boolean(userCfg.include_hidden);
          setIncludeHidden(initialHidden);
          if (["name", "size", "modified", "type"].includes(userCfg.sort_by)) {
            setSortBy(userCfg.sort_by);
          }
          setSortAsc(Boolean(userCfg.sort_asc));
        }
        configLoadedRef.current = true;
        const startPath = cliStartPath ?? locs.home ?? locs.root;
        setTabs([{ id: "tab-1", path: startPath }]);
        setSplitPath(startPath);
        setHistory([startPath]);
        setHistoryIdx(0);
        await loadDirectory(startPath, initialHidden, false);
        // Re-fetch local network info shortly after async setup binds the QUIC port.
        setTimeout(() => {
          void invoke<LocalNetworkInfo>("get_local_network_info")
            .then((n) => {
              if (active && n.quic_port > 0) setLocalNet(n);
            })
            .catch(() => {});
          void invoke<PeerInfo[]>("get_nearby_peers")
            .then((p) => {
              if (active) setNearbyPeers(p);
            })
            .catch(() => {});
        }, 800);
      } catch (err) {
        if (active) setErrorMsg(String(err));
      }
    })();
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Persist bookmarks & UI preferences automatically whenever changed.
  useEffect(() => {
    if (!configLoadedRef.current) return;
    const cfg: UserConfig = {
      bookmarks,
      view_mode: viewMode,
      include_hidden: includeHidden,
      sort_by: sortBy,
      sort_asc: sortAsc,
    };
    void invoke("save_user_config", { config: cfg }).catch(() => {});
  }, [bookmarks, includeHidden, sortAsc, sortBy, viewMode]);

  // Lightweight 3s poll of local fastfsd daemon health (<0.5ms loopback) to show live Pixel 9 status in sidebar.
  useEffect(() => {
    const poll = () => {
      void invoke<{
        paired_count: number;
        bt_connected: boolean;
        latest_telemetry: { last_updated_unix_secs: number } | null;
      } | null>("get_ecosystem_health")
        .then((h) => {
          if (!h) return;
          setDaemonPairedCount(h.paired_count);
          const now = Math.floor(Date.now() / 1000);
          const recent =
            h.latest_telemetry !== null && now - h.latest_telemetry.last_updated_unix_secs < 120;
          setPixelOnline(Boolean(h.bt_connected || recent));
        })
        .catch(() => {});
    };
    poll();
    const id = setInterval(poll, 3000);
    return () => clearInterval(id);
  }, []);

  const transferActiveRef = useRef(false);
  useEffect(() => {
    transferActiveRef.current = transferProgress !== null;
  }, [transferProgress]);

  // Watch active directory whenever currentPath changes (skip FUSE/GVFS MTP mounts).
  useEffect(() => {
    if (!currentPath || currentPath.includes("/gvfs/")) return;
    void invoke("watch_directory", { path: currentPath }).catch(() => {
      // Non-fatal if a virtual/permission-restricted path cannot be watched.
    });
  }, [currentPath]);

  // Listen to debounced `"fs-changed"` events and auto-refresh preserving scroll position.
  // Paused during active copy/move transfers to avoid flooding WebKitGTK on 100k-file batches.
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    void listen<string>("fs-changed", (event) => {
      if (transferActiveRef.current) return;
      if (event.payload === currentPathRef.current) {
        void loadDirectory(currentPathRef.current, includeHiddenRef.current, false, true);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [loadDirectory]);

  // Listen to AirDrop peer discovery, incoming offers, receiver progress, and completions.
  useEffect(() => {
    const cleanups: Array<() => void> = [];
    void listen<PeerEvent>("airdrop-peer-event", (event) => {
      const payload = event.payload;
      if ("Found" in payload) {
        const peer = payload.Found;
        setNearbyPeers((prev) => {
          const next = prev.filter((p) => p.device_id !== peer.device_id);
          next.push(peer);
          next.sort((a, b) => a.device_name.localeCompare(b.device_name));
          return next;
        });
      } else if ("Removed" in payload) {
        const removedId = payload.Removed.device_id;
        setNearbyPeers((prev) => prev.filter((p) => p.device_id !== removedId));
      }
    }).then((fn) => cleanups.push(fn));

    void listen<TransferOffer>("airdrop-incoming", (event) => {
      setIncomingOffer(event.payload);
    }).then((fn) => cleanups.push(fn));

    void listen<TransferProgress>("airdrop-rx-progress", (event) => {
      setRxProgress(event.payload);
    }).then((fn) => cleanups.push(fn));

    void listen<TransferSummary>("airdrop-rx-complete", (event) => {
      setRxCompleted(event.payload);
      setRxProgress(null);
      showToast(
        `Received ${event.payload.files_transferred.toLocaleString()} item(s) via AirDrop`,
      );
    }).then((fn) => cleanups.push(fn));

    void listen<WebDropEvent>("webdrop-event", (event) => {
      const payload = event.payload;
      if ("FileUploaded" in payload) {
        const { file_name, bytes_written } = payload.FileUploaded;
        setWebDropUploads((prev) => [{ file_name, bytes_written }, ...prev]);
        showToast(`Phone uploaded "${file_name}"`);
      } else if ("TextReceived" in payload) {
        const txt = payload.TextReceived.text;
        setWebDropTexts((prev) => [txt, ...prev]);
        showToast("Received text snippet from phone");
      }
    }).then((fn) => cleanups.push(fn));

    return () => {
      for (const fn of cleanups) fn();
    };
  }, [showToast]);

  // Prevent browser/WebKitGTK from zooming the whole app on touchpad two-finger pinch,
  // and route pinch / Ctrl+Wheel to folder/file item zoom when no viewer modal is open.
  useEffect(() => {
    const preventAppZoom = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        if (!previewEntryRef.current) {
          const factor = e.deltaY < 0 ? 1.06 : 0.94;
          setItemZoom((z) => Math.max(0.75, Math.min(1.75, Number((z * factor).toFixed(3)))));
        }
      }
    };
    const preventGesture = (e: Event) => {
      e.preventDefault();
    };
    window.addEventListener("wheel", preventAppZoom, { passive: false });
    window.addEventListener("gesturestart", preventGesture, { passive: false });
    window.addEventListener("gesturechange", preventGesture, { passive: false });

    let unlistenPinch: (() => void) | null = null;
    void listen<number>("native-pinch-zoom", (event) => {
      if (previewEntryRef.current) return;
      const ratio = event.payload;
      if (Number.isFinite(ratio) && ratio > 0) {
        setItemZoom((z) => Math.max(0.75, Math.min(1.75, Number((z * ratio).toFixed(3)))));
      }
    }).then((fn) => {
      unlistenPinch = fn;
    });

    return () => {
      window.removeEventListener("wheel", preventAppZoom);
      window.removeEventListener("gesturestart", preventGesture);
      window.removeEventListener("gesturechange", preventGesture);
      if (unlistenPinch) unlistenPinch();
    };
  }, []);

  // Close context menu on any outside click or window resize.
  useEffect(() => {
    const close = () => setContextMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("resize", close);
    };
  }, []);

  // Keep right-click context menu inside viewport bounds (flip upward/left near edges).
  useLayoutEffect(() => {
    if (!contextMenu) {
      setContextMenuPos(null);
      return;
    }
    const el = contextMenuRef.current;
    const margin = 8;
    const menuWidth = el?.offsetWidth ?? 224;
    const menuHeight = el?.offsetHeight ?? 320;
    const vw = window.innerWidth;
    const vh = window.innerHeight;

    let x = contextMenu.x;
    let y = contextMenu.y;

    if (y + menuHeight > vh - margin) {
      y = contextMenu.y - menuHeight;
    }
    if (x + menuWidth > vw - margin) {
      x = contextMenu.x - menuWidth;
    }

    x = Math.max(margin, Math.min(x, vw - menuWidth - margin));
    y = Math.max(margin, Math.min(y, vh - menuHeight - margin));
    setContextMenuPos({ x, y });
  }, [contextMenu, nearbyPeers.length, clipboard]);

  const navigateTo = useCallback(
    (targetPath: string) => {
      void loadDirectory(targetPath, includeHidden, true);
    },
    [includeHidden, loadDirectory],
  );

  const canGoBack = historyIdx > 0;
  const canGoForward = historyIdx >= 0 && historyIdx < history.length - 1;
  const parentPath = getParentPath(currentPath);

  const goBack = useCallback(() => {
    if (!canGoBack) return;
    const nextIdx = historyIdx - 1;
    setHistoryIdx(nextIdx);
    void loadDirectory(history[nextIdx], includeHidden, false);
  }, [canGoBack, history, historyIdx, includeHidden, loadDirectory]);

  const goForward = useCallback(() => {
    if (!canGoForward) return;
    const nextIdx = historyIdx + 1;
    setHistoryIdx(nextIdx);
    void loadDirectory(history[nextIdx], includeHidden, false);
  }, [canGoForward, history, historyIdx, includeHidden, loadDirectory]);

  const goUp = useCallback(() => {
    if (parentPath) navigateTo(parentPath);
  }, [navigateTo, parentPath]);

  const toggleHidden = useCallback(() => {
    const next = !includeHidden;
    setIncludeHidden(next);
    void loadDirectory(currentPath, next, false);
  }, [currentPath, includeHidden, loadDirectory]);

  const filteredEntries = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const base = q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : [...entries];
    const dirFactor = sortAsc ? 1 : -1;
    base.sort((a, b) => {
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
      let cmp = 0;
      if (sortBy === "size") {
        cmp = a.size_bytes - b.size_bytes;
      } else if (sortBy === "modified") {
        cmp = (a.modified_unix_secs ?? 0) - (b.modified_unix_secs ?? 0);
      } else if (sortBy === "type") {
        cmp = formatEntryType(a).localeCompare(formatEntryType(b));
      } else {
        cmp = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
      }
      return cmp * dirFactor;
    });
    return base;
  }, [entries, searchQuery, sortAsc, sortBy]);

  const selectedEntries = useMemo(
    () => filteredEntries.filter((e) => selectedPaths.has(e.path)),
    [filteredEntries, selectedPaths],
  );

  const selectedImagePaths = useMemo(
    () =>
      selectedEntries
        .filter((e) => !e.is_dir && CONVERTIBLE_IMAGE_EXTS.has(getFileExt(e.name)))
        .map((e) => e.path),
    [selectedEntries],
  );

  const handleStartConvertImages = useCallback(
    async (req: ImageConvertRequest) => {
      if (!convertSources || convertSources.length === 0) return;
      const sources = convertSources;
      setConvertSources(null);
      setTransferActive(true);
      setTransferLabel(
        `Converting ${sources.length} image(s) to ${req.targetFormat.toUpperCase()}...`,
      );
      setTransferProgress(null);

      const channel = new Channel<TransferProgress>();
      channel.onmessage = (progress) => {
        setTransferProgress(progress);
      };

      const outputDir = req.useSubfolder ? `${currentPath.replace(/\/+$/, "")}/converted` : null;

      try {
        const report = await invoke<ConvertReport>("convert_images", {
          sources,
          targetFormat: req.targetFormat,
          quality: req.quality,
          maxWidth: req.maxWidth,
          maxHeight: req.maxHeight,
          outputDir,
          overwrite: req.overwrite,
          onProgress: channel,
        });
        if (report.cancelled) {
          showToast(`Conversion cancelled (${report.converted} completed)`);
        } else if (report.failed > 0) {
          showToast(
            `Converted ${report.converted} image(s), ${report.failed} failed (${report.elapsed_ms.toFixed(0)} ms)`,
          );
        } else {
          let savings = "";
          if (report.total_input_bytes > 0 && report.total_output_bytes > 0) {
            const pct = Math.round(
              ((report.total_output_bytes - report.total_input_bytes) / report.total_input_bytes) *
                100,
            );
            const sign = pct > 0 ? "+" : "";
            savings = ` • ${formatBytes(report.total_input_bytes)} → ${formatBytes(report.total_output_bytes)} (${sign}${pct}%)`;
          }
          showToast(
            `Converted ${report.converted} image(s) to ${req.targetFormat.toUpperCase()} in ${report.elapsed_ms.toFixed(0)} ms${savings}`,
          );
        }
        await loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setTransferActive(false);
        setTransferProgress(null);
      }
    },
    [convertSources, currentPath, includeHidden, loadDirectory, showToast],
  );

  const handleMergeImagesToPdf = useCallback(
    async (sources: string[]) => {
      if (sources.length === 0) return;
      const outPath = `${currentPath.replace(/\/+$/, "")}/merged.pdf`;
      try {
        const report = await invoke<ConvertReport>("merge_images_to_pdf", {
          sources,
          outputPath: outPath,
          quality: 88,
        });
        showToast(
          `Created ${report.converted}-page PDF (${formatBytes(report.total_output_bytes)}) in ${report.elapsed_ms.toFixed(0)} ms`,
        );
        await loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [currentPath, includeHidden, loadDirectory, showToast],
  );

  const handlePinFolder = useCallback(
    (folderPath: string, name: string) => {
      setBookmarks((prev) => {
        if (prev.some((b) => b.path === folderPath)) return prev;
        return [...prev, { name, path: folderPath }];
      });
      showToast(`Pinned "${name}" to sidebar`);
    },
    [showToast],
  );

  const handleUnpinBookmark = useCallback((folderPath: string) => {
    setBookmarks((prev) => prev.filter((b) => b.path !== folderPath));
  }, []);

  const handleCompressZip = useCallback(
    async (sources: string[]) => {
      if (sources.length === 0) return;
      const firstName =
        sources[0].split("/").filter(Boolean).pop()?.replace(/\.[^.]+$/, "") || "archive";
      const outZip =
        sources.length === 1
          ? `${currentPath.replace(/\/+$/, "")}/${firstName}.zip`
          : `${currentPath.replace(/\/+$/, "")}/archive.zip`;
      try {
        const rep = await invoke<ArchiveReport>("compress_items_zip", {
          sources,
          outputZip: outZip,
        });
        showToast(
          `Compressed ${rep.files_processed} file(s) (${formatBytes(rep.total_bytes)}) in ${rep.elapsed_ms.toFixed(0)} ms`,
        );
        await loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [currentPath, includeHidden, loadDirectory, showToast],
  );

  const handleExtractArchive = useCallback(
    async (archivePath: string) => {
      try {
        const rep = await invoke<ArchiveReport>("extract_archive_here", {
          archivePath,
          destDir: currentPath,
        });
        showToast(
          `Extracted ${rep.files_processed} file(s) (${formatBytes(rep.total_bytes)}) in ${rep.elapsed_ms.toFixed(0)} ms`,
        );
        await loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [currentPath, includeHidden, loadDirectory, showToast],
  );

  const handleOpenTerminal = useCallback(
    (targetPath: string) => {
      void invoke("open_terminal_here", { path: targetPath }).catch((err) =>
        setErrorMsg(String(err)),
      );
    },
    [],
  );

  const handleOpenVsCode = useCallback(
    (targetPath: string) => {
      void invoke("open_in_vscode", { path: targetPath }).catch((err) => setErrorMsg(String(err)));
    },
    [],
  );

  const handleDropOnTarget = useCallback(
    async (destDir: string, e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setDragOverPath(null);
      const raw = e.dataTransfer.getData("application/x-fastfs-paths");
      if (!raw) return;
      let draggedPaths: string[] = [];
      try {
        draggedPaths = JSON.parse(raw) as string[];
      } catch {
        return;
      }
      const valid = draggedPaths.filter((p) => p !== destDir && !destDir.startsWith(`${p}/`));
      if (valid.length === 0) return;

      const isCopy = e.altKey || e.ctrlKey;
      setTransferActive(true);
      setTransferLabel(
        isCopy ? `Copying ${valid.length} item(s)...` : `Moving ${valid.length} item(s)...`,
      );
      setTransferProgress(null);

      const channel = new Channel<TransferProgress>();
      channel.onmessage = (p) => setTransferProgress(p);

      try {
        if (isCopy) {
          await invoke<CopyReport>("copy_items", {
            sources: valid,
            destDir,
            respectGitignore: false,
            conflictPolicy: "keep_both",
            onProgress: channel,
          });
          showToast(`Copied ${valid.length} item(s)`);
        } else {
          await invoke<CopyReport>("move_items", {
            sources: valid,
            destDir,
            onProgress: channel,
          });
          showToast(`Moved ${valid.length} item(s)`);
        }
        await loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setTransferActive(false);
        setTransferProgress(null);
      }
    },
    [currentPath, includeHidden, loadDirectory, showToast],
  );

  const handleCopySelection = useCallback(
    (mode: "copy" | "cut") => {
      if (selectedEntries.length === 0) return;
      setClipboard({
        mode,
        paths: selectedEntries.map((e) => e.path),
        hasDir: selectedEntries.some((e) => e.is_dir),
      });
      showToast(
        `${mode === "copy" ? "Copied" : "Cut"} ${selectedEntries.length} item${selectedEntries.length === 1 ? "" : "s"}`,
      );
    },
    [selectedEntries, showToast],
  );

  const executePaste = useCallback(
    async (respectGitignore: boolean, conflictPolicy: ConflictPolicy, targetDir?: string) => {
      if (!clipboard || clipboard.paths.length === 0 || transferActive) return;

      const destDir = targetDir ?? currentPath;
      const isMove = clipboard.mode === "cut";
      setTransferActive(true);
      setTransferLabel(
        isMove
          ? `Moving ${clipboard.paths.length} item(s)...`
          : respectGitignore
            ? `Copying (respecting .gitignore)...`
            : `Copying ${clipboard.paths.length} item(s)...`,
      );
      setTransferProgress(null);

      const channel = new Channel<TransferProgress>();
      channel.onmessage = (msg) => {
        setTransferProgress(msg);
      };

      try {
        const report = isMove
          ? await invoke<CopyReport>("move_items", {
              sources: clipboard.paths,
              destDir,
              onProgress: channel,
            })
          : await invoke<CopyReport>("copy_items", {
              sources: clipboard.paths,
              destDir,
              respectGitignore,
              conflictPolicy,
              onProgress: channel,
            });

        if (isMove && !report.cancelled) {
          setClipboard(null);
        }

        if (report.cancelled) {
          showToast(`Transfer cancelled (${report.files_copied} files copied)`);
        } else {
          showToast(
            `${isMove ? "Moved" : "Copied"} ${report.files_copied.toLocaleString()} item(s) in ${report.elapsed_ms.toFixed(1)} ms`,
          );
        }
        void loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setTransferActive(false);
        setTransferProgress(null);
      }
    },
    [clipboard, currentPath, includeHidden, loadDirectory, showToast, transferActive],
  );

  const handlePaste = useCallback(
    async (respectGitignore: boolean) => {
      if (!clipboard || clipboard.paths.length === 0 || transferActive) return;
      if (clipboard.mode === "copy") {
        try {
          const conflicts = await invoke<string[]>("check_conflicts", {
            sources: clipboard.paths,
            destDir: currentPath,
          });
          if (conflicts.length > 0) {
            setPendingConflicts({ conflicts, respectGitignore });
            return;
          }
        } catch {
          // Proceed normally if conflict check fails.
        }
      }
      await executePaste(respectGitignore, "overwrite");
    },
    [clipboard, currentPath, executePaste, transferActive],
  );

  const handleCancelTransfer = useCallback(async () => {
    try {
      await invoke<boolean>("cancel_transfer");
    } catch (err) {
      setErrorMsg(String(err));
    }
  }, []);

  const handleSendToPeer = useCallback(
    async (peer: PeerInfo, respectGitignore: boolean) => {
      if (selectedEntries.length === 0 || transferActive) return;
      setSendTargetPeer(null);
      setTransferActive(true);
      setTransferLabel(`Sending to ${peer.device_name}...`);
      setTransferProgress(null);

      const channel = new Channel<TransferProgress>();
      channel.onmessage = (msg) => setTransferProgress(msg);

      try {
        const summary = await invoke<TransferSummary>("send_via_airdrop", {
          peerIp: peer.ip_addr,
          peerPort: peer.port,
          paths: selectedEntries.map((e) => e.path),
          respectGitignore,
          onProgress: channel,
        });
        if (summary.cancelled) {
          showToast(`AirDrop to ${peer.device_name} cancelled`);
        } else {
          showToast(
            `Sent ${summary.files_transferred.toLocaleString()} file(s) to ${peer.device_name} in ${summary.elapsed_ms.toFixed(0)} ms (${summary.throughput_mb_s.toFixed(1)} MB/s)`,
          );
        }
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        setTransferActive(false);
        setTransferProgress(null);
      }
    },
    [selectedEntries, showToast, transferActive],
  );

  const handleRespondIncoming = useCallback(
    async (accept: boolean) => {
      if (!incomingOffer) return;
      const offer = incomingOffer;
      setIncomingOffer(null);
      if (accept) {
        setRxSenderName(offer.sender_name);
        setRxProgress(null);
        setRxCompleted(null);
      }
      try {
        await invoke("respond_incoming_transfer", {
          transferId: offer.transfer_id,
          accept,
        });
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [incomingOffer],
  );

  const handleOpenWebDrop = useCallback(
    async (pathsOverride?: string[], pinOverride?: boolean) => {
      const paths = pathsOverride ?? selectedEntries.map((e) => e.path);
      const requirePin = pinOverride ?? webDropRequirePin;
      try {
        const info = await invoke<WebDropInfo>("start_web_drop", {
          sharedPaths: paths,
          requirePin,
          currentDir: currentPath || null,
        });
        setWebDropInfo(info);
        setWebDropModalOpen(true);
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [selectedEntries, webDropRequirePin, currentPath],
  );

  const handleUndo = useCallback(async () => {
    try {
      const msg = await invoke<string>("undo_last_action");
      showToast(msg);
      void loadDirectory(currentPath, includeHidden, false, true);
    } catch (err) {
      showToast(String(err));
    }
  }, [currentPath, includeHidden, loadDirectory, showToast]);

  const handleRedo = useCallback(async () => {
    try {
      const msg = await invoke<string>("redo_last_action");
      showToast(msg);
      void loadDirectory(currentPath, includeHidden, false, true);
    } catch (err) {
      showToast(String(err));
    }
  }, [currentPath, includeHidden, loadDirectory, showToast]);

  const loadSplitDirectory = useCallback(
    async (target: string) => {
      try {
        const listing = await invoke<DirectoryListing>("list_directory", {
          path: target,
          includeHidden,
        });
        setSplitPath(listing.path);
        setSplitEntries(listing.entries);
      } catch (err) {
        setErrorMsg(String(err));
      }
    },
    [includeHidden],
  );

  useEffect(() => {
    if (splitPaneOpen) {
      void loadSplitDirectory(splitPath || currentPath);
    }
  }, [splitPaneOpen, splitPath, currentPath, loadSplitDirectory]);

  const handleToggleSort = useCallback(
    (col: "name" | "size" | "modified" | "type") => {
      if (sortBy === col) {
        setSortAsc((prev) => !prev);
      } else {
        setSortBy(col);
        setSortAsc(true);
      }
    },
    [sortBy],
  );

  const handleNewTab = useCallback(() => {
    const id = `tab-${Date.now()}`;
    setTabs((prev) => [...prev, { id, path: currentPath }]);
    setActiveTabId(id);
  }, [currentPath]);

  const handleCloseTab = useCallback(
    (id: string) => {
      setTabs((prev) => {
        if (prev.length <= 1) return prev;
        const idx = prev.findIndex((t) => t.id === id);
        const next = prev.filter((t) => t.id !== id);
        if (activeTabId === id) {
          const fallback = next[Math.max(0, idx - 1)];
          setActiveTabId(fallback.id);
          void loadDirectory(fallback.path, includeHidden, false);
        }
        return next;
      });
    },
    [activeTabId, includeHidden, loadDirectory],
  );

  const handleInlineRenameSubmit = useCallback(async () => {
    if (!inlineRenamePath || !inlineRenameDraft.trim()) {
      setInlineRenamePath(null);
      return;
    }
    try {
      await invoke<string>("rename_item", {
        path: inlineRenamePath,
        newName: inlineRenameDraft.trim(),
      });
      showToast(`Renamed to "${inlineRenameDraft.trim()}"`);
      setInlineRenamePath(null);
      void loadDirectory(currentPath, includeHidden, false, true);
    } catch (err) {
      setErrorMsg(String(err));
      setInlineRenamePath(null);
    }
  }, [currentPath, includeHidden, inlineRenameDraft, inlineRenamePath, loadDirectory, showToast]);

  const handleStopWebDrop = useCallback(async () => {
    try {
      await invoke("stop_web_drop");
      setWebDropInfo(null);
      setWebDropModalOpen(false);
      setWebDropUploads([]);
      showToast("QR Web Drop stopped");
    } catch (err) {
      setErrorMsg(String(err));
    }
  }, [showToast]);

  const handleTrashSelected = useCallback(async () => {
    if (selectedEntries.length === 0) return;
    try {
      const count = await invoke<number>("trash_items", {
        paths: selectedEntries.map((e) => e.path),
      });
      showToast(`Moved ${count} item(s) to Trash`);
      setSelectedPaths(new Set());
      void loadDirectory(currentPath, includeHidden, false, true);
    } catch (err) {
      setErrorMsg(String(err));
    }
  }, [currentPath, includeHidden, loadDirectory, selectedEntries, showToast]);

  const handleOpenPermanentDelete = useCallback(() => {
    if (selectedEntries.length === 0) return;
    setModal({
      kind: "confirm-delete",
      paths: selectedEntries.map((e) => e.path),
    });
  }, [selectedEntries]);

  const handleOpenNewFolder = useCallback(() => {
    setModal({ kind: "new-folder", value: "New Folder" });
  }, []);

  const handleOpenRename = useCallback(
    (entry?: FileEntry) => {
      const target = entry ?? (selectedEntries.length === 1 ? selectedEntries[0] : null);
      if (!target) return;
      if (viewMode === "list") {
        setInlineRenamePath(target.path);
        setInlineRenameDraft(target.name);
      } else {
        setModal({ kind: "rename", value: target.name, targetPath: target.path });
      }
    },
    [selectedEntries, viewMode],
  );

  const handleModalSubmit = useCallback(
    async (e: React.FormEvent) => {
      e.preventDefault();
      if (!modal) return;
      try {
        if (modal.kind === "new-folder" && modal.value?.trim()) {
          await invoke<string>("create_folder", {
            parentDir: currentPath,
            folderName: modal.value.trim(),
          });
          showToast(`Created folder "${modal.value.trim()}"`);
        } else if (modal.kind === "rename" && modal.targetPath && modal.value?.trim()) {
          await invoke<string>("rename_item", {
            path: modal.targetPath,
            newName: modal.value.trim(),
          });
          showToast(`Renamed to "${modal.value.trim()}"`);
        } else if (modal.kind === "confirm-delete" && modal.paths && modal.paths.length > 0) {
          const count = await invoke<number>("delete_items_permanent", { paths: modal.paths });
          setSelectedPaths(new Set());
          showToast(`Permanently deleted ${count} item(s)`);
        }
        setModal(null);
        void loadDirectory(currentPath, includeHidden, false, true);
      } catch (err) {
        setErrorMsg(String(err));
        setModal(null);
      }
    },
    [currentPath, includeHidden, loadDirectory, modal, showToast],
  );

  const rowHeight = Math.round(ROW_HEIGHT * itemZoom);

  const rowVirtualizer = useVirtualizer({
    count: filteredEntries.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => rowHeight,
    overscan: 15,
  });

  useEffect(() => {
    rowVirtualizer.measure();
  }, [rowHeight, rowVirtualizer]);

  const virtualItems = rowVirtualizer.getVirtualItems();

  const handleRowClick = useCallback(
    (index: number, entry: FileEntry, e: React.MouseEvent) => {
      if (justFinishedMarqueeRef.current) return;
      if (e.shiftKey && lastSelectedIdx !== null) {
        const start = Math.min(lastSelectedIdx, index);
        const end = Math.max(lastSelectedIdx, index);
        const next = new Set(selectedPaths);
        for (let i = start; i <= end; i++) {
          const item = filteredEntries[i];
          if (item) next.add(item.path);
        }
        setSelectedPaths(next);
      } else if (e.ctrlKey || e.metaKey) {
        const next = new Set(selectedPaths);
        if (next.has(entry.path)) {
          next.delete(entry.path);
        } else {
          next.add(entry.path);
        }
        setSelectedPaths(next);
        setLastSelectedIdx(index);
      } else {
        setSelectedPaths(new Set([entry.path]));
        setLastSelectedIdx(index);
      }
    },
    [filteredEntries, lastSelectedIdx, selectedPaths],
  );

  const handleContainerMouseDown = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      if (e.button !== 0) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest("input, button, textarea, a, [data-selected='true']")) return;
      const container = parentRef.current;
      if (!container) return;

      const rect = container.getBoundingClientRect();
      const startClientX = e.clientX;
      const startClientY = e.clientY;
      const startX = e.clientX - rect.left + container.scrollLeft;
      const startY = e.clientY - rect.top + container.scrollTop;
      const additive = e.ctrlKey || e.metaKey;
      const baseSelection = additive ? new Set(selectedPaths) : new Set<string>();
      let dragging = false;

      const onMouseMove = (moveEvent: MouseEvent) => {
        const dx = moveEvent.clientX - startClientX;
        const dy = moveEvent.clientY - startClientY;
        if (!dragging && Math.hypot(dx, dy) < 5) return;
        dragging = true;
        moveEvent.preventDefault();

        const curRect = container.getBoundingClientRect();
        const curX = Math.max(
          0,
          Math.min(
            container.scrollWidth,
            moveEvent.clientX - curRect.left + container.scrollLeft,
          ),
        );
        const curY = Math.max(
          0,
          Math.min(
            container.scrollHeight,
            moveEvent.clientY - curRect.top + container.scrollTop,
          ),
        );

        const left = Math.min(startX, curX);
        const top = Math.min(startY, curY);
        const width = Math.abs(curX - startX);
        const height = Math.abs(curY - startY);
        setMarqueeBox({ left, top, width, height });

        const next = new Set<string>(baseSelection);
        if (viewMode === "list") {
          const bottom = top + height;
          const firstIdx = Math.max(0, Math.floor(top / rowHeight));
          const lastIdx = Math.min(filteredEntries.length - 1, Math.floor(bottom / rowHeight));
          for (let i = firstIdx; i <= lastIdx; i++) {
            const item = filteredEntries[i];
            if (item) next.add(item.path);
          }
        } else {
          const vpLeft = curRect.left + left - container.scrollLeft;
          const vpTop = curRect.top + top - container.scrollTop;
          const vpRight = vpLeft + width;
          const vpBottom = vpTop + height;
          const cards = container.querySelectorAll<HTMLElement>("[data-entry-idx]");
          cards.forEach((card) => {
            const c = card.getBoundingClientRect();
            const intersects =
              c.left <= vpRight && c.right >= vpLeft && c.top <= vpBottom && c.bottom >= vpTop;
            if (intersects) {
              const idx = Number(card.dataset.entryIdx);
              const item = filteredEntries[idx];
              if (item) next.add(item.path);
            }
          });
        }
        setSelectedPaths(next);
      };

      const onMouseUp = () => {
        window.removeEventListener("mousemove", onMouseMove);
        window.removeEventListener("mouseup", onMouseUp);
        if (dragging) {
          setMarqueeBox(null);
          justFinishedMarqueeRef.current = true;
          setTimeout(() => {
            justFinishedMarqueeRef.current = false;
          }, 0);
        }
      };

      window.addEventListener("mousemove", onMouseMove);
      window.addEventListener("mouseup", onMouseUp);
    },
    [filteredEntries, rowHeight, selectedPaths, viewMode],
  );

  const handleRowContextMenu = useCallback(
    (index: number, entry: FileEntry, e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (!selectedPaths.has(entry.path)) {
        setSelectedPaths(new Set([entry.path]));
        setLastSelectedIdx(index);
      }
      setContextMenu({ x: e.clientX, y: e.clientY, entry });
    },
    [selectedPaths],
  );

  const handleRowDoubleClick = useCallback(
    (entry: FileEntry) => {
      if (entry.is_dir) {
        navigateTo(entry.path);
      } else if (entry.name.endsWith(".fastfs.enc")) {
        setCryptoModal({ mode: "decrypt", entry });
      } else if (BUILTIN_VIEWER_EXTS.has(getFileExt(entry.name))) {
        setPreviewEntry(entry);
      } else {
        void invoke("open_file_default", { path: entry.path }).catch((err) =>
          setErrorMsg(String(err)),
        );
      }
    },
    [navigateTo],
  );

  // Global keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        modal ||
        previewEntry ||
        convertSources ||
        batchRenameOpen ||
        diskUsageOpen ||
        duplicatesOpen ||
        globalSearchOpen ||
        webDropModalOpen ||
        sendTargetPeer ||
        incomingOffer ||
        pendingConflicts
      ) {
        if (e.key === "Escape") {
          setModal(null);
          setPreviewEntry(null);
          setConvertSources(null);
          setBatchRenameOpen(false);
          setDiskUsageOpen(false);
          setDuplicatesOpen(false);
          setGlobalSearchOpen(false);
          setWebDropModalOpen(false);
          setSendTargetPeer(null);
          setPendingConflicts(null);
        }
        return;
      }

      const target = e.target as HTMLElement | null;
      const inInput =
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.isContentEditable;

      if ((e.ctrlKey || e.metaKey) && (e.key === "=" || e.key === "+")) {
        e.preventDefault();
        setItemZoom((z) => Math.min(1.75, Number((z + 0.1).toFixed(2))));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "-") {
        e.preventDefault();
        setItemZoom((z) => Math.max(0.75, Number((z - 0.1).toFixed(2))));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "0") {
        e.preventDefault();
        setItemZoom(1);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "l") {
        e.preventDefault();
        setPathDraft(currentPath);
        setEditingPath(true);
        setTimeout(() => pathInputRef.current?.select(), 0);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if (e.altKey && e.key === "ArrowLeft") {
        e.preventDefault();
        goBack();
        return;
      }
      if (e.altKey && e.key === "ArrowRight") {
        e.preventDefault();
        goForward();
        return;
      }
      if (e.altKey && e.key === "ArrowUp") {
        e.preventDefault();
        goUp();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setGlobalSearchOpen(true);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "t") {
        e.preventDefault();
        handleNewTab();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "w") {
        if (tabs.length > 1) {
          e.preventDefault();
          handleCloseTab(activeTabId);
        }
        return;
      }
      if (e.key === "F3") {
        e.preventDefault();
        setSplitPaneOpen((prev) => !prev);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "i") {
        e.preventDefault();
        setInspectorOpen((prev) => !prev);
        return;
      }

      if (inInput) return;

      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "z") {
        e.preventDefault();
        void handleRedo();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        void handleUndo();
      } else if (e.key === " " && selectedEntries.length === 1 && !selectedEntries[0].is_dir) {
        e.preventDefault();
        setPreviewEntry(selectedEntries[0]);
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "n") {
        e.preventDefault();
        handleOpenNewFolder();
      } else if (e.key === "F2") {
        e.preventDefault();
        handleOpenRename();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") {
        e.preventDefault();
        handleCopySelection("copy");
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "x") {
        e.preventDefault();
        handleCopySelection("cut");
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") {
        e.preventDefault();
        void handlePaste(false);
      } else if (e.key === "Delete" && e.shiftKey) {
        e.preventDefault();
        handleOpenPermanentDelete();
      } else if (e.key === "Delete") {
        e.preventDefault();
        void handleTrashSelected();
      } else if (e.key === "Backspace") {
        e.preventDefault();
        goUp();
      } else if (e.key === "Escape" && searchQuery) {
        e.preventDefault();
        setSearchQuery("");
      } else if (e.key === "Enter" && selectedPaths.size === 1) {
        const onlyPath = Array.from(selectedPaths)[0];
        const found = filteredEntries.find((item) => item.path === onlyPath);
        if (found?.is_dir) {
          e.preventDefault();
          navigateTo(found.path);
        }
      } else if (
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        e.key.length === 1 &&
        e.key !== " "
      ) {
        // Type-to-search: typing anywhere in the file list immediately starts filtering.
        e.preventDefault();
        setSearchQuery((prev) => prev + e.key);
        searchInputRef.current?.focus();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    currentPath,
    filteredEntries,
    goBack,
    goForward,
    goUp,
    handleCopySelection,
    handleOpenNewFolder,
    handleOpenPermanentDelete,
    handleOpenRename,
    handlePaste,
    handleTrashSelected,
    modal,
    previewEntry,
    convertSources,
    batchRenameOpen,
    diskUsageOpen,
    duplicatesOpen,
    globalSearchOpen,
    webDropModalOpen,
    sendTargetPeer,
    incomingOffer,
    pendingConflicts,
    navigateTo,
    selectedPaths,
  ]);

  const stats = useMemo(() => {
    let folders = 0;
    let files = 0;
    let selectedBytes = 0;
    for (const item of filteredEntries) {
      if (item.is_dir) folders++;
      else files++;
      if (selectedPaths.has(item.path) && !item.is_dir) {
        selectedBytes += item.size_bytes;
      }
    }
    return { folders, files, selectedBytes };
  }, [filteredEntries, selectedPaths]);

  const breadcrumbs = useMemo(() => buildBreadcrumbs(currentPath), [currentPath]);

  const quickItems = useMemo(() => {
    if (!locations) return [];
    const items: Array<{ label: string; path: string; icon: React.ReactNode }> = [];
    if (locations.home)
      items.push({ label: "Home", path: locations.home, icon: <Home className="w-4 h-4" /> });
    if (locations.desktop)
      items.push({
        label: "Desktop",
        path: locations.desktop,
        icon: <Monitor className="w-4 h-4" />,
      });
    if (locations.documents)
      items.push({
        label: "Documents",
        path: locations.documents,
        icon: <FileText className="w-4 h-4" />,
      });
    if (locations.downloads)
      items.push({
        label: "Downloads",
        path: locations.downloads,
        icon: <Download className="w-4 h-4" />,
      });
    items.push({
      label: "Root (/)",
      path: locations.root,
      icon: <HardDrive className="w-4 h-4" />,
    });
    return items;
  }, [locations]);

  const transferPct = useMemo(() => {
    if (!transferProgress || transferProgress.total_bytes === 0) return 0;
    return Math.min(100, (transferProgress.bytes_copied / transferProgress.total_bytes) * 100);
  }, [transferProgress]);

  const transferMbPerSec = useMemo(() => {
    if (!transferProgress || transferProgress.elapsed_ms <= 0) return 0;
    return transferProgress.bytes_copied / 1_000_000 / (transferProgress.elapsed_ms / 1000);
  }, [transferProgress]);

  return (
    <div className="flex h-screen w-screen bg-[#1e1e1e] text-[#e4e4e7] select-none relative">
      {/* Left Sidebar */}
      <aside className="w-56 shrink-0 border-r border-[#2e2e2e] bg-[#181818] flex flex-col justify-between">
        <div className="p-2.5 space-y-5 overflow-y-auto">
          <div className="flex items-center gap-2 px-2 pt-1">
            <Folder className="w-4 h-4 text-[#5b9bd5] fill-[#5b9bd5]/25" />
            <span className="text-[13px] font-semibold text-neutral-100">FastFS</span>
            <span className="ml-auto text-[10px] font-mono text-neutral-500">
              v{engineInfo?.version ?? "0.1.0"}
            </span>
          </div>

          <div>
            <div className="px-2 pb-1 text-[11px] font-medium text-neutral-500">Places</div>
            <nav className="space-y-0.5">
              {quickItems.map((item) => {
                const active = currentPath === item.path;
                return (
                  <button
                    key={item.path}
                    onClick={() => navigateTo(item.path)}
                    className={`w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-md text-[13px] transition-colors cursor-pointer ${
                      active
                        ? "bg-[#2a2d34] text-white font-medium"
                        : "text-neutral-300 hover:bg-[#232323] hover:text-neutral-100"
                    }`}
                  >
                    <span className={active ? "text-[#5b9bd5]" : "text-neutral-400"}>
                      {item.icon}
                    </span>
                    <span className="truncate">{item.label}</span>
                  </button>
                );
              })}
            </nav>
          </div>

          {locations && locations.drives.length > 0 && (
            <div>
              <div className="px-2 pb-1.5 text-[11px] font-medium uppercase tracking-wider text-zinc-500">
                Mounted Drives
              </div>
              <nav className="space-y-0.5">
                {locations.drives.map((drive) => {
                  const active = currentPath === drive.path;
                  return (
                    <button
                      key={drive.path}
                      onClick={() => navigateTo(drive.path)}
                      className={`w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-md text-sm transition-colors cursor-pointer ${
                        active
                          ? "bg-zinc-800 text-sky-300 font-medium"
                          : "text-zinc-300 hover:bg-zinc-800/60 hover:text-zinc-100"
                      }`}
                    >
                      <HardDrive className="w-4 h-4 text-zinc-400 shrink-0" />
                      <span className="truncate">{drive.name}</span>
                      <span className="ml-auto text-[10px] font-mono text-zinc-500">
                        {drive.fs_type}
                      </span>
                    </button>
                  );
                })}
              </nav>
            </div>
          )}

          {/* Pinned Bookmarks */}
          {bookmarks.length > 0 && (
            <div>
              <div className="px-2 pb-1 text-[11px] font-medium text-neutral-500">Pinned</div>
              <nav className="space-y-0.5">
                {bookmarks.map((bm) => {
                  const active = currentPath === bm.path;
                  const isDrop = dragOverPath === bm.path;
                  return (
                    <div
                      key={bm.path}
                      onDragOver={(e) => {
                        e.preventDefault();
                        setDragOverPath(bm.path);
                      }}
                      onDragLeave={() => setDragOverPath(null)}
                      onDrop={(e) => void handleDropOnTarget(bm.path, e)}
                      className={`group flex items-center rounded-md transition-colors ${
                        isDrop
                          ? "ring-1 ring-[#3b82f6] bg-[#2563eb]/20"
                          : active
                            ? "bg-[#2a2d34] text-white"
                            : "text-neutral-300 hover:bg-[#222222]"
                      }`}
                    >
                      <button
                        onClick={() => navigateTo(bm.path)}
                        className="flex-1 flex items-center gap-2 px-2.5 py-1.5 text-sm text-left min-w-0 cursor-pointer"
                        title={bm.path}
                      >
                        <Pin className="w-3.5 h-3.5 text-neutral-400 shrink-0" />
                        <span className="truncate">{bm.name}</span>
                      </button>
                      <button
                        onClick={() => handleUnpinBookmark(bm.path)}
                        title="Unpin"
                        className="opacity-0 group-hover:opacity-100 p-1 mr-1 text-neutral-500 hover:text-neutral-200 cursor-pointer"
                      >
                        <X className="w-3 h-3" />
                      </button>
                    </div>
                  );
                })}
              </nav>
            </div>
          )}

          {/* Nearby Devices (LAN AirDrop) */}
          <div>
            <div className="px-2 pb-1 flex items-center justify-between text-[11px] font-medium text-neutral-500">
              <span className="flex items-center gap-1.5">
                <Radio className="w-3 h-3 text-neutral-400" />
                Network
              </span>
              <span className="font-mono text-[10px] text-neutral-500">{nearbyPeers.length}</span>
            </div>

            {localNet && localNet.quic_port > 0 && (
              <div className="mx-1 mb-2 rounded-md bg-[#222222] border border-[#2f2f2f] px-2.5 py-1.5 text-[11px] text-neutral-400 space-y-0.5">
                <div className="flex items-center gap-1.5 text-neutral-200 font-medium truncate">
                  <Wifi className="w-3 h-3 text-neutral-400 shrink-0" />
                  <span className="truncate">{localNet.device_name}</span>
                </div>
                <div className="font-mono text-[10px] text-neutral-500">
                  {localNet.ip_addr}:{localNet.quic_port}
                </div>
              </div>
            )}

            <button
              onClick={() => setPixelHubOpen(true)}
              className="w-full mb-2 text-left px-2.5 py-1.5 rounded-md bg-[#222222] hover:bg-[#2a2d34] border border-[#2f2f2f] transition-colors cursor-pointer"
            >
              <div className="flex items-center justify-between gap-1.5">
                <span className="flex items-center gap-1.5 text-xs font-medium text-neutral-200">
                  <Smartphone className="w-3.5 h-3.5 text-neutral-400" />
                  Pixel 9 Hub
                </span>
                <span
                  className={`text-[9px] font-mono px-1.5 py-0.5 rounded ${
                    pixelOnline
                      ? "bg-emerald-500/15 text-emerald-400"
                      : "bg-[#2d2d2d] text-neutral-400"
                  }`}
                >
                  {pixelOnline ? "ONLINE" : daemonPairedCount > 0 ? "PAIRED" : "READY"}
                </span>
              </div>
              <div className="text-[10px] text-neutral-500 mt-0.5">
                Bluetooth + Turbo Wi-Fi • fastfsd
              </div>
            </button>

            {nearbyPeers.length === 0 ? (
              <div className="px-2.5 py-1 text-xs text-neutral-500">No peers online</div>
            ) : (
              <nav className="space-y-1">
                {nearbyPeers.map((peer) => (
                  <button
                    key={peer.device_id}
                    onClick={() => {
                      if (selectedEntries.length === 0) {
                        showToast(`Select files first, then click ${peer.device_name} to send`);
                        return;
                      }
                      setSendRespectGitignore(false);
                      setSendTargetPeer(peer);
                    }}
                    title={
                      selectedEntries.length > 0
                        ? `Send ${selectedEntries.length} selected item(s) to ${peer.device_name}`
                        : `${peer.device_name} (${peer.ip_addr}:${peer.port})`
                    }
                    className="w-full text-left px-2.5 py-1.5 rounded-md bg-[#222222] hover:bg-[#2a2d34] border border-[#2f2f2f] transition-colors cursor-pointer"
                  >
                    <div className="flex items-center justify-between gap-1.5">
                      <span className="text-xs font-medium text-neutral-200 truncate">
                        {peer.device_name}
                      </span>
                      <span className="text-[9px] uppercase font-mono px-1 py-0.5 rounded bg-[#2d2d2d] text-neutral-400 shrink-0">
                        {peer.os_type}
                      </span>
                    </div>
                    <div className="text-[10px] font-mono text-neutral-500 truncate">
                      {peer.ip_addr}:{peer.port}
                    </div>
                  </button>
                ))}
              </nav>
            )}
          </div>
        </div>

        {/* Bottom Core Info */}
        <div className="px-3 py-2.5 border-t border-[#2e2e2e] text-[11px] text-neutral-500 flex items-center justify-between">
          <span className="flex items-center gap-1.5">
            <Cpu className="w-3.5 h-3.5 text-neutral-500" />
            <span>{engineInfo ? `${engineInfo.cpu_cores} cores` : "—"}</span>
          </span>
          <span className="font-mono text-[10px] text-neutral-400">
            {engineInfo?.copy_file_range_available ? "zero-copy" : "std-io"}
          </span>
        </div>
      </aside>

      {/* Main Content */}
      <main className="flex-1 flex flex-col min-w-0 bg-[#1e1e1e]">
        {/* Multi-Tab Bar */}
        <div className="h-9 shrink-0 border-b border-[#2e2e2e] bg-[#181818] px-2 flex items-center gap-1 overflow-x-auto">
          {tabs.map((tab) => {
            const label =
              tab.path === "/" ? "/" : (tab.path.split("/").filter(Boolean).pop() ?? tab.path);
            const isActive = tab.id === activeTabId;
            return (
              <div
                key={tab.id}
                onClick={() => {
                  setActiveTabId(tab.id);
                  void loadDirectory(tab.path, includeHidden, false);
                }}
                className={`h-7 px-2.5 rounded-md text-xs flex items-center gap-2 cursor-pointer transition-colors max-w-[180px] ${
                  isActive
                    ? "bg-[#262626] text-neutral-100 border border-[#363636]"
                    : "text-neutral-400 hover:bg-[#222222] hover:text-neutral-200"
                }`}
              >
                <Folder className="w-3 h-3 text-[#5b9bd5] shrink-0" />
                <span className="truncate">{label}</span>
                {tabs.length > 1 && (
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      handleCloseTab(tab.id);
                    }}
                    className="text-neutral-500 hover:text-neutral-200 cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                )}
              </div>
            );
          })}
          <button
            onClick={handleNewTab}
            title="New Tab (Ctrl+T)"
            className="h-6 w-6 rounded flex items-center justify-center text-neutral-400 hover:bg-[#262626] hover:text-neutral-100 cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
          <div className="ml-auto flex items-center gap-1">
            <button
              onClick={() => setGlobalSearchOpen(true)}
              title="Global Search (Ctrl+K)"
              className="h-6 px-2 rounded text-[11px] flex items-center gap-1.5 bg-[#242424] border border-[#333333] text-neutral-300 hover:bg-[#2c2c2c] cursor-pointer"
            >
              <Search className="w-3 h-3 text-neutral-400" />
              <span>Search</span>
              <span className="font-mono text-[10px] text-neutral-500">Ctrl+K</span>
            </button>
            <button
              onClick={() => void handleUndo()}
              title="Undo (Ctrl+Z)"
              className="h-6 px-1.5 rounded text-neutral-400 hover:bg-[#262626] hover:text-neutral-100 cursor-pointer"
            >
              <Undo2 className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => void handleRedo()}
              title="Redo (Ctrl+Shift+Z)"
              className="h-6 px-1.5 rounded text-neutral-400 hover:bg-[#262626] hover:text-neutral-100 cursor-pointer"
            >
              <Redo2 className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => setViewMode((v) => (v === "list" ? "grid" : "list"))}
              title="Toggle List / Grid View"
              className="h-6 px-1.5 rounded text-neutral-400 hover:bg-[#262626] hover:text-neutral-100 cursor-pointer"
            >
              {viewMode === "list" ? (
                <LayoutGrid className="w-3.5 h-3.5" />
              ) : (
                <List className="w-3.5 h-3.5" />
              )}
            </button>
            <button
              onClick={() => setSplitPaneOpen((s) => !s)}
              title="Toggle Split Pane (F3)"
              className={`h-6 px-1.5 rounded cursor-pointer transition-colors ${
                splitPaneOpen
                  ? "bg-[#2a2d34] text-white"
                  : "text-neutral-400 hover:bg-[#262626] hover:text-neutral-100"
              }`}
            >
              <Columns2 className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => setInspectorOpen((v) => !v)}
              title="Toggle Inspector Panel (Ctrl+I)"
              className={`h-6 px-1.5 rounded cursor-pointer transition-colors ${
                inspectorOpen
                  ? "bg-[#2a2d34] text-white"
                  : "text-neutral-400 hover:bg-[#262626] hover:text-neutral-100"
              }`}
            >
              <PanelRight className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {/* Top Navigation & Action Bar */}
        <header className="h-11 shrink-0 border-b border-[#2e2e2e] bg-[#222222] px-2.5 flex items-center gap-1.5 min-w-0">
          <div className="flex items-center gap-0.5 shrink-0">
            <button
              onClick={goBack}
              disabled={!canGoBack}
              title="Back (Alt+Left)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <ArrowLeft className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={goForward}
              disabled={!canGoForward}
              title="Forward (Alt+Right)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <ArrowRight className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={goUp}
              disabled={!parentPath}
              title="Up Parent (Alt+Up)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <ArrowUp className="w-3.5 h-3.5" />
            </button>
          </div>

          {/* Breadcrumb / Editable Path Bar */}
          <div className="flex-1 min-w-[140px] flex items-center bg-[#1a1a1a] border border-[#333333] focus-within:border-[#4b5563] rounded-md px-2 h-7">
            {editingPath ? (
              <form
                className="flex-1 flex items-center gap-1"
                onSubmit={(e) => {
                  e.preventDefault();
                  setEditingPath(false);
                  if (pathDraft.trim()) navigateTo(pathDraft.trim());
                }}
              >
                <input
                  ref={pathInputRef}
                  type="text"
                  value={pathDraft}
                  onChange={(e) => setPathDraft(e.target.value)}
                  onBlur={() => setEditingPath(false)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") setEditingPath(false);
                  }}
                  className="w-full bg-transparent text-xs font-mono text-neutral-100 outline-none"
                  autoFocus
                />
              </form>
            ) : (
              <div className="flex-1 flex items-center gap-0.5 overflow-x-auto no-scrollbar">
                {breadcrumbs.map((seg, idx) => (
                  <React.Fragment key={seg.path}>
                    {idx > 0 && <span className="text-neutral-600 text-xs px-0.5">/</span>}
                    <button
                      onClick={() => navigateTo(seg.path)}
                      className={`px-1.5 py-0.5 rounded text-xs whitespace-nowrap cursor-pointer ${
                        idx === breadcrumbs.length - 1
                          ? "text-neutral-100 font-medium"
                          : "text-neutral-400 hover:bg-[#2a2a2a] hover:text-neutral-200"
                      }`}
                    >
                      {seg.label}
                    </button>
                  </React.Fragment>
                ))}
              </div>
            )}
            <button
              onClick={() => {
                setPathDraft(currentPath);
                setEditingPath(true);
                setTimeout(() => pathInputRef.current?.select(), 0);
              }}
              title="Edit path (Ctrl+L)"
              className="p-1 rounded text-neutral-500 hover:text-neutral-200 hover:bg-[#2a2a2a] cursor-pointer shrink-0"
            >
              <Pencil className="w-3 h-3" />
            </button>
          </div>

          {/* File Actions */}
          <div className="flex items-center gap-0.5 shrink-0">
            <button
              onClick={handleOpenNewFolder}
              title="New Folder (Ctrl+Shift+N)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] cursor-pointer"
            >
              <FolderPlus className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => handleCopySelection("copy")}
              disabled={selectedEntries.length === 0}
              title="Copy (Ctrl+C)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <Copy className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => handleCopySelection("cut")}
              disabled={selectedEntries.length === 0}
              title="Cut (Ctrl+X)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <Scissors className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => void handlePaste(false)}
              disabled={!clipboard || transferActive}
              title="Paste (Ctrl+V)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] disabled:opacity-25 cursor-pointer"
            >
              <ClipboardPaste className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => void handleTrashSelected()}
              disabled={selectedEntries.length === 0}
              title="Move to Trash (Delete)"
              className="p-1.5 rounded text-neutral-300 hover:bg-[#2e2e2e] hover:text-red-400 disabled:opacity-25 cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5" />
            </button>
          </div>

          <div className="w-px h-4 bg-[#333333] shrink-0" />

          {/* Share Controls (AirDrop + QR Drop) */}
          <div className="flex items-center gap-1 shrink-0">
            <button
              onClick={() => {
                if (nearbyPeers.length === 0) {
                  showToast("No nearby devices found on LAN yet");
                  return;
                }
                setSendRespectGitignore(false);
                setSendTargetPeer(nearbyPeers[0]);
              }}
              disabled={selectedEntries.length === 0 || transferActive}
              title="Send selected via LAN AirDrop"
              className="h-7 px-2.5 rounded-md text-xs font-medium flex items-center gap-1.5 bg-[#2a2a2a] border border-[#3a3a3a] text-neutral-200 hover:bg-[#333333] disabled:opacity-35 cursor-pointer"
            >
              <Send className="w-3.5 h-3.5" />
              <span className="hidden lg:inline">AirDrop</span>
            </button>
            <button
              onClick={() => void handleOpenWebDrop()}
              title="Phone / QR Web Drop"
              className={`h-7 px-2.5 rounded-md text-xs font-medium flex items-center gap-1.5 border cursor-pointer ${
                webDropInfo
                  ? "bg-[#2563eb] border-[#2563eb] text-white"
                  : "bg-[#2a2a2a] border-[#3a3a3a] text-neutral-200 hover:bg-[#333333]"
              }`}
            >
              <QrCode className="w-3.5 h-3.5" />
              <span className="hidden lg:inline">QR Drop</span>
            </button>
            <button
              onClick={() => setPixelHubOpen(true)}
              title="Pixel 9 / Android Continuity Hub"
              className="h-7 px-2.5 rounded-md text-xs font-medium flex items-center gap-1.5 border transition-colors cursor-pointer bg-[#2a2a2a] border-[#3a3a3a] text-neutral-200 hover:bg-[#333333]"
            >
              <Smartphone className="w-3.5 h-3.5" />
              <span className="hidden lg:inline">Pixel 9</span>
            </button>
          </div>

          {/* Type-to-Search Filter Box */}
          <div className="w-36 xl:w-44 shrink-0 flex items-center gap-1.5 bg-[#1a1a1a] border border-[#333333] focus-within:border-[#4b5563] rounded-md px-2 h-7">
            <Search className="w-3.5 h-3.5 text-neutral-500 shrink-0" />
            <input
              ref={searchInputRef}
              type="text"
              placeholder="Filter..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setSearchQuery("");
                  searchInputRef.current?.blur();
                } else if (e.key === "Enter" && filteredEntries.length > 0) {
                  e.preventDefault();
                  const top = filteredEntries[0];
                  searchInputRef.current?.blur();
                  if (top.is_dir) {
                    navigateTo(top.path);
                  } else {
                    setSelectedPaths(new Set([top.path]));
                    void invoke("open_file_default", { path: top.path });
                  }
                }
              }}
              className="w-full bg-transparent text-xs text-neutral-100 placeholder-neutral-500 outline-none"
            />
            {searchQuery && (
              <button
                onClick={() => setSearchQuery("")}
                className="text-neutral-500 hover:text-neutral-200 cursor-pointer"
              >
                <X className="w-3 h-3" />
              </button>
            )}
          </div>

          {/* Hidden + Analyze */}
          <div className="flex items-center gap-1 shrink-0">
            <button
              onClick={toggleHidden}
              title={includeHidden ? "Hide dotfiles" : "Show hidden files"}
              className={`h-7 w-7 rounded-md flex items-center justify-center border cursor-pointer ${
                includeHidden
                  ? "bg-[#2a2d34] border-[#3f4450] text-white"
                  : "bg-[#2a2a2a] border-[#3a3a3a] text-neutral-400 hover:text-neutral-200"
              }`}
            >
              {includeHidden ? <Eye className="w-3.5 h-3.5" /> : <EyeOff className="w-3.5 h-3.5" />}
            </button>
            <button
              onClick={() => setDiskUsageOpen(true)}
              title="Disk Usage Analyzer"
              className="h-7 px-2 rounded-md text-xs flex items-center gap-1 bg-[#2a2a2a] border border-[#3a3a3a] text-neutral-300 hover:bg-[#333333] cursor-pointer"
            >
              <BarChart3 className="w-3.5 h-3.5" />
              <span className="hidden xl:inline">Usage</span>
            </button>
            <button
              onClick={() => setDuplicatesOpen(true)}
              title="Find Duplicate Files"
              className="h-7 px-2 rounded-md text-xs flex items-center gap-1 bg-[#2a2a2a] border border-[#3a3a3a] text-neutral-300 hover:bg-[#333333] cursor-pointer"
            >
              <Copy className="w-3.5 h-3.5" />
              <span className="hidden 2xl:inline">Dupes</span>
            </button>
          </div>
        </header>

        {/* Optional Folder Analysis Pill / Toast / Error Banner */}
        {(folderSummary || errorMsg || toastMsg) && (
          <div className="px-3 py-1.5 border-b border-zinc-800/80 bg-[#121216] flex items-center gap-3 text-xs">
            {folderSummary && (
              <div className="flex items-center gap-2 text-zinc-200">
                <span className="px-1.5 py-0.5 rounded bg-sky-500/15 text-sky-300 font-medium">
                  Parallel Scan
                </span>
                <span>
                  {folderSummary.total_files.toLocaleString()} files,{" "}
                  {folderSummary.total_dirs.toLocaleString()} dirs
                </span>
                <span className="text-zinc-500">|</span>
                <span className="font-mono text-zinc-100">
                  {formatBytes(folderSummary.total_bytes)}
                </span>
                <span className="text-zinc-500">|</span>
                <span className="font-mono text-emerald-400">
                  {folderSummary.elapsed_ms.toFixed(2)} ms
                </span>
                <button
                  onClick={() => setFolderSummary(null)}
                  className="ml-1 text-zinc-500 hover:text-zinc-200 cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
            {toastMsg && <span className="text-emerald-400">{toastMsg}</span>}
            {errorMsg && (
              <div className="text-rose-400 flex items-center gap-2">
                <span>Error: {errorMsg}</span>
                <button
                  onClick={() => setErrorMsg(null)}
                  className="text-zinc-400 hover:text-zinc-200 cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
          </div>
        )}

        {/* Fixed Sortable Table Header (List View) */}
        {viewMode === "list" && (
          <div className="grid grid-cols-[minmax(0,1fr)_110px_150px_90px] items-center h-8 px-4 border-b border-[#2e2e2e] bg-[#1b1b1b] text-[11px] font-medium text-neutral-400 shrink-0">
            <button
              onClick={() => handleToggleSort("name")}
              className="flex items-center gap-1 hover:text-zinc-200 cursor-pointer text-left"
            >
              <span>Name</span>
              {sortBy === "name" &&
                (sortAsc ? <ChevronUp className="w-3 h-3" /> : <ChevronDown className="w-3 h-3" />)}
            </button>
            <button
              onClick={() => handleToggleSort("size")}
              className="flex items-center justify-end gap-1 pr-4 hover:text-zinc-200 cursor-pointer"
            >
              <span>Size</span>
              {sortBy === "size" &&
                (sortAsc ? <ChevronUp className="w-3 h-3" /> : <ChevronDown className="w-3 h-3" />)}
            </button>
            <button
              onClick={() => handleToggleSort("modified")}
              className="flex items-center gap-1 hover:text-zinc-200 cursor-pointer text-left"
            >
              <span>Modified</span>
              {sortBy === "modified" &&
                (sortAsc ? <ChevronUp className="w-3 h-3" /> : <ChevronDown className="w-3 h-3" />)}
            </button>
            <button
              onClick={() => handleToggleSort("type")}
              className="flex items-center gap-1 hover:text-zinc-200 cursor-pointer text-left"
            >
              <span>Type</span>
              {sortBy === "type" &&
                (sortAsc ? <ChevronUp className="w-3 h-3" /> : <ChevronDown className="w-3 h-3" />)}
            </button>
          </div>
        )}

        {/* Explorer Pane(s): Primary + Optional Split Pane */}
        <div className="flex-1 flex min-h-0 overflow-hidden">
          <div
            ref={parentRef}
            onMouseDown={handleContainerMouseDown}
            onContextMenu={(e) => {
              e.preventDefault();
              setContextMenu({ x: e.clientX, y: e.clientY, entry: null });
            }}
            className="flex-1 overflow-y-auto relative bg-[#1e1e1e] select-none"
          >
            {marqueeBox && (
              <div
                style={{
                  left: marqueeBox.left,
                  top: marqueeBox.top,
                  width: marqueeBox.width,
                  height: marqueeBox.height,
                }}
                className="absolute z-30 pointer-events-none rounded-sm border border-[#3b82f6] bg-[#2563eb]/15"
              />
            )}
            {loading && entries.length === 0 ? (
              <div className="h-full flex items-center justify-center text-sm text-zinc-500">
                Loading directory...
              </div>
            ) : filteredEntries.length === 0 ? (
              <div className="h-full flex items-center justify-center text-sm text-zinc-500">
                {searchQuery ? "No matching items" : "Empty folder"}
              </div>
            ) : viewMode === "grid" ? (
              <div
                style={{
                  gridTemplateColumns: `repeat(auto-fill, minmax(${Math.round(136 * itemZoom)}px, 1fr))`,
                }}
                className="p-3 grid gap-2.5"
              >
                {filteredEntries.map((entry, idx) => {
                  const isSelected = selectedPaths.has(entry.path);
                  const ext = getFileExt(entry.name);
                  const isThumb =
                    !entry.is_dir &&
                    (CONVERTIBLE_IMAGE_EXTS.has(ext) || ext === "svg" || ext === "avif");
                  const thumbH = Math.round(96 * itemZoom);
                  return (
                    <div
                      key={entry.path}
                      data-entry-idx={idx}
                      data-selected={isSelected ? "true" : undefined}
                      draggable={isSelected}
                      onDragStart={(e) => {
                        const paths = isSelected ? Array.from(selectedPaths) : [entry.path];
                        e.dataTransfer.setData("application/x-fastfs-paths", JSON.stringify(paths));
                        e.dataTransfer.effectAllowed = "copyMove";
                      }}
                      onDragOver={
                        entry.is_dir
                          ? (e) => {
                              e.preventDefault();
                              setDragOverPath(entry.path);
                            }
                          : undefined
                      }
                      onDragLeave={entry.is_dir ? () => setDragOverPath(null) : undefined}
                      onDrop={
                        entry.is_dir ? (e) => void handleDropOnTarget(entry.path, e) : undefined
                      }
                      onClick={(e) => handleRowClick(idx, entry, e)}
                      onDoubleClick={() => handleRowDoubleClick(entry)}
                      onContextMenu={(e) => handleRowContextMenu(idx, entry, e)}
                      className={`p-2.5 rounded-lg border flex flex-col items-center gap-2 text-center cursor-default transition-colors ${
                        dragOverPath === entry.path
                          ? "ring-2 ring-[#3b82f6] bg-[#2563eb]/25 border-[#3b82f6] text-white"
                          : isSelected
                            ? "bg-[#2563eb]/20 border-[#2563eb]/60 text-neutral-100"
                            : "bg-[#252526] border-[#333336] hover:bg-[#2d2d30] text-neutral-200"
                      }`}
                    >
                      {isThumb ? (
                        <div
                          style={{ height: `${thumbH}px` }}
                          className="w-full rounded bg-[#181818] overflow-hidden flex items-center justify-center"
                        >
                          <img
                            src={convertFileSrc(entry.path)}
                            alt={entry.name}
                            loading="lazy"
                            decoding="async"
                            className="w-full h-full object-cover"
                            draggable={false}
                          />
                        </div>
                      ) : (
                        <div
                          style={{ height: `${thumbH}px` }}
                          className="w-full flex items-center justify-center"
                        >
                          <FileTypeIcon entry={entry} className="w-10 h-10" />
                        </div>
                      )}
                      <span
                        style={{ fontSize: `${Math.round(12 * Math.min(itemZoom, 1.3))}px` }}
                        className="truncate w-full"
                        title={entry.name}
                      >
                        {entry.name}
                      </span>
                      <span className="text-[10px] font-mono text-neutral-500">
                        {entry.is_dir ? "Folder" : formatBytes(entry.size_bytes)}
                      </span>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div
                style={{
                  height: `${rowVirtualizer.getTotalSize()}px`,
                  width: "100%",
                  position: "relative",
                }}
              >
                {virtualItems.map((vRow) => {
                  const entry = filteredEntries[vRow.index];
                  if (!entry) return null;
                  const isSelected = selectedPaths.has(entry.path);
                  const isCut = clipboard?.mode === "cut" && clipboard.paths.includes(entry.path);
                  const isRenaming = inlineRenamePath === entry.path;
                  return (
                    <div
                      key={entry.path}
                      data-selected={isSelected ? "true" : undefined}
                      draggable={isSelected}
                      onDragStart={(e) => {
                        const paths = isSelected ? Array.from(selectedPaths) : [entry.path];
                        e.dataTransfer.setData("application/x-fastfs-paths", JSON.stringify(paths));
                        e.dataTransfer.effectAllowed = "copyMove";
                      }}
                      onDragOver={
                        entry.is_dir
                          ? (e) => {
                              e.preventDefault();
                              setDragOverPath(entry.path);
                            }
                          : undefined
                      }
                      onDragLeave={entry.is_dir ? () => setDragOverPath(null) : undefined}
                      onDrop={
                        entry.is_dir ? (e) => void handleDropOnTarget(entry.path, e) : undefined
                      }
                      onClick={(e) => handleRowClick(vRow.index, entry, e)}
                      onDoubleClick={() => handleRowDoubleClick(entry)}
                      onContextMenu={(e) => handleRowContextMenu(vRow.index, entry, e)}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        height: `${vRow.size}px`,
                        transform: `translateY(${vRow.start}px)`,
                        fontSize: `${Math.round(13 * Math.min(itemZoom, 1.35))}px`,
                      }}
                      className={`grid grid-cols-[minmax(0,1fr)_110px_150px_90px] items-center px-4 border-b border-[#262626] cursor-default ${
                        dragOverPath === entry.path
                          ? "ring-1 ring-inset ring-[#3b82f6] bg-[#2563eb]/30 text-white"
                          : isSelected
                            ? "bg-[#2563eb]/25 text-white"
                            : "hover:bg-[#252526] text-neutral-200"
                      } ${isCut ? "opacity-50" : ""}`}
                    >
                      <div className="flex items-center gap-2.5 min-w-0 pr-3">
                        <FileTypeIcon entry={entry} className="w-4 h-4 shrink-0" />
                        {isRenaming ? (
                          <input
                            type="text"
                            value={inlineRenameDraft}
                            onChange={(e) => setInlineRenameDraft(e.target.value)}
                            onBlur={() => void handleInlineRenameSubmit()}
                            onKeyDown={(e) => {
                              e.stopPropagation();
                              if (e.key === "Enter") void handleInlineRenameSubmit();
                              if (e.key === "Escape") setInlineRenamePath(null);
                            }}
                            autoFocus
                            className="flex-1 bg-[#09090b] border border-sky-500 rounded px-1.5 py-0.5 text-xs text-zinc-100 outline-none"
                          />
                        ) : (
                          <>
                            <span
                              className={`truncate ${entry.is_hidden ? "opacity-60" : ""}`}
                              title={entry.name}
                            >
                              {entry.name}
                            </span>
                            {gitStatus?.statuses[entry.path] && (
                              <span
                                title={`Git status: ${gitStatus.statuses[entry.path]}`}
                                className={`ml-1.5 px-1 rounded text-[10px] font-mono shrink-0 ${
                                  gitStatus.statuses[entry.path] === "U"
                                    ? "bg-emerald-500/15 text-emerald-400"
                                    : gitStatus.statuses[entry.path] === "A"
                                      ? "bg-blue-500/15 text-blue-400"
                                      : "bg-amber-500/15 text-amber-400"
                                }`}
                              >
                                {gitStatus.statuses[entry.path]}
                              </span>
                            )}
                          </>
                        )}
                      </div>
                      <div className="text-right pr-4 font-mono text-xs text-zinc-400">
                        {entry.is_dir ? "—" : formatBytes(entry.size_bytes)}
                      </div>
                      <div className="font-mono text-xs text-zinc-400">
                        {formatModified(entry.modified_unix_secs)}
                      </div>
                      <div className="text-xs text-zinc-500 truncate">{formatEntryType(entry)}</div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* Optional Split Pane (F3) */}
          {splitPaneOpen && (
            <div className="w-1/2 border-l border-zinc-800 flex flex-col bg-[#0b0b0e]">
              <div className="h-8 px-3 border-b border-zinc-800 bg-[#0d0d10] flex items-center gap-2 text-xs">
                <button
                  onClick={() => {
                    const p = getParentPath(splitPath);
                    if (p) void loadSplitDirectory(p);
                  }}
                  className="p-1 rounded text-zinc-400 hover:bg-zinc-800 cursor-pointer"
                  title="Up Parent"
                >
                  <ArrowUp className="w-3.5 h-3.5" />
                </button>
                <span className="font-mono text-[11px] text-zinc-300 truncate flex-1">
                  {splitPath}
                </span>
                {clipboard && (
                  <button
                    onClick={() => void executePaste(false, "overwrite", splitPath)}
                    className="px-2 py-0.5 rounded bg-emerald-600/20 border border-emerald-500/40 text-emerald-300 text-[11px] hover:bg-emerald-600/30 cursor-pointer"
                  >
                    Paste Here
                  </button>
                )}
              </div>
              <div className="flex-1 overflow-y-auto divide-y divide-zinc-900/70">
                {splitEntries.map((entry) => (
                  <div
                    key={entry.path}
                    onDoubleClick={() => {
                      if (entry.is_dir) void loadSplitDirectory(entry.path);
                      else void invoke("open_file_default", { path: entry.path });
                    }}
                    className="h-8 px-3 flex items-center justify-between text-xs text-zinc-200 hover:bg-[#18181b] cursor-default"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <FileTypeIcon entry={entry} className="w-3.5 h-3.5 shrink-0" />
                      <span className="truncate">{entry.name}</span>
                    </div>
                    <span className="font-mono text-[11px] text-zinc-500 shrink-0">
                      {entry.is_dir ? "—" : formatBytes(entry.size_bytes)}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* Optional Right Inspector Panel (Ctrl+I) */}
          {inspectorOpen && (
            <aside className="w-64 shrink-0 border-l border-zinc-800/80 bg-[#0c0c10] p-4 flex flex-col gap-4 overflow-y-auto">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500 flex items-center gap-1.5">
                  <Sparkles className="w-3.5 h-3.5 text-sky-400" />
                  Inspector
                </span>
                <button
                  onClick={() => setInspectorOpen(false)}
                  className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
              {selectedEntries.length === 1 ? (
                <>
                  <div className="rounded-xl bg-[#141419] border border-zinc-800/90 p-5 flex flex-col items-center gap-2.5 text-center">
                    <FileTypeIcon entry={selectedEntries[0]} className="w-12 h-12" />
                    <div className="text-xs font-semibold text-zinc-100 break-all">
                      {selectedEntries[0].name}
                    </div>
                    <span className="px-2 py-0.5 rounded-full text-[10px] font-mono bg-zinc-800 text-sky-300">
                      {formatEntryType(selectedEntries[0])}
                    </span>
                  </div>
                  <div className="space-y-2 text-xs">
                    <div className="flex justify-between">
                      <span className="text-zinc-500">Size</span>
                      <span className="font-mono text-zinc-200">
                        {selectedEntries[0].is_dir
                          ? "Folder"
                          : formatBytes(selectedEntries[0].size_bytes)}
                      </span>
                    </div>
                    <div className="flex justify-between">
                      <span className="text-zinc-500">Modified</span>
                      <span className="font-mono text-zinc-200">
                        {formatModified(selectedEntries[0].modified_unix_secs)}
                      </span>
                    </div>
                    <div className="space-y-1 pt-1">
                      <span className="text-zinc-500">Path</span>
                      <div className="p-2 rounded-md bg-[#09090b] border border-zinc-800 font-mono text-[10px] text-zinc-400 break-all">
                        {selectedEntries[0].path}
                      </div>
                    </div>
                  </div>
                  <div className="space-y-1.5 pt-1">
                    {!selectedEntries[0].is_dir && (
                      <>
                        <button
                          onClick={() => setPreviewEntry(selectedEntries[0])}
                          className="w-full h-8 rounded-lg text-xs font-medium bg-sky-600/20 border border-sky-500/40 text-sky-300 hover:bg-sky-600/30 cursor-pointer"
                        >
                          Quick Preview (Space)
                        </button>
                        <button
                          onClick={() =>
                            void invoke("open_file_default", { path: selectedEntries[0].path })
                          }
                          className="w-full h-8 rounded-lg text-xs bg-zinc-800 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
                        >
                          Open with Default App
                        </button>
                      </>
                    )}
                    <button
                      onClick={() => void handleOpenWebDrop([selectedEntries[0].path])}
                      className="w-full h-8 rounded-lg text-xs bg-zinc-800/80 border border-zinc-700 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
                    >
                      Share via QR Code
                    </button>
                  </div>
                </>
              ) : (
                <div className="text-xs text-zinc-500 text-center py-10">
                  {selectedEntries.length === 0
                    ? "Select a file or folder to inspect details"
                    : `${selectedEntries.length} items selected (${formatBytes(stats.selectedBytes)})`}
                </div>
              )}
            </aside>
          )}
        </div>

        {/* Bottom Status Bar */}
        <footer className="h-7 shrink-0 border-t border-[#2e2e2e] bg-[#181818] px-4 flex items-center gap-4 text-[11px] text-neutral-400">
          <span>
            {filteredEntries.length.toLocaleString()} items ({stats.folders.toLocaleString()}{" "}
            folders, {stats.files.toLocaleString()} files)
          </span>
          <span className="text-neutral-700">|</span>
          <span>
            Selected: {selectedPaths.size} ({formatBytes(stats.selectedBytes)})
          </span>
          <span className="text-neutral-700">|</span>
          <span className="font-mono text-neutral-300">{listMs.toFixed(2)} ms</span>
          {diskSpaceInfo && (
            <>
              <span className="text-neutral-700">|</span>
              <span className="text-neutral-400">
                Free: {formatBytes(diskSpaceInfo.available_bytes)}
              </span>
            </>
          )}
          {gitStatus && (
            <>
              <span className="text-neutral-700">|</span>
              <span
                className="inline-flex items-center gap-1 font-mono text-neutral-300"
                title={`Git repo: ${gitStatus.repo_root}`}
              >
                <GitBranch className="w-3 h-3 text-neutral-400" />
                {gitStatus.branch}
              </span>
            </>
          )}
          <div className="ml-auto flex items-center gap-3">
            {itemZoom !== 1 && (
              <button
                onClick={() => setItemZoom(1)}
                title="Reset folder/file zoom (Ctrl+0)"
                className="px-1.5 py-0.5 rounded bg-[#252526] border border-[#3a3a3d] font-mono text-[10px] text-neutral-300 hover:bg-[#323235] cursor-pointer"
              >
                Zoom {Math.round(itemZoom * 100)}%
              </button>
            )}
            <span className="font-mono text-neutral-500">
              {virtualItems.length} rows rendered
            </span>
          </div>
        </footer>
      </main>

      {/* Right-Click Context Menu */}
      {contextMenu && (
        <div
          ref={contextMenuRef}
          style={{
            top: contextMenuPos ? contextMenuPos.y : contextMenu.y,
            left: contextMenuPos ? contextMenuPos.x : contextMenu.x,
            visibility: contextMenuPos ? "visible" : "hidden",
          }}
          className="fixed z-50 w-56 max-h-[calc(100vh-16px)] overflow-y-auto rounded-lg bg-[#252526] border border-[#3a3a3d] shadow-2xl py-1 text-xs text-neutral-200"
          onClick={(e) => e.stopPropagation()}
        >
          <button
            onClick={() => {
              setContextMenu(null);
              handleOpenNewFolder();
            }}
            className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
          >
            <span>New Folder</span>
            <span className="text-neutral-500 font-mono">Ctrl+Shift+N</span>
          </button>
          <button
            onClick={() => {
              const targetDir = contextMenu.entry?.is_dir ? contextMenu.entry.path : currentPath;
              setContextMenu(null);
              handleOpenTerminal(targetDir);
            }}
            className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
          >
            <span>Open Terminal Here</span>
          </button>
          <button
            onClick={() => {
              const target = contextMenu.entry ? contextMenu.entry.path : currentPath;
              setContextMenu(null);
              handleOpenVsCode(target);
            }}
            className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
          >
            <span>Open in VS Code</span>
          </button>
          <button
            onClick={() => {
              setContextMenu(null);
              void invoke<number>("organize_folder_by_type", { dirPath: currentPath })
                .then((n) => {
                  showToast(
                    n > 0
                      ? `Organized ${n} file(s) into Images/Videos/Documents/Archives`
                      : "Folder already organized",
                  );
                  void loadDirectory(currentPath, includeHidden, false, true);
                })
                .catch((err) => setErrorMsg(String(err)));
            }}
            className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
          >
            <span>Auto-Organize Folder by Type</span>
          </button>

          {contextMenu.entry && (
            <>
              <div className="my-1 border-t border-[#333336]" />
              {contextMenu.entry.is_dir && (
                <button
                  onClick={() => {
                    const target = contextMenu.entry;
                    setContextMenu(null);
                    if (target) handlePinFolder(target.path, target.name);
                  }}
                  className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                >
                  <span>Pin to Sidebar</span>
                </button>
              )}
              {!contextMenu.entry.is_dir && (
                <>
                  <button
                    onClick={() => {
                      const target = contextMenu.entry;
                      setContextMenu(null);
                      if (target) setPreviewEntry(target);
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                  >
                    <span>Quick View</span>
                    <span className="text-neutral-500 font-mono">Space</span>
                  </button>
                  <button
                    onClick={() => {
                      const target = contextMenu.entry;
                      setContextMenu(null);
                      if (target) {
                        void invoke("open_file_default", { path: target.path }).catch((err) =>
                          setErrorMsg(String(err)),
                        );
                      }
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                  >
                    <span>Open with Default App</span>
                  </button>
                  {(getFileExt(contextMenu.entry.name) === "zip" ||
                    getFileExt(contextMenu.entry.name) === "tar") && (
                    <button
                      onClick={() => {
                        const target = contextMenu.entry;
                        setContextMenu(null);
                        if (target) void handleExtractArchive(target.path);
                      }}
                      className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-100 cursor-pointer"
                    >
                      <span>Extract Here</span>
                    </button>
                  )}
                  {getFileExt(contextMenu.entry.name) === "apk" && (
                    <button
                      onClick={() => {
                        const target = contextMenu.entry;
                        setContextMenu(null);
                        if (!target) return;
                        void invoke<Array<{ serial: string }>>("get_android_devices")
                          .then((devs) => {
                            if (!devs.length) {
                              setErrorMsg("No Pixel / Android device connected via ADB");
                              return;
                            }
                            showToast(`Installing ${target.name} on Pixel 9...`);
                            return invoke<string>("install_apk_on_pixel", {
                              serial: devs[0].serial,
                              apkPath: target.path,
                            }).then(() => showToast(`Installed ${target.name} on Pixel 9!`));
                          })
                          .catch((err) => setErrorMsg(String(err)));
                      }}
                      className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-100 cursor-pointer"
                    >
                      <span>Install APK on Pixel 9</span>
                    </button>
                  )}
                </>
              )}
              <button
                onClick={() => {
                  const targets =
                    selectedEntries.length > 0
                      ? selectedEntries.map((e) => e.path)
                      : contextMenu.entry
                        ? [contextMenu.entry.path]
                        : [];
                  setContextMenu(null);
                  void handleCompressZip(targets);
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
              >
                <span>Compress to ZIP</span>
              </button>
              {selectedEntries.length >= 2 && (
                <button
                  onClick={() => {
                    setContextMenu(null);
                    setBatchRenameOpen(true);
                  }}
                  className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                >
                  <span>Batch Rename ({selectedEntries.length})...</span>
                </button>
              )}
              {selectedEntries.length === 2 &&
                !selectedEntries[0].is_dir &&
                !selectedEntries[1].is_dir && (
                  <button
                    onClick={() => {
                      const pair: [FileEntry, FileEntry] = [
                        selectedEntries[0],
                        selectedEntries[1],
                      ];
                      setContextMenu(null);
                      setDiffPair(pair);
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                  >
                    <span>Compare / Diff Files</span>
                  </button>
                )}
              {!contextMenu.entry.is_dir && (
                <button
                  onClick={() => {
                    const target = contextMenu.entry;
                    setContextMenu(null);
                    if (target) {
                      setCryptoModal({
                        mode: target.name.endsWith(".fastfs.enc") ? "decrypt" : "encrypt",
                        entry: target,
                      });
                    }
                  }}
                  className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
                >
                  <span>
                    {contextMenu.entry.name.endsWith(".fastfs.enc")
                      ? "Decrypt File..."
                      : "Encrypt with Password..."}
                  </span>
                </button>
              )}
              {selectedImagePaths.length > 0 && (
                <>
                  <button
                    onClick={() => {
                      setContextMenu(null);
                      setConvertSources(selectedImagePaths);
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-100 cursor-pointer"
                  >
                    <span>
                      Convert{" "}
                      {selectedImagePaths.length === 1
                        ? "Image..."
                        : `${selectedImagePaths.length} Images...`}
                    </span>
                  </button>
                  <button
                    onClick={() => {
                      setContextMenu(null);
                      void handleMergeImagesToPdf(selectedImagePaths);
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-100 cursor-pointer"
                  >
                    <span>
                      {selectedImagePaths.length === 1
                        ? "Export Image as PDF"
                        : `Combine ${selectedImagePaths.length} Images to PDF`}
                    </span>
                  </button>
                </>
              )}
              <div className="my-1 border-t border-[#333336]" />
              <button
                onClick={() => {
                  const target = contextMenu.entry;
                  setContextMenu(null);
                  if (target) handleOpenRename(target);
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
              >
                <span>Rename</span>
                <span className="text-neutral-500 font-mono">F2</span>
              </button>
              <button
                onClick={() => {
                  setContextMenu(null);
                  handleCopySelection("copy");
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
              >
                <span>Copy</span>
                <span className="text-neutral-500 font-mono">Ctrl+C</span>
              </button>
              <button
                onClick={() => {
                  setContextMenu(null);
                  handleCopySelection("cut");
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] cursor-pointer"
              >
                <span>Cut</span>
                <span className="text-neutral-500 font-mono">Ctrl+X</span>
              </button>
            </>
          )}

          {clipboard && (
            <>
              <div className="my-1 border-t border-[#333336]" />
              <button
                onClick={() => {
                  setContextMenu(null);
                  void handlePaste(false);
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-100 cursor-pointer"
              >
                <span>Paste ({clipboard.paths.length})</span>
                <span className="text-neutral-500 font-mono">Ctrl+V</span>
              </button>
              {clipboard.mode === "copy" && clipboard.hasDir && (
                <button
                  onClick={() => {
                    setContextMenu(null);
                    void handlePaste(true);
                  }}
                  className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-200 cursor-pointer"
                >
                  <span>Paste (Respect .gitignore)</span>
                </button>
              )}
            </>
          )}

          {contextMenu.entry && (
            <>
              <div className="my-1 border-t border-[#333336]" />
              <div className="px-3 py-1 text-[10px] font-medium uppercase tracking-wider text-neutral-500">
                Send via AirDrop →
              </div>
              {nearbyPeers.length === 0 ? (
                <div className="px-3 py-1 text-[11px] text-neutral-500 italic">
                  Searching for nearby devices...
                </div>
              ) : (
                nearbyPeers.map((peer) => (
                  <button
                    key={peer.device_id}
                    onClick={() => {
                      setContextMenu(null);
                      setSendRespectGitignore(false);
                      setSendTargetPeer(peer);
                    }}
                    className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-200 cursor-pointer"
                  >
                    <span className="truncate">{peer.device_name}</span>
                    <span className="text-[10px] font-mono text-neutral-400 uppercase">
                      {peer.os_type}
                    </span>
                  </button>
                ))
              )}
              <div className="my-1 border-t border-[#333336]" />
              <button
                onClick={() => {
                  const files =
                    selectedEntries.length > 0
                      ? selectedEntries.filter((e) => !e.is_dir).map((e) => e.path)
                      : contextMenu.entry && !contextMenu.entry.is_dir
                        ? [contextMenu.entry.path]
                        : [];
                  setContextMenu(null);
                  if (files.length === 0) {
                    showToast("Select one or more files to send to Pixel 9");
                    return;
                  }
                  void invoke<number>("send_files_to_pixel", { paths: files })
                    .then((n) =>
                      showToast(
                        `Sending ${n} file(s) to Pixel 9 → Downloads/FastFS/<Type>`,
                      ),
                    )
                    .catch((err) => setErrorMsg(String(err)));
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-emerald-300 cursor-pointer"
              >
                <span>Send to Pixel 9</span>
                <Smartphone className="w-3.5 h-3.5" />
              </button>
              <button
                onClick={() => {
                  setContextMenu(null);
                  void handleOpenWebDrop();
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-200 cursor-pointer"
              >
                <span>Share via QR Code</span>
                <QrCode className="w-3.5 h-3.5 text-neutral-400" />
              </button>
              <div className="my-1 border-t border-[#333336]" />
              <button
                onClick={() => {
                  setContextMenu(null);
                  void handleTrashSelected();
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-[#323235] text-neutral-200 cursor-pointer"
              >
                <span>Move to Trash</span>
                <span className="text-neutral-500 font-mono">Del</span>
              </button>
              <button
                onClick={() => {
                  setContextMenu(null);
                  handleOpenPermanentDelete();
                }}
                className="w-full px-3 py-1.5 flex items-center justify-between hover:bg-red-500/15 text-red-400 cursor-pointer"
              >
                <span>Permanent Delete</span>
                <span className="text-neutral-500 font-mono">Shift+Del</span>
              </button>
            </>
          )}
        </div>
      )}

      {/* Floating Transfer Progress Drawer (Bottom-Right) */}
      {transferActive && (
        <div className="fixed bottom-10 right-4 z-40 w-88 rounded-xl bg-[#18181b] border border-zinc-700/80 shadow-2xl p-3.5 space-y-2.5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-semibold text-zinc-100">{transferLabel}</span>
            <button
              onClick={() => void handleCancelTransfer()}
              className="px-2 py-0.5 rounded text-[11px] bg-rose-500/20 border border-rose-500/40 text-rose-300 hover:bg-rose-500/30 cursor-pointer"
            >
              Cancel
            </button>
          </div>
          <div className="w-full h-1.5 rounded-full bg-zinc-800 overflow-hidden">
            <div
              className="h-full bg-sky-400 transition-all duration-100"
              style={{ width: `${transferPct}%` }}
            />
          </div>
          <div className="flex items-center justify-between text-[11px] font-mono text-zinc-400">
            <span>
              {transferProgress
                ? `${formatBytes(transferProgress.bytes_copied)} / ${formatBytes(transferProgress.total_bytes)}`
                : "Preparing..."}
            </span>
            <span className="text-emerald-400">{transferMbPerSec.toFixed(1)} MB/s</span>
          </div>
          {transferProgress && (
            <div className="flex items-center justify-between text-[11px] text-zinc-400">
              <span className="truncate max-w-[190px]" title={transferProgress.current_file}>
                {transferProgress.current_file || "Finishing..."}
              </span>
              <span className="font-mono">
                {transferProgress.files_copied.toLocaleString()} /{" "}
                {transferProgress.total_files.toLocaleString()} files
              </span>
            </div>
          )}

          {/* Optional Right Inspector Panel (Ctrl+I) */}
          {inspectorOpen && (
            <aside className="w-64 shrink-0 border-l border-zinc-800/80 bg-[#0c0c10] p-4 flex flex-col gap-4 overflow-y-auto">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500 flex items-center gap-1.5">
                  <Sparkles className="w-3.5 h-3.5 text-sky-400" />
                  Inspector
                </span>
                <button
                  onClick={() => setInspectorOpen(false)}
                  className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
              {selectedEntries.length === 1 ? (
                <>
                  <div className="rounded-xl bg-[#141419] border border-zinc-800/90 p-5 flex flex-col items-center gap-2.5 text-center">
                    <FileTypeIcon entry={selectedEntries[0]} className="w-12 h-12" />
                    <div className="text-xs font-semibold text-zinc-100 break-all">
                      {selectedEntries[0].name}
                    </div>
                    <span className="px-2 py-0.5 rounded-full text-[10px] font-mono bg-zinc-800 text-sky-300">
                      {formatEntryType(selectedEntries[0])}
                    </span>
                  </div>
                  <div className="space-y-2 text-xs">
                    <div className="flex justify-between">
                      <span className="text-zinc-500">Size</span>
                      <span className="font-mono text-zinc-200">
                        {selectedEntries[0].is_dir
                          ? "Folder"
                          : formatBytes(selectedEntries[0].size_bytes)}
                      </span>
                    </div>
                    <div className="flex justify-between">
                      <span className="text-zinc-500">Modified</span>
                      <span className="font-mono text-zinc-200">
                        {formatModified(selectedEntries[0].modified_unix_secs)}
                      </span>
                    </div>
                    <div className="space-y-1 pt-1">
                      <span className="text-zinc-500">Path</span>
                      <div className="p-2 rounded-md bg-[#09090b] border border-zinc-800 font-mono text-[10px] text-zinc-400 break-all">
                        {selectedEntries[0].path}
                      </div>
                    </div>
                  </div>
                  <div className="space-y-1.5 pt-1">
                    {!selectedEntries[0].is_dir && (
                      <>
                        <button
                          onClick={() => setPreviewEntry(selectedEntries[0])}
                          className="w-full h-8 rounded-lg text-xs font-medium bg-sky-600/20 border border-sky-500/40 text-sky-300 hover:bg-sky-600/30 cursor-pointer"
                        >
                          Quick Preview (Space)
                        </button>
                        <button
                          onClick={() =>
                            void invoke("open_file_default", { path: selectedEntries[0].path })
                          }
                          className="w-full h-8 rounded-lg text-xs bg-zinc-800 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
                        >
                          Open with Default App
                        </button>
                      </>
                    )}
                    <button
                      onClick={() => void handleOpenWebDrop([selectedEntries[0].path])}
                      className="w-full h-8 rounded-lg text-xs bg-zinc-800/80 border border-zinc-700 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
                    >
                      Share via QR Code
                    </button>
                  </div>
                </>
              ) : (
                <div className="text-xs text-zinc-500 text-center py-10">
                  {selectedEntries.length === 0
                    ? "Select a file or folder to inspect details"
                    : `${selectedEntries.length} items selected (${formatBytes(stats.selectedBytes)})`}
                </div>
              )}
            </aside>
          )}
        </div>
      )}

      {/* Modal Dialog for New Folder, Rename, and Permanent Delete */}
      {modal && (
        <div
          className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center"
          onClick={() => setModal(null)}
        >
          <form
            onSubmit={(e) => void handleModalSubmit(e)}
            onClick={(e) => e.stopPropagation()}
            className="w-96 rounded-xl bg-[#18181b] border border-zinc-700 shadow-2xl p-4 space-y-3"
          >
            <h2 className="text-sm font-semibold text-zinc-100">
              {modal.kind === "new-folder"
                ? "Create New Folder"
                : modal.kind === "rename"
                  ? "Rename Item"
                  : "Permanent Delete"}
            </h2>

            {modal.kind === "confirm-delete" ? (
              <p className="text-xs text-zinc-300 leading-relaxed">
                Permanently delete{" "}
                <span className="font-semibold text-rose-400">
                  {modal.paths?.length ?? 0} item(s)
                </span>
                ? This bypasses the Trash and cannot be undone.
              </p>
            ) : (
              <input
                type="text"
                value={modal.value ?? ""}
                onChange={(e) => setModal({ ...modal, value: e.target.value })}
                autoFocus
                className="w-full h-9 px-2.5 rounded-md bg-[#09090b] border border-zinc-700 text-sm text-zinc-100 outline-none focus:border-sky-500"
              />
            )}

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setModal(null)}
                className="h-8 px-3 rounded-md text-xs bg-zinc-800 text-zinc-300 hover:bg-zinc-700 cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="submit"
                className={`h-8 px-3 rounded-md text-xs font-medium cursor-pointer ${
                  modal.kind === "confirm-delete"
                    ? "bg-rose-600 text-white hover:bg-rose-500"
                    : "bg-sky-600 text-white hover:bg-sky-500"
                }`}
              >
                {modal.kind === "confirm-delete" ? "Delete Forever" : "Confirm"}
              </button>
            </div>
          </form>
        </div>
      )}
      {/* AirDrop Modals & Incoming Transfer Progress Card */}
      {sendTargetPeer && (
        <SendAirDropModal
          peer={sendTargetPeer}
          itemCount={selectedEntries.length}
          respectGitignore={sendRespectGitignore}
          onToggleGitignore={setSendRespectGitignore}
          onConfirm={() => void handleSendToPeer(sendTargetPeer, sendRespectGitignore)}
          onClose={() => setSendTargetPeer(null)}
        />
      )}

      {incomingOffer && (
        <IncomingAirDropModal
          offer={incomingOffer}
          onRespond={(accept) => void handleRespondIncoming(accept)}
        />
      )}

      {rxSenderName && (rxProgress || rxCompleted) && (
        <IncomingProgressCard
          senderName={rxSenderName}
          progress={rxProgress}
          completed={rxCompleted}
          onOpenDownloads={() => {
            if (localNet?.save_dir) navigateTo(localNet.save_dir);
            setRxSenderName(null);
            setRxCompleted(null);
          }}
          onDismiss={() => {
            setRxSenderName(null);
            setRxProgress(null);
            setRxCompleted(null);
          }}
        />
      )}

      {webDropModalOpen && webDropInfo && (
        <QrWebDropModal
          info={webDropInfo}
          uploadedFiles={webDropUploads}
          receivedTexts={webDropTexts}
          selectedCount={selectedEntries.length}
          requirePin={webDropRequirePin}
          onTogglePin={(val) => {
            setWebDropRequirePin(val);
            void handleOpenWebDrop(undefined, val);
          }}
          onAddSelected={() => void handleOpenWebDrop()}
          onPushText={(txt) => {
            void invoke("set_web_drop_text", { text: txt })
              .then(() => showToast("Sent text snippet to connected phone"))
              .catch((err) => setErrorMsg(String(err)));
          }}
          onCopyText={(txt) => {
            void navigator.clipboard?.writeText(txt);
            showToast("Copied text snippet to clipboard");
          }}
          onCopyUrl={() => {
            void navigator.clipboard?.writeText(webDropInfo.url);
            showToast("Copied Web Drop URL to clipboard");
          }}
          onOpenDownloads={() => {
            if (localNet?.save_dir) navigateTo(localNet.save_dir);
            setWebDropModalOpen(false);
          }}
          onStopSharing={() => void handleStopWebDrop()}
          onClose={() => setWebDropModalOpen(false)}
        />
      )}

      {previewEntry && (
        <QuickPreviewModal
          entry={previewEntry}
          siblings={filteredEntries}
          onSelectEntry={(next) => setPreviewEntry(next)}
          onConvertImage={(p) => {
            setPreviewEntry(null);
            setConvertSources([p]);
          }}
          onOpenExternal={(p) => {
            void invoke("open_file_default", { path: p });
            setPreviewEntry(null);
          }}
          onClose={() => setPreviewEntry(null)}
        />
      )}

      {convertSources && (
        <ImageConverterModal
          sources={convertSources}
          onStartConvert={(req) => void handleStartConvertImages(req)}
          onClose={() => setConvertSources(null)}
        />
      )}

      {batchRenameOpen && selectedEntries.length > 0 && (
        <Suspense fallback={null}>
          <LazyBatchRenameModal
            entries={selectedEntries}
            onDone={(count) => {
              setBatchRenameOpen(false);
              showToast(`Batch renamed ${count} item(s)`);
              void loadDirectory(currentPath, includeHidden, false, true);
            }}
            onClose={() => setBatchRenameOpen(false)}
          />
        </Suspense>
      )}

      {diskUsageOpen && (
        <Suspense fallback={null}>
          <LazyDiskUsageModal
            rootPath={currentPath}
            onNavigate={(p) => navigateTo(p)}
            onClose={() => setDiskUsageOpen(false)}
          />
        </Suspense>
      )}

      {duplicatesOpen && (
        <Suspense fallback={null}>
          <LazyDuplicateFinderModal
            rootPath={currentPath}
            onTrashed={(count) => {
              setDuplicatesOpen(false);
              showToast(`Moved ${count} duplicate file(s) to Trash`);
              void loadDirectory(currentPath, includeHidden, false, true);
            }}
            onClose={() => setDuplicatesOpen(false)}
          />
        </Suspense>
      )}

      {diffPair && (
        <Suspense fallback={null}>
          <LazyDiffModal
            fileA={diffPair[0]}
            fileB={diffPair[1]}
            onClose={() => setDiffPair(null)}
          />
        </Suspense>
      )}

      {cryptoModal && (
        <Suspense fallback={null}>
          <LazyCryptoModal
            mode={cryptoModal.mode}
            entry={cryptoModal.entry}
            onDone={(outPath) => {
              const name = outPath.split("/").pop() ?? outPath;
              const verb = cryptoModal.mode === "encrypt" ? "Encrypted" : "Decrypted";
              setCryptoModal(null);
              showToast(`${verb} → ${name}`);
              void loadDirectory(currentPath, includeHidden, false, true);
            }}
            onClose={() => setCryptoModal(null)}
          />
        </Suspense>
      )}

      {pixelHubOpen && (
        <Suspense fallback={null}>
          <LazyPixelHubModal
            currentLocalDir={currentPath}
            onToast={(msg) => showToast(msg)}
            onClose={() => setPixelHubOpen(false)}
          />
        </Suspense>
      )}

      {globalSearchOpen && (
        <GlobalSearchModal
          rootPath={currentPath}
          onJumpToEntry={(entry) => {
            if (entry.is_dir) {
              navigateTo(entry.path);
            } else {
              const parent = getParentPath(entry.path);
              if (parent) navigateTo(parent);
            }
          }}
          onClose={() => setGlobalSearchOpen(false)}
        />
      )}

      {pendingConflicts && (
        <ConflictResolutionModal
          conflicts={pendingConflicts.conflicts}
          onChoose={(policy) => {
            const { respectGitignore } = pendingConflicts;
            setPendingConflicts(null);
            void executePaste(respectGitignore, policy);
          }}
          onCancel={() => setPendingConflicts(null)}
        />
      )}
    </div>
  );
}
